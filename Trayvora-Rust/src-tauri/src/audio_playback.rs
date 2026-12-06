use cpal::traits::{DeviceTrait, HostTrait};
use serde::{Deserialize, Serialize};
use std::{
    io::Cursor,
    path::Path,
    sync::{
        atomic::{AtomicU32, Ordering},
        Mutex,
    },
    time::Duration,
};
use tokio::sync::watch;

static VOLUME: AtomicU32 = AtomicU32::new(1.0_f32.to_bits());
static SETTINGS: Mutex<()> = Mutex::new(());

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SpeechLanguage {
    #[default]
    Auto,
    En,
    Ru,
    Uk,
}
impl SpeechLanguage {
    pub fn resolve(self, text: &str) -> &'static str {
        match self {
            Self::En => "en",
            Self::Ru => "ru",
            Self::Uk => "uk",
            Self::Auto if text.contains(['і', 'І', 'ї', 'Ї', 'є', 'Є', 'ґ', 'Ґ']) => "uk",
            Self::Auto if text.chars().any(|c| ('\u{0400}'..='\u{052f}').contains(&c)) => "ru",
            Self::Auto => "en",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PlaybackSettings {
    pub output_device: Option<String>,
    pub volume: f32,
    pub alt_wheel: bool,
    pub language: SpeechLanguage,
    pub windows_voice: Option<String>,
}
impl Default for PlaybackSettings {
    fn default() -> Self {
        Self {
            output_device: None,
            volume: 1.0,
            alt_wheel: false,
            language: SpeechLanguage::Auto,
            windows_voice: None,
        }
    }
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OutputDevice {
    pub name: String,
    pub is_default: bool,
}

pub fn list_outputs() -> Result<Vec<OutputDevice>, String> {
    let host = cpal::default_host();
    let default = host
        .default_output_device()
        .and_then(|device| device.name().ok());
    let mut devices = host
        .output_devices()
        .map_err(|e| e.to_string())?
        .filter_map(|device| device.name().ok())
        .map(|name| OutputDevice {
            is_default: default.as_ref() == Some(&name),
            name,
        })
        .collect::<Vec<_>>();
    devices.sort_by(|a, b| a.name.cmp(&b.name));
    devices.dedup_by(|a, b| a.name == b.name);
    Ok(devices)
}
pub fn validate(settings: &PlaybackSettings) -> Result<(), String> {
    if !settings.volume.is_finite() || !(0.0..=1.0).contains(&settings.volume) {
        return Err("Playback volume must be between 0 and 100 percent.".into());
    }
    if settings.output_device.as_ref().is_some_and(|name| {
        name.trim().is_empty() || name.len() > 1024 || name.contains(['\0', '\r', '\n'])
    }) {
        return Err("Choose a valid output device.".into());
    }
    if settings.windows_voice.as_ref().is_some_and(|voice| {
        voice.trim().is_empty() || voice.len() > 1024 || voice.chars().any(char::is_control)
    }) {
        return Err("Choose a valid Windows speech voice.".into());
    }
    Ok(())
}
pub fn load_settings(root: &Path) -> Result<PlaybackSettings, String> {
    let _guard = crate::lock(&SETTINGS)?;
    read_settings(root)
}
fn read_settings(root: &Path) -> Result<PlaybackSettings, String> {
    let file = root.join("playback.json");
    let value = if file.exists() {
        serde_json::from_slice(&std::fs::read(file).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?
    } else {
        PlaybackSettings::default()
    };
    validate(&value)?;
    VOLUME.store(value.volume.to_bits(), Ordering::Relaxed);
    Ok(value)
}
pub fn save_settings(root: &Path, settings: &PlaybackSettings) -> Result<PlaybackSettings, String> {
    let _guard = crate::lock(&SETTINGS)?;
    write_settings(root, settings)
}
fn write_settings(root: &Path, settings: &PlaybackSettings) -> Result<PlaybackSettings, String> {
    validate(settings)?;
    std::fs::create_dir_all(root).map_err(|e| e.to_string())?;
    let mut file = tempfile::NamedTempFile::new_in(root).map_err(|e| e.to_string())?;
    use std::io::Write;
    file.write_all(&serde_json::to_vec_pretty(settings).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    file.as_file().sync_all().map_err(|e| e.to_string())?;
    file.persist(root.join("playback.json"))
        .map_err(|e| e.to_string())?;
    VOLUME.store(settings.volume.to_bits(), Ordering::Relaxed);
    crate::volume_wheel::set_enabled(settings.alt_wheel);
    Ok(settings.clone())
}
pub(crate) fn import_legacy<R>(
    root: &Path,
    volume: Option<f32>,
    windows_voice: Option<Option<String>>,
    commit: impl FnOnce() -> Result<R, String>,
) -> Result<R, String> {
    if volume.is_none() && windows_voice.is_none() {
        return commit();
    }

    let _guard = crate::lock(&SETTINGS)?;
    let path = root.join("playback.json");
    let had_file = path.exists();
    let previous = read_settings(root)?;
    let mut next = previous.clone();
    if let Some(volume) = volume {
        next.volume = volume;
    }
    if let Some(voice) = windows_voice {
        next.windows_voice = voice;
    }
    write_settings(root, &next)?;
    match commit() {
        Ok(result) => Ok(result),
        Err(error) => {
            let rollback = if had_file {
                write_settings(root, &previous).map(|_| ())
            } else {
                std::fs::remove_file(path)
                    .map_err(|e| e.to_string())
                    .map(|()| {
                        VOLUME.store(previous.volume.to_bits(), Ordering::Relaxed);
                        crate::volume_wheel::set_enabled(previous.alt_wheel);
                    })
            };
            match rollback {
                Ok(()) => Err(error),
                Err(_) => Err(format!(
                    "{error} The playback settings could not be restored."
                )),
            }
        }
    }
}

#[cfg(test)]
#[test]
fn preference_import_restores_playback_after_failed_commit() {
    let root = tempfile::tempdir().unwrap();
    let before = PlaybackSettings {
        volume: 0.37,
        windows_voice: Some("Original test voice".into()),
        ..Default::default()
    };
    save_settings(root.path(), &before).unwrap();
    let failed = import_legacy(root.path(), Some(0.6), Some(None), || {
        Err::<(), _>("Settings commit failed.".into())
    });
    assert_eq!(failed.unwrap_err(), "Settings commit failed.");
    let restored = load_settings(root.path()).unwrap();
    assert_eq!(restored.volume, before.volume);
    assert_eq!(restored.windows_voice, before.windows_voice);
}

pub fn adjust_volume(root: &Path, steps: i32) -> Result<PlaybackSettings, String> {
    let _guard = crate::lock(&SETTINGS)?;
    let mut settings = read_settings(root)?;
    if !settings.alt_wheel {
        return Ok(settings);
    }
    let percent = (settings.volume * 100.0).round() as i32;
    settings.volume = (percent + steps.clamp(-20, 20) * 5).clamp(0, 100) as f32 / 100.0;
    write_settings(root, &settings)
}
pub async fn play_wav_with_settings(
    data: Vec<u8>,
    stop: &watch::Receiver<bool>,
    settings: &PlaybackSettings,
) -> Result<(), String> {
    validate(settings)?;
    let settings = settings.clone();
    let stop = stop.clone();
    tauri::async_runtime::spawn_blocking(move || {
        if *stop.borrow() { return Err("Playback cancelled.".into()); }
        let decoded = rodio::Decoder::new(Cursor::new(data)).map_err(|_| "The speech WAV file is unreadable.")?;
        let (_stream, output) = if let Some(name) = settings.output_device {
            let device = cpal::default_host().output_devices().map_err(|e|e.to_string())?
                .find(|device|device.name().ok().as_deref()==Some(&name))
                .ok_or("The selected playback output is unavailable. Choose another device in Settings.")?;
            rodio::OutputStream::try_from_device(&device).map_err(|_|"Could not open the selected playback output.")?
        } else { rodio::OutputStream::try_default().map_err(|_|"The default audio output is unavailable.")? };
        let player = rodio::Sink::try_new(&output).map_err(|_|"Could not start audio playback.")?;
        player.set_volume(f32::from_bits(VOLUME.load(Ordering::Relaxed)));
        player.append(decoded);
        while !player.empty() {
            if *stop.borrow() { player.stop(); return Err("Playback cancelled.".into()); }
            player.set_volume(f32::from_bits(VOLUME.load(Ordering::Relaxed)));
            std::thread::sleep(Duration::from_millis(25));
        }
        Ok(())
    }).await.map_err(|error|error.to_string())?
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_invalid_volume_and_roundtrips_named_device() {
        for volume in [f32::NAN, -0.1, 1.1] {
            assert!(validate(&PlaybackSettings {
                volume,
                ..Default::default()
            })
            .is_err());
        }
        let folder = tempfile::tempdir().unwrap();
        let expected = PlaybackSettings {
            output_device: Some("Fixture headphones".into()),
            volume: 0.35,
            alt_wheel: true,
            ..PlaybackSettings::default()
        };
        save_settings(folder.path(), &expected).unwrap();
        let stored = load_settings(folder.path()).unwrap();
        assert_eq!(stored.output_device, expected.output_device);
        assert_eq!(stored.volume, expected.volume);
        assert_eq!(adjust_volume(folder.path(), 2).unwrap().volume, 0.45);
        assert_eq!(adjust_volume(folder.path(), -20).unwrap().volume, 0.0);
    }
}

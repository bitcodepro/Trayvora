use std::{process::Stdio, time::Duration};
use tokio::{io::AsyncWriteExt, process::Command, sync::watch};

#[derive(serde::Deserialize, serde::Serialize)]
pub struct Voice {
    name: String,
    language: String,
}

pub async fn list() -> Result<Vec<Voice>, String> {
    #[cfg(not(windows))]
    return Ok(Vec::new());
    #[cfg(windows)]
    {
        let root = std::env::var_os("SystemRoot").ok_or("Windows system folder is unavailable.")?;
        let exe =
            std::path::PathBuf::from(root).join("System32/WindowsPowerShell/v1.0/powershell.exe");
        let script = r#"
$ErrorActionPreference='Stop'
[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false)
Add-Type -AssemblyName System.Speech
$speech=[System.Speech.Synthesis.SpeechSynthesizer]::new()
try {
  $voices=@($speech.GetInstalledVoices() | Where-Object Enabled | ForEach-Object { @{name=$_.VoiceInfo.Name;language=$_.VoiceInfo.Culture.Name} })
  ConvertTo-Json -InputObject $voices -Compress
} finally { $speech.Dispose() }
"#;
        let mut command = Command::new(exe);
        command
            .args([
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                script,
            ])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .creation_flags(0x08000000);
        let output = tokio::time::timeout(Duration::from_secs(10), command.output())
            .await
            .map_err(|_| "Windows voice discovery timed out.")?
            .map_err(|_| "Could not start Windows voice discovery.")?;
        if !output.status.success() || output.stdout.len() > 65_536 {
            return Err("Could not list installed Windows voices.".into());
        }
        serde_json::from_slice(&output.stdout)
            .map_err(|_| "Windows returned an invalid voice list.".into())
    }
}

#[cfg(windows)]
pub async fn encode_mp3(
    data_root: &std::path::Path,
    wav: Vec<u8>,
    stop: watch::Receiver<bool>,
) -> Result<Vec<u8>, String> {
    let directory = data_root.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let temporary = tempfile::tempdir_in(directory).map_err(|e| e.to_string())?;
        let input = temporary.path().join("speech.wav");
        let output = temporary.path().join("speech.mp3");
        std::fs::write(&input, wav).map_err(|e| e.to_string())?;
        crate::media_encoding::convert(
            &input,
            &output,
            crate::openai_audio::SpeechFormat::Mp3,
            &stop,
        )?;
        let audio = std::fs::read(output).map_err(|e| e.to_string())?;
        if !crate::openai_audio::SpeechFormat::Mp3.matches(&audio) {
            return Err("Windows returned invalid MP3 audio.".into());
        }
        Ok(audio)
    })
    .await
    .map_err(|_| "Windows MP3 encoder stopped.")?
}

#[cfg(all(test, windows))]
mod tests {
    #[tokio::test]
    async fn native_windows_encoder_exports_mp3() {
        let directory = tempfile::tempdir().unwrap();
        let mut wave = Vec::new();
        {
            let spec = hound::WavSpec {
                channels: 1,
                sample_rate: 16_000,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            };
            let mut writer = hound::WavWriter::new(std::io::Cursor::new(&mut wave), spec).unwrap();
            for sample in 0..16_000 {
                let oscillation = (sample as f64 * std::f64::consts::TAU * 440.0 / 16_000.0).sin();
                writer.write_sample((oscillation * 1500.0) as i16).unwrap();
            }
            writer.finalize().unwrap();
        }
        let (_stop, active) = tokio::sync::watch::channel(false);
        let mp3 = super::encode_mp3(directory.path(), wave, active.clone())
            .await
            .unwrap();
        assert!(mp3.len() > 1000);
        let input = directory.path().join("roundtrip.mp3");
        std::fs::write(&input, &mp3).unwrap();
        let mut decoded =
            crate::audio_files::PreparedAudio::open(&input, directory.path(), &active).unwrap();
        let clip = decoded.next(&active).unwrap().unwrap();
        assert_eq!(clip.audio.extension().unwrap(), "wav");
        let reader = hound::WavReader::open(&clip.audio).unwrap();
        assert_eq!(reader.spec().sample_rate, 16_000);
        assert_eq!(reader.spec().channels, 1);
        assert!(reader.duration() > 15_000);
        assert!(decoded.next(&active).unwrap().is_none());
    }
}

#[cfg(not(windows))]
pub async fn encode_mp3(
    _data_root: &std::path::Path,
    _wav: Vec<u8>,
    _stop: watch::Receiver<bool>,
) -> Result<Vec<u8>, String> {
    Err("Local MP3 export requires Windows.".into())
}

pub async fn synthesize(
    text: &str,
    rate: i32,
    playback: &crate::audio_playback::PlaybackSettings,
    cancel: &mut watch::Receiver<bool>,
) -> Result<Vec<u8>, String> {
    if text.trim().is_empty() || text.len() > 120_000 {
        return Err("Enter speech text up to 120 KB.".into());
    }
    if !(-10..=10).contains(&rate) {
        return Err("Choose a speech rate from -10 to 10.".into());
    }
    if *cancel.borrow() {
        return Err("Speech cancelled.".into());
    }
    #[cfg(not(windows))]
    {
        return Err("Windows voices require Windows.".into());
    }
    #[cfg(windows)]
    {
        let root = std::env::var_os("SystemRoot").ok_or("Windows system folder is unavailable.")?;
        let exe =
            std::path::PathBuf::from(root).join("System32/WindowsPowerShell/v1.0/powershell.exe");
        let script = r#"
$ErrorActionPreference='Stop'
[Console]::InputEncoding=[Text.UTF8Encoding]::new($false)
$text=[Console]::In.ReadToEnd()
Add-Type -AssemblyName System.Speech
$voice=[System.Speech.Synthesis.SpeechSynthesizer]::new()
$audio=[IO.MemoryStream]::new()
try {
  if ($env:TRAYVORA_SPEECH_VOICE) {
    $voice.SelectVoice($env:TRAYVORA_SPEECH_VOICE)
  } else {
    $match = $voice.GetInstalledVoices() | Where-Object { $_.Enabled -and $_.VoiceInfo.Culture.TwoLetterISOLanguageName -eq $env:TRAYVORA_SPEECH_LANGUAGE } | Select-Object -First 1
    if ($match) { $voice.SelectVoice($match.VoiceInfo.Name) }
    elseif ($env:TRAYVORA_SPEECH_LANGUAGE -ne 'en') { exit 7 }
  }
  $voice.Rate=[int]$env:TRAYVORA_SPEECH_RATE
  $voice.SetOutputToWaveStream($audio)
  $voice.Speak($text)
  $bytes=$audio.ToArray()
  $output=[Console]::OpenStandardOutput()
  $output.Write($bytes,0,$bytes.Length)
  $output.Flush()
} finally { $voice.Dispose(); $audio.Dispose() }
"#;
        let mut command = Command::new(exe);
        command
            .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command"])
            .arg(script)
            .env("TRAYVORA_SPEECH_RATE", rate.to_string())
            .env("TRAYVORA_SPEECH_LANGUAGE", playback.language.resolve(text))
            .env(
                "TRAYVORA_SPEECH_VOICE",
                playback.windows_voice.as_deref().unwrap_or_default(),
            )
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .creation_flags(0x08000000);
        let mut child = command
            .spawn()
            .map_err(|_| "Could not start Windows speech synthesis.")?;
        let mut input = child
            .stdin
            .take()
            .ok_or("Windows speech input is unavailable.")?;
        let bytes = text.as_bytes().to_vec();
        let writer = tokio::spawn(async move {
            input.write_all(&bytes).await?;
            input.shutdown().await
        });
        let output = tokio::select! {
            output=child.wait_with_output()=>output.map_err(|_|"Windows speech synthesis failed.")?,
            _=async{loop{if *cancel.borrow(){break}if cancel.changed().await.is_err(){std::future::pending::<()>().await}}}=>{
                writer.abort();return Err("Speech cancelled.".into())
            },
            _=tokio::time::sleep(Duration::from_secs(180))=>{writer.abort();return Err("Windows speech synthesis timed out.".into())}
        };
        writer
            .await
            .map_err(|_| "Windows speech input stopped.")?
            .map_err(|_| "Could not provide speech text.")?;
        if output.status.code() == Some(7) {
            return Err(
                "Install a Windows voice for this language or choose another voice in Settings."
                    .into(),
            );
        }
        if !output.status.success() {
            return Err("Windows speech synthesis failed.".into());
        }
        if output.stdout.len() > 32 * 1024 * 1024 {
            return Err("Synthesized speech exceeds 32 MB.".into());
        }
        if !output.stdout.starts_with(b"RIFF") || output.stdout.get(8..12) != Some(b"WAVE") {
            return Err("Windows speech returned invalid audio.".into());
        }
        Ok(output.stdout)
    }
}

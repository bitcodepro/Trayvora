//! Read-only import plan for the desktop application's portable settings.
use crate::{hotkeys, legacy_catalog, voice_preferences};
use serde::Serialize;
use serde_json::Value;
use std::{fs, io::ErrorKind, path::Path};

const FILE_LIMIT: u64 = 64 * 1024;
const SPEECH: &str = "speech.json";
const SHORTCUTS: &str = "voice-hotkeys.json";
const PLAYBACK: &str = "playback.json";
/// Classic's single preview shortcut from before oice-hotkeys.json.
const HOTKEY: &str = "hotkey.json";

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LegacyPreferences {
    pub speech: Option<LegacySpeech>,
    pub shortcuts: Option<LegacyShortcuts>,
    pub playback: Option<LegacyPlayback>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LegacySpeech {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backend: Option<voice_preferences::Backend>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub whisper_model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub openai_model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hints: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_backend: Option<Option<voice_preferences::Backend>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub question_backend: Option<Option<voice_preferences::Backend>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub system_backend: Option<Option<voice_preferences::Backend>>,
}

// Never overwrite a shortcut for a missing or legacy fallback action.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LegacyShortcuts {
    pub review: Option<String>,
    pub auto_send: Option<String>,
    pub send_review: Option<String>,
    pub desktop_dictation: Option<String>,
    pub quick: Option<String>,
    pub deep: Option<String>,
    pub system_audio: Option<String>,
    pub stop_audio: Option<String>,
    pub anywhere: Option<String>,
    /// From hotkey.json: the review shortcut only when nothing else sets one.
    pub review_fallback: Option<String>,
}

impl LegacyShortcuts {
    pub(crate) fn merge(&self, mut current: hotkeys::Preferences) -> hotkeys::Preferences {
        current.review = self.review.clone().or(current.review);
        current.auto_send = self.auto_send.clone().or(current.auto_send);
        current.send_review = self.send_review.clone().or(current.send_review);
        current.desktop_dictation = self.desktop_dictation.clone().or(current.desktop_dictation);
        current.quick = self.quick.clone().or(current.quick);
        current.deep = self.deep.clone().or(current.deep);
        current.system_audio = self.system_audio.clone().or(current.system_audio);
        current.stop_audio = self.stop_audio.clone().or(current.stop_audio);
        current.anywhere = self.anywhere.clone().or(current.anywhere);
        if let Some(fallback) = self
            .review_fallback
            .as_ref()
            .filter(|_| current.review.is_none())
        {
            let mut candidate = current.clone();
            candidate.review = Some(fallback.clone());
            if hotkeys::Shortcuts::parse(&candidate).is_ok() {
                current = candidate;
            }
        }
        current
    }
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LegacyPlayback {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cloud: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub windows_voice: Option<Option<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub windows_rate: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub openai_voice: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub openai_speed: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub volume: Option<f32>,
}

pub(crate) fn load(directory: &Path) -> Result<LegacyPreferences, String> {
    let directory = legacy_catalog::safe_root(directory).map_err(|_| {
        "Choose an existing legacy settings directory without linked folders.".to_owned()
    })?;
    let mut plan = LegacyPreferences::default();
    for filename in [SPEECH, SHORTCUTS, PLAYBACK] {
        let path = directory.join(filename);
        if fs::symlink_metadata(&path).is_err_and(|error| error.kind() == ErrorKind::NotFound) {
            continue;
        }
        let value = match legacy_catalog::bounded_json(&path, FILE_LIMIT) {
            Ok(value) if value.is_object() => value,
            _ => {
                plan.warnings.push(format!(
                    "{filename}: expected a readable settings JSON file up to 64 KB."
                ));
                continue;
            }
        };
        let result = match filename {
            SPEECH => speech(&value, &mut plan.warnings).map(|value| plan.speech = value),
            SHORTCUTS => shortcuts(&value, &mut plan.warnings).map(|value| plan.shortcuts = value),
            PLAYBACK => {
                plan.playback = playback(&value, &mut plan.warnings);
                Ok(())
            }
            _ => unreachable!(),
        };
        if let Err(reason) = result {
            plan.warnings.push(format!("{filename}: {reason}"));
        }
    }
    let hotkey = directory.join(HOTKEY);
    if !fs::symlink_metadata(&hotkey).is_err_and(|error| error.kind() == ErrorKind::NotFound) {
        match legacy_catalog::bounded_json(&hotkey, 4096)
            .ok()
            .as_ref()
            .and_then(single_shortcut)
        {
            Some(review) => {
                plan.shortcuts
                    .get_or_insert_with(|| LegacyShortcuts {
                        review: None,
                        auto_send: None,
                        send_review: None,
                        desktop_dictation: None,
                        quick: None,
                        deep: None,
                        system_audio: None,
                        stop_audio: None,
                        anywhere: None,
                        review_fallback: None,
                    })
                    .review_fallback = Some(review);
            }
            None => plan
                .warnings
                .push(format!("{HOTKEY}: expected a supported Classic shortcut.")),
        }
    }
    Ok(plan)
}

fn has_value(value: &Value, key: &str) -> bool {
    value.get(key).is_some_and(|item| !item.is_null())
}

fn speech(value: &Value, warnings: &mut Vec<String>) -> Result<Option<LegacySpeech>, &'static str> {
    if has_value(value, "ProtectedKey") || has_value(value, "KeyHint") {
        warnings.push(
            "speech.json: enter your OpenAI API key in Trayvora to use OpenAI recognition.".into(),
        );
    }
    let mut portable = serde_json::Map::new();
    for key in [
        "Cloud",
        "Local",
        "Remote",
        "WhisperHints",
        "SessionCloud",
        "QuestionCloud",
        "ComputerSoundCloud",
    ] {
        let Some(item) = value.get(key) else { continue };
        let valid = match key {
            "Local" | "Remote" => item.is_u64(),
            "WhisperHints" => item.is_null() || item.is_string(),
            "Cloud" => item.is_boolean(),
            _ => item.is_null() || item.is_boolean(),
        };
        if !valid {
            return Err("recognition settings contain an invalid field.");
        }
        portable.insert(key.into(), item.clone());
    }
    if portable.is_empty() {
        return Ok(None);
    }
    let portable = Value::Object(portable);
    let parsed = voice_preferences::Preferences::from_legacy(&portable)
        .map_err(|_| "recognition models or Whisper hints are outside the supported range.")?;
    Ok(Some(LegacySpeech {
        backend: portable.get("Cloud").map(|_| parsed.backend),
        whisper_model: portable.get("Local").map(|_| parsed.whisper_model),
        openai_model: portable.get("Remote").map(|_| parsed.openai_model),
        hints: portable.get("WhisperHints").map(|_| parsed.hints),
        session_backend: portable.get("SessionCloud").map(|_| parsed.session_backend),
        question_backend: portable
            .get("QuestionCloud")
            .map(|_| parsed.question_backend),
        system_backend: portable
            .get("ComputerSoundCloud")
            .map(|_| parsed.system_backend),
    }))
}

fn shortcuts(
    value: &Value,
    warnings: &mut Vec<String>,
) -> Result<Option<LegacyShortcuts>, &'static str> {
    if has_value(value, "Shared") {
        warnings.push("voice-hotkeys.json: the dedicated Codex Desktop shared-chat shortcut has no equivalent in this version.".into());
    }
    let keys = [
        "Preview",
        "Background",
        "Send",
        "Dictation",
        "Short",
        "Long",
        "Loopback",
        "StopSpeech",
        "Anywhere",
    ];
    let portable: serde_json::Map<_, _> = keys
        .into_iter()
        .filter_map(|key| {
            value
                .get(key)
                .filter(|item| !item.is_null())
                .map(|item| (key.into(), item.clone()))
        })
        .collect();
    let parsed =
        voice_preferences::Shortcuts::from_legacy(&Value::Object(portable)).map_err(|_| {
            "shortcuts contain an invalid key or assign the same key combination twice."
        })?;
    if [
        &parsed.review,
        &parsed.auto_send,
        &parsed.send_preview,
        &parsed.dictate,
        &parsed.quick,
        &parsed.deep,
        &parsed.system,
        &parsed.stop_audio,
        &parsed.anywhere,
    ]
    .iter()
    .all(|shortcut| shortcut.is_none())
    {
        return Ok(None);
    }
    Ok(Some(LegacyShortcuts {
        review: parsed.review,
        auto_send: parsed.auto_send,
        send_review: parsed.send_preview,
        desktop_dictation: parsed.dictate,
        quick: parsed.quick,
        deep: parsed.deep,
        system_audio: parsed.system,
        stop_audio: parsed.stop_audio,
        anywhere: parsed.anywhere,
        review_fallback: None,
    }))
}

/// Classic's hotkey.json: `{"Version":1,"Shortcut":{"Modifiers":6,"Key":90}}`. Classic used it as the
/// preview shortcut while oice-hotkeys.json did not exist yet.
fn single_shortcut(value: &Value) -> Option<String> {
    let shortcut = value
        .get("Shortcut")
        .filter(|_| value["Version"].as_i64() == Some(1))?;
    let modifiers = shortcut.get("Modifiers")?.as_u64()?;
    let key = shortcut.get("Key")?.as_u64()?;
    // Ctrl, Alt or Win is required unless the key is F1–F24, as in Classic.
    if modifiers & 11 == 0 && !(0x70..=0x87).contains(&key) {
        return None;
    }
    voice_preferences::Shortcuts::from_legacy(&serde_json::json!({ "Preview": shortcut }))
        .ok()?
        .review
}

fn playback(value: &Value, warnings: &mut Vec<String>) -> Option<LegacyPlayback> {
    let mut output = LegacyPlayback::default();
    if has_value(value, "ProtectedKey") || value["KeySource"].as_i64() == Some(1) {
        warnings.push(
            "playback.json: Trayvora uses the saved shared OpenAI API key for speech.".into(),
        );
    }
    output.cloud = playback_field(value, "Cloud", warnings, Value::as_bool);
    output.windows_voice = playback_field(value, "WindowsVoice", warnings, |item| {
        if item.is_null() {
            return Some(None);
        }
        let voice = item.as_str()?.trim();
        (!voice.is_empty()
            && voice.len() <= 1024
            && !voice.chars().any(char::is_control)
            && !voice.contains(['\\', '/', ':']))
        .then(|| Some(voice.to_owned()))
    });
    output.windows_rate = playback_field(value, "WindowsRate", warnings, |item| {
        item.as_i64()
            .filter(|rate| (-10..=10).contains(rate))
            .map(|rate| rate as i32)
    });
    output.openai_voice = playback_field(value, "OpenAiVoice", warnings, |item| {
        let voice = item.as_str()?;
        matches!(
            voice,
            "alloy"
                | "ash"
                | "ballad"
                | "cedar"
                | "coral"
                | "echo"
                | "fable"
                | "marin"
                | "nova"
                | "onyx"
                | "sage"
                | "shimmer"
                | "verse"
        )
        .then(|| voice.to_owned())
    });
    // The OpenAI speed is imported as its own setting (0.25 to 4, as the OpenAI API accepts).
    output.openai_speed = playback_field(value, "OpenAiSpeed", warnings, |item| {
        let speed = item.as_f64()?;
        (0.25..=4.0).contains(&speed).then_some(speed as f32)
    });
    output.volume = playback_field(value, "Volume", warnings, |item| {
        item.as_i64()
            .filter(|volume| (0..=100).contains(volume))
            .map(|volume| volume as f32 / 100.0)
    });
    if output.cloud.is_some()
        || output.windows_voice.is_some()
        || output.windows_rate.is_some()
        || output.openai_voice.is_some()
        || output.openai_speed.is_some()
        || output.volume.is_some()
    {
        Some(output)
    } else {
        None
    }
}

fn playback_field<T>(
    value: &Value,
    name: &str,
    warnings: &mut Vec<String>,
    parse: impl FnOnce(&Value) -> Option<T>,
) -> Option<T> {
    let item = value.get(name)?;
    let result = parse(item);
    if result.is_none() {
        warnings.push(format!(
            "playback.json: {name} is not supported and was skipped."
        ));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, to_value};

    #[test]
    fn reads_only_present_portable_fields() {
        let temp = tempfile::tempdir().unwrap();
        fs::write(temp.path().join(SPEECH), json!({
            "Cloud": true, "Local": 3, "Remote": 2, "SessionCloud": null,
            "QuestionCloud": false, "WhisperHints": "Codex\nMCP\nMCP",
            "ProtectedKey": "fixture-credential", "KeyHint": "fixture-hint", "Microphone": "fixture-device"
        }).to_string()).unwrap();
        fs::write(
            temp.path().join(PLAYBACK),
            json!({
                "Cloud": false, "WindowsVoice": null, "WindowsRate": -2, "OpenAiVoice": "marin",
                "OpenAiSpeed": 1.15, "Volume": 40, "ProtectedKey": "fixture-playback-credential",
                "OutputDevice": "fixture-device"
            })
            .to_string(),
        )
        .unwrap();
        let plan = load(temp.path()).unwrap();
        let payload = to_value(plan).unwrap();
        let speech = &payload["speech"];
        assert_eq!(speech["backend"], "open-ai");
        assert_eq!(speech["whisperModel"], "large-v3-turbo");
        assert_eq!(speech["openaiModel"], "gpt-4o-transcribe");
        assert_eq!(speech["hints"], "Codex\nMCP");
        assert_eq!(speech["sessionBackend"], Value::Null);
        assert_eq!(speech["questionBackend"], "whisper");
        assert!(speech.get("systemBackend").is_none());
        let playback = &payload["playback"];
        assert_eq!(playback["windowsRate"], -2);
        assert_eq!(playback["windowsVoice"], Value::Null);
        assert!((playback["volume"].as_f64().unwrap() - 0.4).abs() < 0.00001);
        assert!((playback["openaiSpeed"].as_f64().unwrap() - 1.15).abs() < 0.00001);
        assert!(!payload.to_string().contains("fixture-"));
    }

    #[test]
    fn maps_dictation_without_retargeting_shared_chat() {
        let temp = tempfile::tempdir().unwrap();
        fs::write(
            temp.path().join(SHORTCUTS),
            json!({
                "Preview": {"Modifiers": 2, "Key": 117},
                "Dictation": {"Modifiers": 4, "Key": 118},
                "Shared": {"Modifiers": 4, "Key": 118},
                "Loopback": null
            })
            .to_string(),
        )
        .unwrap();
        let plan = load(temp.path()).unwrap();
        assert!(plan
            .warnings
            .iter()
            .any(|warning| warning.contains("shared-chat")));
        let shortcuts = plan.shortcuts.unwrap();
        let merged = shortcuts.merge(hotkeys::Preferences {
            dictate: Some("Ctrl+F8".into()),
            system_audio: Some("Ctrl+F9".into()),
            ..Default::default()
        });
        assert!(merged.review.is_some());
        assert!(merged.desktop_dictation.is_some());
        assert!(merged.auto_send.is_none());
        assert_eq!(merged.dictate.as_deref(), Some("Ctrl+F8"));
        assert_eq!(merged.system_audio.as_deref(), Some("Ctrl+F9"));
        assert!(hotkeys::Shortcuts::parse(&merged).is_ok());
        let conflicting = shortcuts.merge(hotkeys::Preferences {
            dictate: Some("Ctrl+F6".into()),
            ..Default::default()
        });
        assert!(hotkeys::Shortcuts::parse(&conflicting).is_err());
    }

    #[test]
    fn reports_invalid_files_without_echoing_content_and_keeps_other_choices() {
        let temp = tempfile::tempdir().unwrap();
        let empty = load(temp.path()).unwrap();
        assert!(empty.speech.is_none() && empty.shortcuts.is_none() && empty.playback.is_none());
        fs::write(
            temp.path().join(SPEECH),
            r#"{"WhisperHints":"fixture-unclosed"#,
        )
        .unwrap();
        fs::write(
            temp.path().join(SHORTCUTS),
            vec![b' '; FILE_LIMIT as usize + 1],
        )
        .unwrap();
        fs::write(
            temp.path().join(PLAYBACK),
            json!({"OpenAiSpeed": 5.0, "Volume": 83}).to_string(),
        )
        .unwrap();
        let plan = load(temp.path()).unwrap();
        assert!(plan.speech.is_none());
        assert!(plan.shortcuts.is_none());
        assert!(plan.playback.unwrap().openai_speed.is_none());
        assert_eq!(plan.warnings.len(), 3);
        assert!(plan
            .warnings
            .iter()
            .all(|warning| !warning.contains("fixture-")));
    }

    #[test]
    fn single_classic_shortcut_sets_review_only_when_nothing_else_does() {
        let temp = tempfile::tempdir().unwrap();
        fs::write(
            temp.path().join(HOTKEY),
            json!({"Version": 1, "Shortcut": {"Modifiers": 6, "Key": 90}}).to_string(),
        )
        .unwrap();
        let plan = load(temp.path()).unwrap();
        assert!(plan.warnings.is_empty());
        let shortcuts = plan.shortcuts.unwrap();
        assert!(shortcuts.review.is_none());
        let classic = shortcuts.review_fallback.clone();
        assert!(classic.as_deref().is_some_and(|key| key.contains('Z')));
        assert_eq!(
            shortcuts.merge(hotkeys::Preferences::default()).review,
            classic
        );
        let kept = shortcuts.merge(hotkeys::Preferences {
            review: Some("Ctrl+F6".into()),
            ..Default::default()
        });
        assert_eq!(kept.review.as_deref(), Some("Ctrl+F6"));
        // A shortcut already used for another action is not taken.
        let taken = shortcuts.merge(hotkeys::Preferences {
            auto_send: classic.clone(),
            ..Default::default()
        });
        assert!(taken.review.is_none());

        // voice-hotkeys.json replaced hotkey.json in Classic: its preview shortcut wins.
        fs::write(
            temp.path().join(SHORTCUTS),
            json!({"Preview": {"Modifiers": 2, "Key": 117}}).to_string(),
        )
        .unwrap();
        let newer = load(temp.path()).unwrap().shortcuts.unwrap();
        assert!(newer
            .review
            .as_deref()
            .is_some_and(|key| key.contains("F6")));
        assert_eq!(
            newer.merge(hotkeys::Preferences::default()).review,
            newer.review
        );

        fs::remove_file(temp.path().join(SHORTCUTS)).unwrap();
        fs::write(
            temp.path().join(HOTKEY),
            json!({"Version": 1, "Shortcut": {"Modifiers": 4, "Key": 90}}).to_string(),
        )
        .unwrap();
        let invalid = load(temp.path()).unwrap();
        assert!(invalid.shortcuts.is_none());
        assert!(invalid.warnings[0].starts_with("hotkey.json"));
    }
}

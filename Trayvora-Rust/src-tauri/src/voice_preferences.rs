//! Pure validated voice preferences; no device access, downloads, key material or registration.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;
use tauri_plugin_global_shortcut::Shortcut;
pub const DEFAULT_HINTS:&str="Codex\nMCP\nкоммитить\nпушать\nзапушать\nсоздать бранчу\nзапулить\nсмёржить\nсделать ребейз\nоткрыть пул-реквест";
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Backend {
    #[default]
    Whisper,
    #[serde(alias = "openai", alias = "OpenAI")]
    OpenAi,
}
#[derive(Debug, Clone, Copy)]
pub enum Place {
    Main,
    Sessions,
    Questions,
    ComputerSound,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct Preferences {
    #[serde(alias = "microphoneDevice", alias = "Microphone")]
    pub microphone: Option<String>,
    #[serde(alias = "transcriptionLanguage", alias = "Language")]
    pub language: String,
    #[serde(alias = "whisperHints", alias = "WhisperHints")]
    pub hints: String,
    #[serde(alias = "localModel")]
    pub whisper_model: String,
    pub backend: Backend,
    pub openai_model: String,
    pub session_backend: Option<Backend>,
    pub question_backend: Option<Backend>,
    pub system_backend: Option<Backend>,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            microphone: None,
            language: "auto".into(),
            hints: DEFAULT_HINTS.into(),
            whisper_model: "base".into(),
            backend: Backend::Whisper,
            openai_model: "gpt-4o-mini-transcribe".into(),
            session_backend: None,
            question_backend: None,
            system_backend: None,
        }
    }
}
pub fn normalize_hints(value: &str) -> Result<String, String> {
    if value.len() > 16_384 {
        return Err("Whisper hints are too large.".into());
    }
    let mut seen = HashSet::new();
    let mut terms = vec![];
    for term in value.lines().map(str::trim).filter(|s| !s.is_empty()) {
        if term.chars().any(char::is_control) {
            return Err("Whisper hints cannot contain control characters.".into());
        }
        if seen.insert(term.to_lowercase()) {
            terms.push(term);
        }
    }
    if terms.len() > 32 || terms.join(", ").chars().count() > 500 {
        return Err("Use at most 32 Whisper hints and 500 characters.".into());
    }
    Ok(terms.join("\n"))
}
impl Preferences {
    pub fn validate(mut self) -> Result<Self, String> {
        self.microphone = self
            .microphone
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        if self
            .microphone
            .as_ref()
            .is_some_and(|s| s.len() > 512 || s.chars().any(char::is_control))
        {
            return Err("Invalid microphone device identifier.".into());
        }
        self.language = match self.language.trim().to_lowercase().as_str() {
            "" | "auto" | "automatic" => "auto",
            "ru" | "russian" | "русский" => "ru",
            "uk" | "ua" | "ukrainian" | "українська" => "uk",
            "en" | "english" => "en",
            _ => return Err("Choose Auto, Russian, Ukrainian or English for recognition.".into()),
        }
        .into();
        self.whisper_model = match self.whisper_model.trim().to_lowercase().as_str() {
            "base" | "ggml-base.bin" => "base",
            "small" | "ggml-small.bin" => "small",
            "medium" | "ggml-medium.bin" => "medium",
            "large-v3-turbo" | "ggml-large-v3-turbo.bin" => "large-v3-turbo",
            _ => return Err("Choose a supported local Whisper model.".into()),
        }
        .into();
        if !matches!(
            self.openai_model.as_str(),
            "gpt-4o-mini-transcribe" | "gpt-4o-transcribe" | "gpt-transcribe" | "whisper-1"
        ) {
            return Err("Choose a supported OpenAI transcription model.".into());
        }
        self.hints = normalize_hints(&self.hints)?;
        Ok(self)
    }
    /// Computer sound defaults to OpenAI whenever a key is saved (C# SpeechSettings.Resolve).
    pub fn backend_with_key(&self, place: Place, key_configured: bool) -> Backend {
        match (place, self.system_backend) {
            (Place::ComputerSound, None) if key_configured => Backend::OpenAi,
            _ => self.backend_for(place),
        }
    }
    pub fn backend_for(&self, place: Place) -> Backend {
        match place {
            Place::Main => None,
            Place::Sessions => self.session_backend,
            Place::Questions => self.question_backend,
            Place::ComputerSound => self.system_backend,
        }
        .unwrap_or(self.backend)
    }
    pub fn model_filename(&self) -> Result<&'static str, String> {
        match self.whisper_model.as_str() {
            "base" => Ok("ggml-base.bin"),
            "small" => Ok("ggml-small.bin"),
            "medium" => Ok("ggml-medium.bin"),
            "large-v3-turbo" => Ok("ggml-large-v3-turbo.bin"),
            _ => Err("Invalid Whisper model.".into()),
        }
    }
    /// Explicit migration only. Never imports ProtectedKey, paths or implicit cloud selection.
    pub fn from_legacy(value: &Value) -> Result<Self, String> {
        let mut p = Self::default();
        if let Some(v) = value.get("Cloud").and_then(Value::as_bool) {
            p.backend = if v { Backend::OpenAi } else { Backend::Whisper };
        }
        if let Some(v) = value.get("Local").and_then(Value::as_u64) {
            p.whisper_model = match v {
                0 => "base",
                1 => "small",
                2 => "medium",
                3 => "large-v3-turbo",
                _ => return Err("Invalid legacy Whisper model index.".into()),
            }
            .into();
        }
        if let Some(v) = value.get("Remote").and_then(Value::as_u64) {
            p.openai_model = match v {
                0 => "gpt-transcribe",
                1 => "gpt-4o-mini-transcribe",
                2 => "gpt-4o-transcribe",
                _ => return Err("Invalid legacy OpenAI model index.".into()),
            }
            .into();
        }
        if let Some(v) = value.get("WhisperHints").and_then(Value::as_str) {
            p.hints = v.into();
        }
        for (key, target) in [
            ("SessionCloud", &mut p.session_backend),
            ("QuestionCloud", &mut p.question_backend),
            ("ComputerSoundCloud", &mut p.system_backend),
        ] {
            if let Some(v) = value.get(key).and_then(Value::as_bool) {
                *target = Some(if v { Backend::OpenAi } else { Backend::Whisper });
            }
        }
        if let Some(v) = value.get("Language").and_then(Value::as_str) {
            p.language = v.into();
        }
        if let Some(v) = value.get("Microphone").and_then(Value::as_str) {
            p.microphone = Some(v.into());
        }
        p.validate()
    }
}
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct Shortcuts {
    pub review: Option<String>,
    pub auto_send: Option<String>,
    pub send_preview: Option<String>,
    pub dictate: Option<String>,
    pub shared_chat: Option<String>,
    pub quick: Option<String>,
    pub deep: Option<String>,
    pub system: Option<String>,
    pub stop_audio: Option<String>,
    pub anywhere: Option<String>,
}
impl Shortcuts {
    pub fn validate(mut self) -> Result<Self, String> {
        let mut seen = HashSet::new();
        for entry in [
            &mut self.review,
            &mut self.auto_send,
            &mut self.send_preview,
            &mut self.dictate,
            &mut self.shared_chat,
            &mut self.quick,
            &mut self.deep,
            &mut self.system,
            &mut self.stop_audio,
            &mut self.anywhere,
        ] {
            let Some(value) = entry.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
                *entry = None;
                continue;
            };
            let normalized = value.replace("Win+", "Super+").replace("Control+", "Ctrl+");
            let key = normalized
                .parse::<Shortcut>()
                .map_err(|e| format!("Invalid voice shortcut: {e}"))?;
            let function_only = normalized
                .to_ascii_uppercase()
                .strip_prefix('F')
                .and_then(|n| n.parse::<u8>().ok())
                .is_some_and(|n| (1..=24).contains(&n));
            if key.mods.is_empty() && !function_only {
                return Err("Voice shortcuts must contain a modifier.".into());
            }
            if !seen.insert(key) {
                return Err("Choose a distinct shortcut for every voice action.".into());
            }
            *entry = Some(key.to_string());
        }
        Ok(self)
    }
    pub fn from_legacy(value: &Value) -> Result<Self, String> {
        fn convert(value: Option<&Value>) -> Result<Option<String>, String> {
            let Some(v) = value.filter(|v| !v.is_null()) else {
                return Ok(None);
            };
            if let Some(s) = v.as_str() {
                return Ok(Some(s.into()));
            }
            let modifiers = v
                .get("Modifiers")
                .and_then(Value::as_u64)
                .ok_or("Invalid legacy shortcut modifiers")?;
            let key = v
                .get("Key")
                .and_then(Value::as_u64)
                .ok_or("Invalid legacy shortcut key")?;
            if modifiers & !15 != 0 {
                return Err("Invalid legacy shortcut modifiers".into());
            }
            let mut parts = vec![];
            if modifiers & 8 != 0 {
                parts.push("Super".into());
            }
            if modifiers & 2 != 0 {
                parts.push("Ctrl".into());
            }
            if modifiers & 1 != 0 {
                parts.push("Alt".into());
            }
            if modifiers & 4 != 0 {
                parts.push("Shift".into());
            }
            parts.push(match key {
                32 => "Space".into(),
                48..=57 | 65..=90 => (key as u8 as char).to_string(),
                112..=135 => format!("F{}", key - 111),
                _ => return Err("Unsupported legacy shortcut key".into()),
            });
            Ok(Some(parts.join("+")))
        }
        Self {
            review: convert(value.get("Preview"))?,
            auto_send: convert(value.get("Background"))?,
            send_preview: convert(value.get("Send"))?,
            dictate: convert(value.get("Dictation"))?,
            shared_chat: convert(value.get("Shared"))?,
            quick: convert(value.get("Short"))?,
            deep: convert(value.get("Long"))?,
            system: convert(value.get("Loopback"))?,
            stop_audio: convert(value.get("StopSpeech"))?,
            anywhere: convert(value.get("Anywhere"))?,
        }
        .validate()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn defaults_are_local_base_and_deduplicated() {
        let p = Preferences::default().validate().unwrap();
        assert_eq!(p.backend_for(Place::ComputerSound), Backend::Whisper);
        assert_eq!(p.model_filename().unwrap(), "ggml-base.bin");
        assert_eq!(
            normalize_hints(" Codex\r\nCODEX\nMCP\n").unwrap(),
            "Codex\nMCP"
        );
    }
    #[test]
    fn computer_sound_uses_openai_by_default_when_a_key_exists() {
        let mut p = Preferences::default().validate().unwrap();
        assert_eq!(p.backend_with_key(Place::ComputerSound, false), Backend::Whisper);
        assert_eq!(p.backend_with_key(Place::ComputerSound, true), Backend::OpenAi);
        assert_eq!(p.backend_with_key(Place::Sessions, true), Backend::Whisper);
        p.system_backend = Some(Backend::Whisper);
        assert_eq!(p.backend_with_key(Place::ComputerSound, true), Backend::Whisper);
    }
    #[test]
    fn migrates_without_key_or_implicit_cloud() {
        let p=Preferences::from_legacy(&json!({"Local":1,"Remote":1,"ProtectedKey":"not-copied","WhisperHints":"MCP\nMCP","QuestionCloud":true})).unwrap();
        assert_eq!(p.whisper_model, "small");
        assert_eq!(p.backend, Backend::Whisper);
        assert_eq!(p.backend_for(Place::Questions), Backend::OpenAi);
        assert_eq!(p.hints, "MCP");
        assert!(!serde_json::to_string(&p).unwrap().contains("not-copied"));
    }
    #[test]
    fn validates_aliases_and_limits() {
        let p = Preferences {
            language: "ua".into(),
            ..Preferences::default()
        }
        .validate()
        .unwrap();
        assert_eq!(p.language, "uk");
        assert!(normalize_hints(&"x".repeat(501)).is_err());
        assert!(Preferences {
            whisper_model: "../../model".into(),
            ..Preferences::default()
        }
        .validate()
        .is_err());
    }
    #[test]
    fn maps_legacy_keys_and_rejects_duplicate_actions() {
        let s = Shortcuts::from_legacy(
            &json!({"Preview":{"Modifiers":6,"Key":90},"Background":{"Modifiers":7,"Key":88}}),
        )
        .unwrap();
        assert!(s.review.is_some());
        assert!(s.auto_send.is_some());
        assert!(Shortcuts {
            review: Some("Ctrl+Alt+Z".into()),
            quick: Some("ctrl+alt+Z".into()),
            ..Shortcuts::default()
        }
        .validate()
        .is_err());
    }
}

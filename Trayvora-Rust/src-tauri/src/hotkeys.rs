use serde::{Deserialize, Serialize};
use tauri::AppHandle;
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Modifiers, Shortcut};

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Preferences {
    pub dictate: Option<String>,
    pub anywhere: Option<String>,
    pub desktop_dictation: Option<String>,
    pub stop_audio: Option<String>,
    pub system_audio: Option<String>,
    pub auto_send: Option<String>,
    pub review: Option<String>,
    pub send_review: Option<String>,
    pub quick: Option<String>,
    pub deep: Option<String>,
}

#[derive(Clone, Copy, Default)]
pub struct Shortcuts {
    dictate: Option<Shortcut>,
    anywhere: Option<Shortcut>,
    desktop_dictation: Option<Shortcut>,
    stop_audio: Option<Shortcut>,
    system_audio: Option<Shortcut>,
    auto_send: Option<Shortcut>,
    review: Option<Shortcut>,
    send_review: Option<Shortcut>,
    quick: Option<Shortcut>,
    deep: Option<Shortcut>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Dictate,
    Anywhere,
    DesktopDictation,
    StopAudio,
    SystemAudio,
    AutoSend,
    Review,
    SendReview,
    Quick,
    Deep,
}

impl Preferences {
    /// Distinct defaults from the C# app (VoiceHotkeys), used only while nothing has been saved.
    pub fn defaults() -> Self {
        let pick = |key: &str| Some(format!("Ctrl+Alt+Shift+{key}"));
        Self {
            review: Some("Ctrl+Shift+Z".into()),
            auto_send: pick("X"),
            send_review: pick("V"),
            dictate: pick("D"),
            deep: pick("L"),
            quick: pick("Q"),
            system_audio: pick("W"),
            stop_audio: pick("S"),
            anywhere: pick("A"),
            desktop_dictation: None,
        }
    }

    fn entries(&self) -> [(Action, &Option<String>); 10] {
        [
            (Action::Dictate, &self.dictate),
            (Action::Anywhere, &self.anywhere),
            (Action::DesktopDictation, &self.desktop_dictation),
            (Action::StopAudio, &self.stop_audio),
            (Action::SystemAudio, &self.system_audio),
            (Action::AutoSend, &self.auto_send),
            (Action::Review, &self.review),
            (Action::SendReview, &self.send_review),
            (Action::Quick, &self.quick),
            (Action::Deep, &self.deep),
        ]
    }
}

impl Action {
    pub fn label(self) -> &'static str {
        match self {
            Self::Dictate => "Dictate to composer",
            Self::Anywhere => "Dictate anywhere",
            Self::DesktopDictation => "Dictate into Codex Desktop",
            Self::StopAudio => "Stop audio",
            Self::SystemAudio => "Ask about system audio",
            Self::AutoSend => "Record and send in background",
            Self::Review => "Record and review",
            Self::SendReview => "Send reviewed transcript",
            Self::Quick => "Quick question by voice",
            Self::Deep => "Deep question by voice",
        }
    }
}

/// Space, letters, digits and F1-F24 (C# HotkeyShortcut.IsSupportedKey). A global shortcut needs
/// Ctrl, Alt or Win; Shift alone would block typing. F-keys may also be used alone.
fn parse_key(value: &str) -> Result<Shortcut, String> {
    let key = value
        .parse::<Shortcut>()
        .map_err(|error| format!("Invalid shortcut {value}: {error}"))?;
    let code = format!("{:?}", key.key);
    let function = code
        .strip_prefix('F')
        .and_then(|n| n.parse::<u8>().ok())
        .is_some_and(|n| (1..=24).contains(&n));
    let supported = function
        || code == "Space"
        || (code.len() == 4 && code.starts_with("Key"))
        || (code.len() == 6 && code.starts_with("Digit"));
    if !supported {
        return Err(format!(
            "{value}: use a letter, digit, Space or F1-F24 for a global shortcut."
        ));
    }
    let strong = Modifiers::CONTROL | Modifiers::ALT | Modifiers::SUPER;
    if !key.mods.intersects(strong) && !function {
        return Err(format!(
            "{value}: a global shortcut must include Ctrl, Alt or Win (F-keys may be used alone)."
        ));
    }
    Ok(key)
}

/// Registers and releases global shortcuts. Implemented by the app and by tests.
pub trait Registrar {
    fn register(&mut self, key: Shortcut) -> Result<(), String>;
    fn unregister(&mut self, key: Shortcut) -> Result<(), String>;
}

pub struct AppRegistrar<'a>(pub &'a AppHandle);

impl Registrar for AppRegistrar<'_> {
    fn register(&mut self, key: Shortcut) -> Result<(), String> {
        self.0
            .global_shortcut()
            .register(key)
            .map_err(|error| error.to_string())
    }
    fn unregister(&mut self, key: Shortcut) -> Result<(), String> {
        self.0
            .global_shortcut()
            .unregister(key)
            .map_err(|error| error.to_string())
    }
}

impl Shortcuts {
    /// Strict parsing for saving: every entry must be valid and distinct.
    pub fn parse(preferences: &Preferences) -> Result<Self, String> {
        let (keys, problems) = Self::parse_lenient(preferences);
        match problems.into_iter().next() {
            Some(problem) => Err(problem),
            None => Ok(keys),
        }
    }

    /// Startup parsing: an invalid or repeated entry is skipped with a warning instead of
    /// disabling every shortcut.
    pub fn parse_lenient(preferences: &Preferences) -> (Self, Vec<String>) {
        let mut keys = Self::default();
        let mut problems = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for (action, value) in preferences.entries() {
            let Some(value) = value.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
                continue;
            };
            match parse_key(value) {
                Ok(key) if seen.insert(key) => *keys.slot(action) = Some(key),
                Ok(_) => problems.push("Choose a different shortcut for each audio action.".into()),
                Err(error) => problems.push(format!("{}: {error}", action.label())),
            }
        }
        (keys, problems)
    }

    fn slot(&mut self, action: Action) -> &mut Option<Shortcut> {
        match action {
            Action::Dictate => &mut self.dictate,
            Action::Anywhere => &mut self.anywhere,
            Action::DesktopDictation => &mut self.desktop_dictation,
            Action::StopAudio => &mut self.stop_audio,
            Action::SystemAudio => &mut self.system_audio,
            Action::AutoSend => &mut self.auto_send,
            Action::Review => &mut self.review,
            Action::SendReview => &mut self.send_review,
            Action::Quick => &mut self.quick,
            Action::Deep => &mut self.deep,
        }
    }

    fn entries(self) -> impl Iterator<Item = (Action, Shortcut)> {
        [
            (Action::Dictate, self.dictate),
            (Action::Anywhere, self.anywhere),
            (Action::DesktopDictation, self.desktop_dictation),
            (Action::StopAudio, self.stop_audio),
            (Action::SystemAudio, self.system_audio),
            (Action::AutoSend, self.auto_send),
            (Action::Review, self.review),
            (Action::SendReview, self.send_review),
            (Action::Quick, self.quick),
            (Action::Deep, self.deep),
        ]
        .into_iter()
        .filter_map(|(action, key)| key.map(|key| (action, key)))
    }

    fn keys(self) -> impl Iterator<Item = Shortcut> {
        self.entries().map(|(_, key)| key)
    }

    pub fn action(self, key: &Shortcut) -> Option<Action> {
        self.entries()
            .find(|(_, candidate)| candidate == key)
            .map(|(action, _)| action)
    }

    /// Registers each shortcut separately (C# VoiceHotkeyBindings.Apply). When `persist` is set, a
    /// shortcut that cannot be registered rejects the whole change and keeps the previous bindings.
    /// Otherwise it is skipped with a warning so one conflict does not disable the others.
    pub fn apply(
        &mut self,
        registrar: &mut dyn Registrar,
        next: Self,
        persist: bool,
    ) -> Result<Vec<String>, String> {
        let mut installed = next;
        let mut registered = Vec::new();
        let mut warnings = Vec::new();
        for (action, key) in next.entries().filter(|(_, key)| self.action(key).is_none()) {
            if let Err(error) = registrar.register(key) {
                let warning = format!("{key} is unavailable for {}: {error}", action.label());
                if persist {
                    for added in registered {
                        let _ = registrar.unregister(added);
                    }
                    return Err(warning);
                }
                *installed.slot(action) = None;
                warnings.push(warning);
                continue;
            }
            registered.push(key);
        }
        let mut removed = Vec::new();
        for key in self.keys().filter(|key| next.action(key).is_none()) {
            if let Err(error) = registrar.unregister(key) {
                if persist {
                    for added in registered {
                        let _ = registrar.unregister(added);
                    }
                    for previous in removed {
                        let _ = registrar.register(previous);
                    }
                    return Err(format!("Could not release {key}: {error}"));
                }
                warnings.push(format!("Could not release {key}: {error}"));
                continue;
            }
            removed.push(key);
        }
        *self = installed;
        Ok(warnings)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_duplicate_and_unmodified_keys() {
        for settings in [
            Preferences {
                dictate: Some("Alt+F9".into()),
                stop_audio: Some("alt+F9".into()),
                ..Preferences::default()
            },
            Preferences {
                dictate: Some("A".into()),
                ..Preferences::default()
            },
        ] {
            assert!(Shortcuts::parse(&settings).is_err());
        }
    }

    #[test]
    fn permits_empty_settings_and_resolves_the_configured_action() {
        assert!(Shortcuts::parse(&Preferences::default())
            .unwrap()
            .keys()
            .next()
            .is_none());
        let keys = Shortcuts::parse(&Preferences {
            dictate: Some("Ctrl+Alt+F9".into()),
            ..Preferences::default()
        })
        .unwrap();
        assert!(keys.action(&"Ctrl+Alt+F9".parse().unwrap()) == Some(Action::Dictate));
    }
    #[test]
    fn all_voice_actions_are_distinct_and_optional() {
        let settings = Preferences {
            dictate: Some("Ctrl+Alt+F1".into()),
            stop_audio: Some("Ctrl+Alt+F2".into()),
            system_audio: Some("Ctrl+Alt+F3".into()),
            auto_send: Some("Ctrl+Alt+F4".into()),
            review: Some("Ctrl+Alt+F5".into()),
            send_review: Some("Ctrl+Alt+F6".into()),
            quick: Some("Ctrl+Alt+F7".into()),
            deep: Some("Ctrl+Alt+F8".into()),
            anywhere: Some("Ctrl+Alt+F9".into()),
            desktop_dictation: Some("Ctrl+Alt+F10".into()),
        };
        let keys = Shortcuts::parse(&settings).unwrap();
        assert_eq!(keys.keys().count(), 10);
        for (key, action) in [
            ("Ctrl+Alt+F1", Action::Dictate),
            ("Ctrl+Alt+F2", Action::StopAudio),
            ("Ctrl+Alt+F3", Action::SystemAudio),
            ("Ctrl+Alt+F4", Action::AutoSend),
            ("Ctrl+Alt+F5", Action::Review),
            ("Ctrl+Alt+F6", Action::SendReview),
            ("Ctrl+Alt+F7", Action::Quick),
            ("Ctrl+Alt+F8", Action::Deep),
            ("Ctrl+Alt+F9", Action::Anywhere),
            ("Ctrl+Alt+F10", Action::DesktopDictation),
        ] {
            assert_eq!(keys.action(&key.parse().unwrap()), Some(action));
        }
        let restored: Preferences = serde_json::from_str(
            r#"{"dictate":"Ctrl+Alt+F1","stopAudio":"Ctrl+Alt+F2","systemAudio":"Ctrl+Alt+F3"}"#,
        )
        .unwrap();
        assert_eq!(Shortcuts::parse(&restored).unwrap().keys().count(), 3);
        assert!(
            restored.auto_send.is_none()
                && restored.review.is_none()
                && restored.send_review.is_none()
                && restored.quick.is_none()
                && restored.deep.is_none()
        );
    }
    #[test]
    fn rejects_new_action_collisions_with_old_or_other_new_actions() {
        for settings in [
            Preferences {
                dictate: Some("Alt+F9".into()),
                auto_send: Some("alt+F9".into()),
                ..Default::default()
            },
            Preferences {
                review: Some("Ctrl+F9".into()),
                send_review: Some("Ctrl+F9".into()),
                ..Default::default()
            },
            Preferences {
                deep: Some("Shift+F9".into()),
                quick: Some("shift+f9".into()),
                ..Default::default()
            },
        ] {
            assert!(Shortcuts::parse(&settings).is_err());
        }
    }

    #[test]
    fn bare_function_keys_are_allowed_and_shift_only_is_rejected() {
        for valid in ["F9", "Shift+F12", "Ctrl+Space", "Alt+1", "Super+K", "Ctrl+Alt+Shift+D"] {
            assert!(parse_key(valid).is_ok(), "{valid}");
        }
        for invalid in ["Shift+A", "A", "Ctrl+Enter", "Ctrl+Shift+Enter", "Alt+Tab", "Shift+1"] {
            assert!(parse_key(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn defaults_are_distinct_and_valid() {
        let defaults = Preferences::defaults();
        let keys = Shortcuts::parse(&defaults).unwrap();
        assert_eq!(keys.keys().count(), 9);
        assert_eq!(
            keys.action(&"Ctrl+Shift+Z".parse().unwrap()),
            Some(Action::Review)
        );
        assert_eq!(
            keys.action(&"Ctrl+Alt+Shift+S".parse().unwrap()),
            Some(Action::StopAudio)
        );
    }

    #[derive(Default)]
    struct Fake {
        taken: Vec<Shortcut>,
        active: Vec<Shortcut>,
    }
    impl Registrar for Fake {
        fn register(&mut self, key: Shortcut) -> Result<(), String> {
            if self.taken.contains(&key) || self.active.contains(&key) {
                return Err("already registered".into());
            }
            self.active.push(key);
            Ok(())
        }
        fn unregister(&mut self, key: Shortcut) -> Result<(), String> {
            self.active.retain(|active| *active != key);
            Ok(())
        }
    }

    #[test]
    fn one_conflict_at_startup_warns_and_keeps_the_other_shortcuts() {
        let conflict: Shortcut = "Ctrl+Alt+Shift+Q".parse().unwrap();
        let mut registrar = Fake {
            taken: vec![conflict],
            ..Default::default()
        };
        let mut active = Shortcuts::default();
        let warnings = active
            .apply(
                &mut registrar,
                Shortcuts::parse(&Preferences::defaults()).unwrap(),
                false,
            )
            .unwrap();
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("Quick question by voice"));
        assert_eq!(registrar.active.len(), 8);
        assert_eq!(active.action(&conflict), None);
        assert_eq!(
            active.action(&"Ctrl+Alt+Shift+D".parse().unwrap()),
            Some(Action::Dictate)
        );
    }

    #[test]
    fn a_failed_save_keeps_the_previous_bindings() {
        let previous = Shortcuts::parse(&Preferences {
            dictate: Some("Ctrl+Alt+U".into()),
            ..Default::default()
        })
        .unwrap();
        let conflict: Shortcut = "Ctrl+Alt+J".parse().unwrap();
        let mut registrar = Fake {
            taken: vec![conflict],
            ..Default::default()
        };
        let mut active = Shortcuts::default();
        active.apply(&mut registrar, previous, true).unwrap();
        let candidate = Shortcuts::parse(&Preferences {
            dictate: Some("Ctrl+Alt+K".into()),
            quick: Some("Ctrl+Alt+J".into()),
            ..Default::default()
        })
        .unwrap();
        let error = active.apply(&mut registrar, candidate, true).unwrap_err();
        assert!(error.contains("Ctrl+Alt+J") || error.contains("KeyJ"), "{error}");
        assert_eq!(registrar.active, ["Ctrl+Alt+U".parse::<Shortcut>().unwrap()]);
        assert_eq!(
            active.action(&"Ctrl+Alt+U".parse().unwrap()),
            Some(Action::Dictate)
        );
        // A successful change releases the replaced shortcut.
        let next = Shortcuts::parse(&Preferences {
            dictate: Some("Ctrl+Alt+K".into()),
            ..Default::default()
        })
        .unwrap();
        assert!(active.apply(&mut registrar, next, true).unwrap().is_empty());
        assert_eq!(registrar.active, ["Ctrl+Alt+K".parse::<Shortcut>().unwrap()]);
    }
}

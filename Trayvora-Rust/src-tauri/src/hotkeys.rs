use serde::{Deserialize, Serialize};
use tauri::AppHandle;
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut};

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

impl Shortcuts {
    pub fn parse(preferences: &Preferences) -> Result<Self, String> {
        fn parse_key(value: &Option<String>) -> Result<Option<Shortcut>, String> {
            let Some(value) = value.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
                return Ok(None);
            };
            let key = value
                .parse::<Shortcut>()
                .map_err(|error| format!("Invalid shortcut: {error}"))?;
            if key.mods.is_empty() {
                return Err("A global shortcut must include Ctrl, Alt, Shift or Super.".into());
            }
            Ok(Some(key))
        }
        let keys = Self {
            dictate: parse_key(&preferences.dictate)?,
            anywhere: parse_key(&preferences.anywhere)?,
            desktop_dictation: parse_key(&preferences.desktop_dictation)?,
            stop_audio: parse_key(&preferences.stop_audio)?,
            system_audio: parse_key(&preferences.system_audio)?,
            auto_send: parse_key(&preferences.auto_send)?,
            review: parse_key(&preferences.review)?,
            send_review: parse_key(&preferences.send_review)?,
            quick: parse_key(&preferences.quick)?,
            deep: parse_key(&preferences.deep)?,
        };
        let mut seen = std::collections::HashSet::new();
        if keys.keys().any(|key| !seen.insert(key)) {
            return Err("Choose a different shortcut for each audio action.".into());
        }
        Ok(keys)
    }

    fn keys(self) -> impl Iterator<Item = Shortcut> {
        [
            self.dictate,
            self.anywhere,
            self.desktop_dictation,
            self.stop_audio,
            self.system_audio,
            self.auto_send,
            self.review,
            self.send_review,
            self.quick,
            self.deep,
        ]
        .into_iter()
        .flatten()
    }

    pub fn action(self, key: &Shortcut) -> Option<Action> {
        if self.dictate.as_ref() == Some(key) {
            Some(Action::Dictate)
        } else if self.anywhere.as_ref() == Some(key) {
            Some(Action::Anywhere)
        } else if self.desktop_dictation.as_ref() == Some(key) {
            Some(Action::DesktopDictation)
        } else if self.stop_audio.as_ref() == Some(key) {
            Some(Action::StopAudio)
        } else if self.system_audio.as_ref() == Some(key) {
            Some(Action::SystemAudio)
        } else if self.auto_send.as_ref() == Some(key) {
            Some(Action::AutoSend)
        } else if self.review.as_ref() == Some(key) {
            Some(Action::Review)
        } else if self.send_review.as_ref() == Some(key) {
            Some(Action::SendReview)
        } else if self.quick.as_ref() == Some(key) {
            Some(Action::Quick)
        } else if self.deep.as_ref() == Some(key) {
            Some(Action::Deep)
        } else {
            None
        }
    }

    pub fn apply(&mut self, app: &AppHandle, next: Self) -> Result<(), String> {
        let global = app.global_shortcut();
        let mut registered = Vec::new();
        for key in next.keys().filter(|key| self.action(key).is_none()) {
            if let Err(error) = global.register(key) {
                for added in registered {
                    let _ = global.unregister(added);
                }
                return Err(format!("Could not register {key}: {error}"));
            }
            registered.push(key);
        }
        let mut removed = Vec::new();
        for key in self.keys().filter(|key| next.action(key).is_none()) {
            if let Err(error) = global.unregister(key) {
                for added in registered {
                    let _ = global.unregister(added);
                }
                for previous in removed {
                    let _ = global.register(previous);
                }
                return Err(format!("Could not release {key}: {error}"));
            }
            removed.push(key);
        }
        *self = next;
        Ok(())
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
                deep: Some("F9".into()),
                ..Default::default()
            },
        ] {
            assert!(Shortcuts::parse(&settings).is_err());
        }
    }
}

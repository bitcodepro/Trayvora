//! Interface language and the default number of discussion rounds, stored in settings.json.
use crate::{mcp, AppState};
use serde::Serialize;
use serde_json::Value;

pub(crate) const DEFAULT_ROUNDS: u8 = 5;
pub(crate) const MIN_ROUNDS: u8 = 1;
pub(crate) const MAX_ROUNDS: u8 = 10;
pub(crate) const LANGUAGES: [&str; 2] = ["en", "uk"];

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ShellPreferences {
    ui_language: String,
    discussion_rounds: u8,
}

/// How many times the lead hands the plan to the other agent in a discussion without an explicit count.
pub(crate) fn discussion_rounds(settings: &Value) -> u8 {
    settings["discussionRounds"]
        .as_u64()
        .map(|rounds| rounds.clamp(MIN_ROUNDS.into(), MAX_ROUNDS.into()) as u8)
        .unwrap_or(DEFAULT_ROUNDS)
}

pub(crate) fn ui_language(settings: &Value) -> String {
    settings["uiLanguage"]
        .as_str()
        .filter(|code| LANGUAGES.contains(code))
        .unwrap_or("en")
        .to_owned()
}

fn view(settings: &Value) -> ShellPreferences {
    ShellPreferences {
        ui_language: ui_language(settings),
        discussion_rounds: discussion_rounds(settings),
    }
}

pub(crate) fn save_language(root: &std::path::Path, language: &str) -> Result<Value, String> {
    if !LANGUAGES.contains(&language) {
        return Err("Choose English or Ukrainian.".into());
    }
    mcp::update_settings(root, |mut settings| {
        settings["uiLanguage"] = language.into();
        Ok(settings)
    })
}

pub(crate) fn save_rounds(root: &std::path::Path, rounds: u8) -> Result<Value, String> {
    if !(MIN_ROUNDS..=MAX_ROUNDS).contains(&rounds) {
        return Err("Choose between one and ten discussion rounds.".into());
    }
    mcp::update_settings(root, |mut settings| {
        settings["discussionRounds"] = rounds.into();
        Ok(settings)
    })
}

#[tauri::command]
pub(crate) fn get_shell_preferences(engine: AppState<'_>) -> Result<ShellPreferences, String> {
    Ok(view(&engine.store.load_settings()?))
}

#[tauri::command]
pub(crate) fn save_ui_language(
    engine: AppState<'_>,
    language: String,
) -> Result<ShellPreferences, String> {
    Ok(view(&save_language(&engine.data_root, &language)?))
}

#[tauri::command]
pub(crate) fn save_discussion_rounds(
    engine: AppState<'_>,
    rounds: u8,
) -> Result<ShellPreferences, String> {
    Ok(view(&save_rounds(&engine.data_root, rounds)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn rounds_and_language_are_validated_and_kept_with_other_settings() {
        let folder = tempfile::tempdir().unwrap();
        let store = crate::storage::Store::new(folder.path().to_owned()).unwrap();
        store.save_settings(&json!({"theme":"light"})).unwrap();
        assert_eq!(
            discussion_rounds(&store.load_settings().unwrap()),
            DEFAULT_ROUNDS
        );
        assert!(save_rounds(folder.path(), 0).is_err());
        assert!(save_rounds(folder.path(), 11).is_err());
        save_rounds(folder.path(), 3).unwrap();
        assert!(save_language(folder.path(), "ru").is_err());
        save_language(folder.path(), "uk").unwrap();
        let saved = store.load_settings().unwrap();
        assert_eq!(saved["theme"], "light");
        assert_eq!(
            view(&saved),
            ShellPreferences {
                ui_language: "uk".into(),
                discussion_rounds: 3
            }
        );
        assert_eq!(
            discussion_rounds(&json!({"discussionRounds": 40})),
            MAX_ROUNDS
        );
        assert_eq!(ui_language(&json!({"uiLanguage": "xx"})), "en");
    }
}

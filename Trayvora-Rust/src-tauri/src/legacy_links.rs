//! Classic's voice-window chat targets and Codex Desktop registrations:
//!
//! - `desktop-chat.json` (the shared Codex Desktop chat) becomes a discussion linked to that chat.
//! - `claude-route.json` (Claude executable, profile and chat) fills the Claude executable and
//!   profile settings when they are empty and becomes a discussion bound to that Claude chat.
//! - `codex-pending-chats.json` (chats Trayvora created that still wait to appear in Codex
//!   Desktop's list) is handed to [`crate::codex_registry`].
//!
//! A chat that a discussion already links to is not linked a second time, so importing again
//! creates nothing new.
use crate::{claude_binding::ClaudeBinding, legacy_catalog, storage::Store};
use serde_json::{json, Value};
use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
};
use uuid::Uuid;

const LIMIT: u64 = 64 * 1024;
const DESKTOP: &str = "desktop-chat.json";
const CLAUDE: &str = "claude-route.json";
const PENDING: &str = "codex-pending-chats.json";

#[derive(Debug, Default)]
pub(crate) struct DesktopChat {
    profile: Option<PathBuf>,
    id: Option<String>,
    title: Option<String>,
}

#[derive(Debug)]
pub(crate) struct ClaudeChat {
    id: String,
    title: String,
    workspace: PathBuf,
}

#[derive(Debug, Default)]
pub(crate) struct LinksPlan {
    desktop: Option<DesktopChat>,
    claude_executable: Option<String>,
    claude_profile: Option<PathBuf>,
    claude_chat: Option<ClaudeChat>,
    pending: Vec<String>,
    pub warnings: Vec<String>,
}

fn read(directory: &Path, name: &str, warnings: &mut Vec<String>) -> Option<Value> {
    let path = directory.join(name);
    if std::fs::symlink_metadata(&path).is_err_and(|error| error.kind() == ErrorKind::NotFound) {
        return None;
    }
    match legacy_catalog::bounded_json(&path, LIMIT) {
        Ok(value) => Some(value),
        Err(_) => {
            warnings.push(format!(
                "{name}: expected a readable settings JSON file up to 64 KB."
            ));
            None
        }
    }
}

fn text(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty() && !text.chars().any(char::is_control))
        .map(str::to_owned)
}

fn thread(value: &Value, key: &str) -> Option<String> {
    text(value, key)
        .and_then(|id| Uuid::parse_str(&id).ok())
        .filter(|id| !id.is_nil())
        .map(|id| id.to_string())
}

fn absolute(path: Option<String>) -> Option<PathBuf> {
    path.map(PathBuf::from).filter(|path| path.is_absolute())
}

pub(crate) fn load(directory: &Path) -> LinksPlan {
    let mut plan = LinksPlan::default();
    let warnings = &mut plan.warnings;
    if let Some(value) = read(directory, DESKTOP, warnings) {
        let chat = DesktopChat {
            profile: absolute(text(&value, "Profile")),
            id: thread(&value, "ChatId"),
            title: text(&value, "ChatTitle"),
        };
        if value.get("ChatId").is_some_and(|id| !id.is_null()) && chat.id.is_none() {
            warnings.push(format!(
                "{DESKTOP}: the Codex Desktop chat ID is not valid."
            ));
        }
        plan.desktop = Some(chat);
    }
    if let Some(value) = read(directory, CLAUDE, warnings) {
        plan.claude_executable =
            text(&value, "Executable").filter(|path| Path::new(path).is_absolute());
        plan.claude_profile = absolute(text(&value, "Profile"));
        if let Some(chat) = value.get("Chat").filter(|chat| !chat.is_null()) {
            match (thread(chat, "Id"), absolute(text(chat, "Workspace"))) {
                (Some(id), Some(workspace)) => {
                    plan.claude_chat = Some(ClaudeChat {
                        title: text(chat, "Title")
                            .unwrap_or_else(|| format!("Claude chat {}", &id[..8])),
                        id,
                        workspace,
                    })
                }
                _ => warnings.push(format!(
                    "{CLAUDE}: the Claude chat has no valid ID or working folder."
                )),
            }
        }
    }
    if let Some(value) = read(directory, PENDING, warnings) {
        match value.as_array() {
            Some(items) => {
                plan.pending = items
                    .iter()
                    .filter_map(Value::as_str)
                    .filter_map(|id| Uuid::parse_str(id.trim()).ok())
                    .filter(|id| !id.is_nil())
                    .map(|id| id.to_string())
                    .collect();
                plan.pending.dedup();
            }
            None => warnings.push(format!("{PENDING}: expected a list of chat IDs.")),
        }
    }
    plan
}

impl LinksPlan {
    pub(crate) fn labels(&self) -> Vec<&'static str> {
        let mut labels = Vec::new();
        if self.desktop.as_ref().is_some_and(|chat| chat.id.is_some()) {
            labels.push("Codex Desktop chat");
        }
        if self.claude_chat.is_some()
            || self.claude_executable.is_some()
            || self.claude_profile.is_some()
        {
            labels.push("Claude chat and profile");
        }
        if !self.pending.is_empty() {
            labels.push("pending Codex Desktop chats");
        }
        labels
    }

    /// Sets the Claude executable and profile from Classic only where none is set here.
    pub(crate) fn merge_settings(&mut self, mut stored: Value) -> Value {
        if !stored.is_object() {
            stored = json!({});
        }
        let empty = |stored: &Value, key: &str| {
            stored
                .get(key)
                .and_then(Value::as_str)
                .is_none_or(|value| value.trim().is_empty())
        };
        if let Some(executable) = &self.claude_executable {
            if !Path::new(executable).is_file() {
                self.warnings.push(format!(
                    "{CLAUDE}: the Claude executable {executable} was not found and was not imported."
                ));
            } else if empty(&stored, "claudePath") {
                stored["claudePath"] = json!(executable);
            }
        }
        if let Some(profile) = &self.claude_profile {
            if !profile.is_dir() {
                self.warnings.push(format!(
                    "{CLAUDE}: the Claude profile folder {} was not found and was not imported.",
                    profile.display()
                ));
            } else if empty(&stored, "claudeProfile") {
                stored["claudeProfile"] = json!(profile);
            }
        }
        stored
    }

    /// Links the Classic chats to discussions and hands over the waiting Codex Desktop chats.
    /// Returns the discussions it created.
    pub(crate) fn apply(
        &mut self,
        store: &Store,
        data_root: &Path,
    ) -> Result<Vec<crate::storage::Session>, String> {
        let sessions = store.list_sessions()?;
        let mut created = Vec::new();
        if let Some(chat) = &self.desktop {
            if let Some(id) = &chat.id {
                let title = chat
                    .title
                    .clone()
                    .unwrap_or_else(|| format!("Chat {}", &id[..8]));
                if let Some(existing) = sessions
                    .iter()
                    .find(|session| session.provider_sessions.get("codex-desktop") == Some(id))
                {
                    self.warnings.push(format!(
                        "{DESKTOP}: the Codex Desktop chat “{title}” is already linked in “{}”.",
                        existing.title
                    ));
                } else {
                    created.push(store.create_session_configured(
                        format!("Codex Desktop · {title}"),
                        None,
                        |session| {
                            session
                                .provider_sessions
                                .insert("codex-desktop".into(), id.clone());
                        },
                    )?);
                }
                let current = crate::codex_registry::default_profile();
                if let Some(profile) = chat.profile.as_ref().filter(|profile| {
                    current
                        .as_ref()
                        .is_none_or(|current| !same_folder(profile, current))
                }) {
                    self.warnings.push(format!(
                        "{DESKTOP}: Classic read this chat from the Codex profile {}; Trayvora uses {} for Codex Desktop chats. Start Trayvora with CODEX_HOME set to that folder if the chat is not found.",
                        profile.display(),
                        current
                            .as_deref()
                            .map(|path| path.display().to_string())
                            .unwrap_or_else(|| "the default Codex profile".into())
                    ));
                }
            }
        }
        if let Some(chat) = &self.claude_chat {
            if let Some(existing) = sessions
                .iter()
                .find(|session| crate::claude_binding::thread(session) == Some(chat.id.as_str()))
            {
                self.warnings.push(format!(
                    "{CLAUDE}: the Claude chat “{}” is already linked in “{}”.",
                    chat.title, existing.title
                ));
            } else {
                let configured = self.claude_profile.as_deref().filter(|path| path.is_dir());
                match crate::claude_history::profile(configured) {
                    Ok(profile) => {
                        if !profile.join("projects").is_dir() {
                            self.warnings.push(format!(
                                "{CLAUDE}: the Claude profile {} has no chats yet; check “{}” before sending.",
                                profile.display(),
                                chat.title
                            ));
                        }
                        let binding = ClaudeBinding {
                            profile,
                            workspace: chat.workspace.clone(),
                            title: chat.title.clone(),
                            thread_id: chat.id.clone(),
                        };
                        created.push(store.create_session_configured(
                            format!("Claude · {}", chat.title),
                            None,
                            |session| {
                                session
                                    .provider_sessions
                                    .insert("claude".into(), binding.thread_id.clone());
                                session.claude_binding = Some(binding);
                            },
                        )?);
                    }
                    Err(error) => self.warnings.push(format!("{CLAUDE}: {error}")),
                }
            }
        }
        if !self.pending.is_empty() {
            let profile = self
                .desktop
                .as_ref()
                .and_then(|chat| chat.profile.clone())
                .or_else(crate::codex_registry::default_profile)
                .ok_or("Could not locate the Codex profile for the pending chats.")?;
            crate::codex_registry::import(data_root, &profile, &self.pending)?;
            if !crate::codex_registry::apply_pending(
                data_root,
                crate::codex_registry::desktop_running(),
            ) {
                self.warnings.push(format!(
                    "{PENDING}: {} chats appear in Codex Desktop after it is closed.",
                    self.pending.len()
                ));
                crate::codex_registry::watch(data_root.to_owned());
            }
        }
        Ok(created)
    }
}

fn same_folder(left: &Path, right: &Path) -> bool {
    let normalize = |path: &Path| {
        let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
        path.to_string_lossy().to_lowercase()
    };
    normalize(left) == normalize(right)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn links_classic_chats_to_new_discussions_once() {
        let settings = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let claude_profile = tempfile::tempdir().unwrap();
        let workspace = tempfile::tempdir().unwrap();
        let desktop = Uuid::new_v4().to_string();
        let claude = Uuid::new_v4().to_string();
        let executable = settings.path().join("claude.exe");
        fs::write(&executable, b"fixture").unwrap();
        fs::write(
            settings.path().join(DESKTOP),
            json!({"Profile": data.path().join("codex-profile"), "ChatId": desktop,
                   "ReadAloud": true, "ChatTitle": "Release notes", "Workspace": workspace.path()})
            .to_string(),
        )
        .unwrap();
        fs::write(
            settings.path().join(CLAUDE),
            json!({"Executable": executable, "Profile": claude_profile.path(),
                   "Chat": {"Id": claude, "Workspace": workspace.path(), "Title": "Refactor"}})
            .to_string(),
        )
        .unwrap();
        let store = Store::new(data.path().to_owned()).unwrap();

        let mut plan = load(settings.path());
        assert_eq!(
            plan.labels(),
            ["Codex Desktop chat", "Claude chat and profile"]
        );
        let merged = plan.merge_settings(json!({"claudePath": "", "theme": "dark"}));
        assert_eq!(merged["claudePath"], json!(executable));
        assert_eq!(merged["claudeProfile"], json!(claude_profile.path()));
        let kept = plan.merge_settings(json!({"claudeProfile": "C:\\Mine"}));
        assert_eq!(kept["claudeProfile"], "C:\\Mine");

        let created = plan.apply(&store, data.path()).unwrap();
        assert_eq!(created.len(), 2);
        let linked = &created[0];
        assert_eq!(linked.title, "Codex Desktop · Release notes");
        assert_eq!(
            linked.provider_sessions.get("codex-desktop"),
            Some(&desktop)
        );
        assert!(linked.workspace.is_none());
        let bound = &created[1];
        assert_eq!(bound.title, "Claude · Refactor");
        let binding = bound.claude_binding.as_ref().unwrap();
        assert_eq!(binding.thread_id, claude);
        assert_eq!(binding.workspace, workspace.path());
        assert_eq!(binding.profile, claude_profile.path());
        assert_eq!(bound.provider_sessions.get("claude"), Some(&claude));
        // Classic's Codex profile differs from the one used here.
        assert!(plan
            .warnings
            .iter()
            .any(|warning| warning.contains("CODEX_HOME")));

        let mut again = load(settings.path());
        assert!(again.apply(&store, data.path()).unwrap().is_empty());
        assert_eq!(
            again
                .warnings
                .iter()
                .filter(|warning| warning.contains("already linked"))
                .count(),
            2
        );
        assert_eq!(store.list_sessions().unwrap().len(), 2);
    }

    #[test]
    fn hands_pending_codex_chats_to_the_registry() {
        let settings = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let profile = tempfile::tempdir().unwrap();
        let waiting = Uuid::new_v4().to_string();
        fs::write(
            settings.path().join(DESKTOP),
            json!({"Profile": profile.path(), "ChatId": null, "ReadAloud": false}).to_string(),
        )
        .unwrap();
        fs::write(
            settings.path().join(PENDING),
            json!([waiting, "not-an-id"]).to_string(),
        )
        .unwrap();
        let store = Store::new(data.path().to_owned()).unwrap();
        let mut plan = load(settings.path());
        assert_eq!(plan.labels(), ["pending Codex Desktop chats"]);
        assert!(plan.apply(&store, data.path()).unwrap().is_empty());
        // No state file yet: the chat keeps waiting for this profile.
        assert!(data.path().join(PENDING).exists());
        fs::write(profile.path().join(".codex-global-state.json"), "{}").unwrap();
        assert!(crate::codex_registry::apply_pending(data.path(), false));
        let state: Value = serde_json::from_slice(
            &fs::read(profile.path().join(".codex-global-state.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(state["projectless-thread-ids"], json!([waiting]));
    }

    #[test]
    fn invalid_files_are_reported_without_their_content() {
        let settings = tempfile::tempdir().unwrap();
        fs::write(settings.path().join(CLAUDE), "{ secret-fixture").unwrap();
        fs::write(
            settings.path().join(DESKTOP),
            json!({"Profile": "relative", "ChatId": "secret-fixture"}).to_string(),
        )
        .unwrap();
        let plan = load(settings.path());
        assert!(plan.labels().is_empty());
        assert_eq!(plan.warnings.len(), 2);
        assert!(plan
            .warnings
            .iter()
            .all(|warning| !warning.contains("secret-fixture")));
    }
}

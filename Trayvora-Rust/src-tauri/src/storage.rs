use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

#[path = "history_search.rs"]
mod history_search;
#[path = "history_stream.rs"]
mod history_stream;
/// Attempts for a read, rename or delete while another program briefly holds the file.
pub(crate) const ATTEMPTS: u32 = 8;

/// Sharing violation, lock violation or access denied while a file is replaced.
#[cfg(windows)]
pub(crate) fn transient(error: &std::io::Error) -> bool {
    matches!(error.raw_os_error(), Some(5 | 32 | 33))
}
#[cfg(not(windows))]
pub(crate) fn transient(_error: &std::io::Error) -> bool {
    false
}

/// Runs `action` again with a growing pause while the file is briefly locked by someone else.
pub(crate) fn retry<T>(mut action: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
    let mut attempt = 1;
    loop {
        match action() {
            Err(error) if attempt < ATTEMPTS && transient(&error) => {
                std::thread::sleep(std::time::Duration::from_millis(15 * u64::from(attempt)));
                attempt += 1;
            }
            result => return result,
        }
    }
}

fn remove_quietly(path: &Path) {
    let _ = retry(|| match fs::remove_file(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        result => result,
    });
}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Message {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<crate::usage::Usage>,
    pub id: String,
    pub role: String,
    pub agent: String,
    pub content: String,
    pub status: String,
    pub created_at: u64,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub activity: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub activity_details: Vec<crate::agent_activity::Activity>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachment_ids: Vec<String>,
    #[serde(default)]
    pub delivery_id: Option<String>,
    /// The workspace used for this reply, independent of later discussion or agent changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_workspace: Option<String>,
    #[serde(default)]
    pub remote_thread_id: Option<String>,
    #[serde(default)]
    pub remote_turn_id: Option<String>,
    #[serde(default)]
    pub desktop_delivery_marker: Option<String>,
    #[serde(default)]
    pub decision: Option<crate::decisions::Decision>,
    #[serde(default)]
    pub decision_audience: Option<crate::decisions::Audience>,
    #[serde(default)]
    pub resolves_decision: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    pub id: String,
    pub title: String,
    pub workspace: Option<String>,
    // Last resolved folder default is only a binding stamp. Always recompute it
    // on read so moves and inherited changes never become explicit overrides.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    inherited_workspace: Option<String>,
    // Read profiles from the previous version without pinning an inherited folder as an override.
    #[serde(default, rename = "workspaceFromFolder", skip_serializing)]
    workspace_from_folder: bool,
    #[serde(default)]
    pub explorer_folders: Vec<String>,
    #[serde(default)]
    pub messages: Vec<Message>,
    pub updated_at: u64,
    #[serde(default)]
    pub provider_sessions: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub route_bindings: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub desktop_draft: bool,
    #[serde(default)]
    pub claude_binding: Option<crate::claude_binding::ClaudeBinding>,
    #[serde(default)]
    pub claude_run_profile: Option<PathBuf>,
    #[serde(default)]
    pub codex_model: Option<String>,
    #[serde(default)]
    pub codex_effort: Option<String>,
    #[serde(default)]
    pub claude_model: Option<String>,
    #[serde(default)]
    pub claude_effort: Option<String>,
    /// Claude Code permission mode for this discussion; missing means ask ("default").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claude_permission_mode: Option<String>,
    #[serde(default)]
    pub shared_brief: Option<String>,
    #[serde(default)]
    pub queue: Vec<crate::queue::Entry>,
    #[serde(default)]
    pub queue_paused: bool,
    #[serde(default)]
    pub draft: Option<crate::queue::Draft>,
    #[serde(default)]
    pub revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_room: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aside_agent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_visit: Option<Vec<(String, String)>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    legacy_import_token: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing_legacy_attachments: Vec<String>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub(crate) review_marks: std::collections::BTreeMap<String, crate::session_changes::ReviewMark>,
}

fn legacy_delivery_warning(row: &Value) -> Option<&'static str> {
    let recipients = |key| match &row[key] {
        Value::Number(value) => value.as_u64().is_some_and(|mask| mask != 0),
        Value::String(value) => !value.is_empty() && value != "None",
        _ => false,
    };
    if recipients("UnconfirmedFor") {
        Some("Delivery was unconfirmed when imported. Check the original agent chat before retrying.")
    } else if recipients("NotSentTo") || recipients("PendingFor") {
        Some("Not delivered in the old application. Send manually if still needed.")
    } else {
        None
    }
}

fn legacy_draft(value: &Value) -> Option<crate::queue::Draft> {
    let draft = value.get("Draft")?.as_object()?;
    let recipient = match draft.get("To") {
        Some(Value::Number(value)) if value.as_u64() == Some(1) => "claude",
        Some(Value::Number(value)) if value.as_u64() == Some(2) => "both",
        Some(Value::String(value)) if value == "Claude" => "claude",
        Some(Value::String(value)) if value == "Both" => "both",
        _ => "codex",
    };
    let set = |name| draft.get(name).and_then(Value::as_bool) == Some(true);
    let next = if recipient != "both" && set("Discuss") {
        "discuss"
    } else if (recipient == "codex" && set("RelayCodex"))
        || (recipient == "claude" && set("RelayClaude"))
    {
        "relay"
    } else {
        "reply"
    };
    Some(crate::queue::Draft {
        text: draft
            .get("Text")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        recipient: recipient.into(),
        delivery: serde_json::from_value(serde_json::json!({"next":next})).unwrap_or_default(),
        attachment_ids: vec![],
    })
}

fn legacy_claude_option(value: &Value, field: &str, command: &str) -> Option<String> {
    let value = value.get(field)?.as_str()?.trim();
    match crate::provider_commands::parse("claude", &format!("/{command} {value}")).ok()? {
        crate::provider_commands::Command::SetModel(value)
        | crate::provider_commands::Command::SetEffort(value) => value,
        _ => None,
    }
}

impl Session {
    pub fn effective_workspace(&self) -> Option<&str> {
        self.workspace
            .as_deref()
            .or(self.inherited_workspace.as_deref())
    }

    fn hydrate(&mut self, layout: &crate::discussion_folders::FolderTree) -> Result<(), String> {
        let inherited =
            crate::discussion_folders::effective_workspace(layout, &self.id, None)?.path;
        if self.workspace.is_none() && self.inherited_workspace != inherited {
            // Local runs may only be resumed where they started. Explicitly
            // linked external threads keep their own working directories.
            self.provider_sessions.remove("codex");
            self.provider_sessions.remove("codex-app");
            if !self.provider_sessions.contains_key("codex-desktop") {
                self.route_bindings.remove("codex");
            }
            if self.claude_binding.is_none() {
                self.provider_sessions.remove("claude");
                self.claude_run_profile = None;
                self.route_bindings.remove("claude");
            }
        }
        self.inherited_workspace = inherited;
        Ok(())
    }
}

#[derive(Default)]
struct Observed {
    sidebar: std::collections::HashMap<String, history_search::Sidebar>,
    #[cfg(test)]
    history_reads: usize,
    snapshots: std::collections::BTreeMap<String, Arc<Session>>,
    warnings: std::collections::BTreeMap<String, String>,
}

pub struct Store {
    // Access under gate only. Readers never need to acquire the organizer
    // lock while holding a job, queue or attachment lock.
    layout: Mutex<crate::discussion_folders::FolderTree>,
    root: PathBuf,
    gate: Mutex<Observed>,
    search: Mutex<Option<history_search::Index>>,
}

impl Store {
    pub fn new(root: PathBuf) -> Result<Self, String> {
        fs::create_dir_all(root.join("sessions")).map_err(|e| e.to_string())?;
        Ok(Self {
            layout: Mutex::new(crate::discussion_folders::load(&root.join("folders.json"))?),
            root,
            gate: Mutex::new(Default::default()),
            search: Mutex::new(None),
        })
    }
    pub(crate) fn history_warnings(&self) -> Result<Vec<String>, String> {
        let observed = self.gate.lock().map_err(|e| e.to_string())?;
        Ok(observed.warnings.values().cloned().collect())
    }

    pub fn initial_layout(&self) -> Result<crate::discussion_folders::FolderTree, String> {
        Ok(self.layout.lock().map_err(|e| e.to_string())?.clone())
    }

    pub fn install_normalized_layout(
        &self,
        next: &crate::discussion_folders::FolderTree,
    ) -> Result<(), String> {
        let mut layout = self.layout.lock().map_err(|e| e.to_string())?;
        crate::discussion_folders::save(&self.root.join("folders.json"), next)?;
        *layout = next.clone();
        Ok(())
    }

    pub fn commit_layout(
        &self,
        current: &crate::discussion_folders::FolderTree,
        next: &crate::discussion_folders::FolderTree,
    ) -> Result<(), String> {
        use crate::discussion_folders::{effective_workspace, save};
        let mut observed = self.gate.lock().map_err(|e| e.to_string())?;
        let mut layout = self.layout.lock().map_err(|e| e.to_string())?;
        if *layout != *current {
            return Err("The workspace layout changed. Refresh and try again.".into());
        }
        for id in current
            .rooms
            .keys()
            .chain(next.rooms.keys())
            .collect::<std::collections::BTreeSet<_>>()
        {
            if effective_workspace(current, id, None)?.path
                == effective_workspace(next, id, None)?.path
            {
                continue;
            }
            let path = self.session_path(id)?;
            if path.with_extension("deleted").exists() {
                continue;
            }
            let session = read_observed(&path, &mut observed, false)?;
            if session.workspace.is_none() {
                crate::require_empty_queue(&session)?;
            }
        }
        save(&self.root.join("folders.json"), next)?;
        *layout = next.clone();
        Ok(())
    }

    fn session_path(&self, id: &str) -> Result<PathBuf, String> {
        Uuid::parse_str(id).map_err(|_| "Invalid session ID".to_string())?;
        Ok(self.root.join("sessions").join(format!("{id}.json")))
    }
    pub fn list_sessions(&self) -> Result<Vec<Session>, String> {
        let mut observed = self.gate.lock().map_err(|e| e.to_string())?;
        let mut ids = std::collections::BTreeSet::new();
        for entry in fs::read_dir(self.root.join("sessions")).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            let path = entry.path();
            if matches!(
                path.extension().and_then(|v| v.to_str()),
                Some("json" | "recovery" | "backup")
            ) {
                if let Some(id) = path.file_stem().and_then(|v| v.to_str()) {
                    if Uuid::parse_str(id).is_ok() {
                        ids.insert(id.to_owned());
                    }
                }
            }
        }
        let mut sessions = Vec::new();
        let layout = self.layout.lock().map_err(|e| e.to_string())?;
        for id in ids {
            let path = self.session_path(&id)?;
            if path.with_extension("deleted").exists() {
                let _ = remove_session_files(&path);
            } else {
                match read_observed(&path, &mut observed, false) {
                    Ok(mut session) => {
                        session.hydrate(&layout)?;
                        sessions.push(session);
                    }
                    Err(error) => {
                        observed.warnings.insert(
                            id.clone(),
                            format!("Discussion {id} could not be opened. {error}"),
                        );
                    }
                }
            }
        }
        sessions.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        Ok(sessions)
    }
    pub fn create_session(
        &self,
        title: String,
        workspace: Option<String>,
    ) -> Result<Session, String> {
        self.create_session_configured(title, workspace, |_| {})
    }
    pub(crate) fn create_session_configured(
        &self,
        title: String,
        workspace: Option<String>,
        configure: impl FnOnce(&mut Session),
    ) -> Result<Session, String> {
        let mut session = Session {
            id: Uuid::new_v4().to_string(),
            title,
            workspace,
            inherited_workspace: None,
            workspace_from_folder: false,
            explorer_folders: vec![],
            messages: vec![],
            updated_at: now(),
            provider_sessions: Default::default(),
            route_bindings: Default::default(),
            desktop_draft: false,
            claude_binding: None,
            claude_run_profile: None,
            codex_model: None,
            codex_effort: None,
            claude_model: None,
            claude_effort: None,
            claude_permission_mode: None,
            shared_brief: None,
            queue: vec![],
            queue_paused: false,
            draft: None,
            revision: 0,
            parent_room: None,
            aside_agent: None,
            last_visit: None,
            legacy_import_token: None,
            missing_legacy_attachments: vec![],
            review_marks: Default::default(),
        };
        configure(&mut session);
        self.save_session(&session)?;
        Ok(session)
    }
    pub fn get_session(&self, id: &str) -> Result<Session, String> {
        let mut observed = self.gate.lock().map_err(|e| e.to_string())?;
        let mut session = read_observed(&self.session_path(id)?, &mut observed, false)?;
        session.hydrate(&*self.layout.lock().map_err(|e| e.to_string())?)?;
        Ok(session)
    }

    /// Attachment copy already holds the attachment lock, as does discussion deletion.
    /// Inspect its durable record without reversing the queue's store-to-attachment lock order.
    pub(crate) fn require_attachment_session(&self, id: &str) -> Result<(), String> {
        let path = self.session_path(id)?;
        let exists = |path: &Path| path.try_exists().map_err(|error| error.to_string());
        if exists(&path.with_extension("deleted"))?
            || (!exists(&path)? && !exists(&path.with_extension("recovery"))?)
        {
            return Err("This discussion is no longer available.".into());
        }
        Ok(())
    }

    pub fn save_session(&self, session: &Session) -> Result<(), String> {
        let mut observed = self.gate.lock().map_err(|e| e.to_string())?;
        let path = self.session_path(&session.id)?;
        if path
            .with_extension("deleted")
            .try_exists()
            .map_err(|e| e.to_string())?
        {
            return Err("This session was deleted.".into());
        }
        if path.try_exists().map_err(|e| e.to_string())?
            || path
                .with_extension("recovery")
                .try_exists()
                .map_err(|e| e.to_string())?
        {
            let current = read_observed(&path, &mut observed, false)?;
            if current.revision > session.revision {
                return Err("A newer session snapshot is already saved.".into());
            }
        }
        store_session(&path, session, false)?;
        history_search::saved(&path, session, &mut observed, false);
        observe(&mut observed, session);
        Ok(())
    }
    pub fn update_session<R>(
        &self,
        id: &str,
        edit: impl FnOnce(&mut Session) -> Result<R, String>,
    ) -> Result<(Session, R), String> {
        self.edit_session(id, edit, false, None)
            .map(|(s, value)| (Arc::unwrap_or_clone(s), value))
    }

    pub fn update_session_preserving_reply<R>(
        &self,
        id: &str,
        edit: impl FnOnce(&mut Session) -> Result<R, String>,
    ) -> Result<(Session, R), String> {
        self.edit_session(id, edit, true, None)
            .map(|(s, value)| (Arc::unwrap_or_clone(s), value))
    }

    /// Periodic stream checkpoint. Keep the pre-stream backup intact until
    /// a durable transition (delivery, approval, completion or stop).
    /// The edit may update only the named reply, provider and route bindings,
    /// Claude run profile and timestamp. Other edits need a full snapshot.
    pub(crate) fn checkpoint_session<R>(
        &self,
        id: &str,
        message_id: &str,
        edit: impl FnOnce(&mut Session) -> Result<R, String>,
    ) -> Result<(Arc<Session>, R), String> {
        self.edit_session(id, edit, true, Some(message_id))
    }

    fn edit_session<R>(
        &self,
        id: &str,
        edit: impl FnOnce(&mut Session) -> Result<R, String>,
        preserve: bool,
        checkpoint: Option<&str>,
    ) -> Result<(Arc<Session>, R), String> {
        let mut observed = self.gate.lock().map_err(|error| error.to_string())?;
        let path = self.session_path(id)?;
        // Reuse the last checkpoint while its file stamps match. Removing
        // the cache entry before editing leaves no uncommitted snapshot on
        // error. Copy-on-write only clones if a reader still holds the Arc.
        let cached =
            checkpoint.and_then(|_| history_search::checkpoint_snapshot(&path, id, &mut observed));
        let mut snapshot = match cached {
            Some(cached) => cached,
            None => Arc::new(read_observed(&path, &mut observed, preserve)?),
        };
        let session = Arc::make_mut(&mut snapshot);
        let previous = checkpoint.and_then(|message_id| {
            session
                .messages
                .iter()
                .find(|m| m.id == message_id)
                .map(|m| m.content.clone())
        });
        session.hydrate(&*self.layout.lock().map_err(|e| e.to_string())?)?;
        let result = edit(session)?;
        if session.id != id {
            return Err("An edit cannot change the session ID.".into());
        }
        session.revision = session
            .revision
            .checked_add(1)
            .ok_or("Session revision overflow")?;
        if let Some(message_id) = checkpoint {
            history_stream::append(
                &path,
                session,
                message_id,
                previous.as_deref().ok_or("Reply no longer exists.")?,
            )?;
        } else {
            store_session(&path, session, preserve)?;
        }
        history_search::saved(&path, session, &mut observed, checkpoint.is_some());
        cache_snapshot(&mut observed, Arc::clone(&snapshot));
        Ok((snapshot, result))
    }

    pub fn was_deleted(&self, id: &str) -> Result<bool, String> {
        self.session_path(id)?
            .with_extension("deleted")
            .try_exists()
            .map_err(|error| error.to_string())
    }

    pub fn folder_session_ids(
        &self,
    ) -> Result<
        (
            std::collections::BTreeSet<String>,
            std::collections::BTreeSet<String>,
        ),
        String,
    > {
        let mut sessions = std::collections::BTreeSet::new();
        let mut deleted = std::collections::BTreeSet::new();
        for entry in fs::read_dir(self.root.join("sessions")).map_err(|error| error.to_string())? {
            let path = entry.map_err(|error| error.to_string())?.path();
            let Some(id) = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .filter(|id| Uuid::parse_str(id).is_ok())
            else {
                continue;
            };
            match path.extension().and_then(|extension| extension.to_str()) {
                Some("json" | "recovery" | "backup") => {
                    sessions.insert(id.to_owned());
                }
                Some("deleted") => {
                    deleted.insert(id.to_owned());
                }
                _ => {}
            }
        }
        sessions.retain(|id| !deleted.contains(id));
        Ok((sessions, deleted))
    }

    pub(crate) fn cleanup_deleted_history(&self, id: &str) -> Result<(), String> {
        if !self.was_deleted(id)? {
            return Err("Cannot clean up a live discussion.".into());
        }
        remove_session_files(&self.session_path(id)?).map_err(|e| e.to_string())
    }

    pub fn delete_session(&self, id: &str) -> Result<(), String> {
        let mut observed = self.gate.lock().map_err(|e| e.to_string())?;
        let path = self.session_path(id)?;
        // A durable deletion intent prevents late replies and failed cleanup from recreating a chat.
        write_json(&path.with_extension("deleted"), &true)?;
        observed.snapshots.remove(id);
        observed.sidebar.remove(id);
        observed.warnings.remove(id);
        let _ = remove_session_files(&path);
        // Keep the tiny marker so save_session cannot resurrect an old snapshot after deletion.
        Ok(())
    }
    pub fn import_legacy(&self, path: &Path) -> Result<Session, String> {
        self.import_legacy_with_id(path, Uuid::new_v4().to_string(), None)
    }

    pub(crate) fn legacy_target_state(
        &self,
        id: &str,
        token: &str,
    ) -> Result<crate::legacy_import::TargetState, String> {
        use crate::legacy_import::TargetState;
        let mut observed = self.gate.lock().map_err(|error| error.to_string())?;
        let path = self.session_path(id)?;
        let present = |path: &Path| path.try_exists().map_err(|error| error.to_string());
        if present(&path.with_extension("deleted"))? {
            return Ok(TargetState::Deleted);
        }
        if !present(&path)? && !present(&path.with_extension("recovery"))? {
            return Ok(TargetState::Absent);
        }
        Ok(match read_observed(&path, &mut observed, false) {
            Ok(session) if session.legacy_import_token.as_deref() == Some(token) => {
                TargetState::Owned
            }
            _ => TargetState::Conflict,
        })
    }

    pub(crate) fn import_legacy_at(
        &self,
        path: &Path,
        target: &str,
        token: &str,
    ) -> Result<Session, String> {
        use crate::legacy_import::TargetState;
        Uuid::parse_str(token).map_err(|_| "Invalid import receipt.")?;
        if self.legacy_target_state(target, token)? != TargetState::Absent {
            return Err("The reserved discussion already exists or was deleted.".into());
        }
        self.import_legacy_with_id(path, target.to_owned(), Some(token))
    }

    fn import_legacy_with_id(
        &self,
        path: &Path,
        id: String,
        receipt: Option<&str>,
    ) -> Result<Session, String> {
        let source_root = crate::legacy_catalog::safe_root(
            path.parent()
                .ok_or("Choose a legacy discussion file with an absolute path.")?,
        )?;
        let source = source_root.join(
            path.file_name()
                .ok_or("Invalid legacy discussion filename.")?,
        );
        let path = source.as_path();
        let value = crate::legacy_catalog::bounded_json(path, 32 * 1024 * 1024)?;
        if receipt.is_some() {
            let id = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .and_then(|stem| Uuid::parse_str(stem).ok());
            let recorded = value["Id"].as_str().and_then(|id| Uuid::parse_str(id).ok());
            if id.is_none() || id != recorded {
                return Err(
                    "The legacy discussion file does not match its reserved identity.".into(),
                );
            }
        }
        let object = value
            .as_object()
            .ok_or("Expected a discussion JSON object")?;
        let rows = object
            .get("Messages")
            .and_then(Value::as_array)
            .ok_or("This is not a legacy Trayvora discussion")?;
        let mut messages = Vec::new();
        for row in rows {
            let sender = match row.get("Sender") {
                Some(Value::Number(n)) => match n.as_u64() {
                    Some(0) => "user",
                    Some(1) => "codex",
                    Some(2) => "claude",
                    _ => return Err("Unknown legacy sender".into()),
                },
                Some(Value::String(s)) => match s.as_str() {
                    "Boss" => "user",
                    "Codex" => "codex",
                    "Claude" => "claude",
                    _ => return Err("Unknown legacy sender".into()),
                },
                _ => return Err("Missing legacy sender".into()),
            };
            let content = row
                .get("Text")
                .and_then(Value::as_str)
                .ok_or("Missing legacy message text")?
                .to_string();
            let failed = row.get("Failed").and_then(Value::as_bool).unwrap_or(false);
            let imported_warning = legacy_delivery_warning(row);
            let interrupted = row
                .get("Interrupted")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            messages.push(Message {
                usage: None,
                id: Uuid::new_v4().to_string(),
                role: if row["Command"].as_str().is_some_and(|text| !text.is_empty()) {
                    "command"
                } else if sender == "user" {
                    "user"
                } else {
                    "assistant"
                }
                .into(),
                agent: if sender == "user" {
                    match row.get("To") {
                        Some(Value::Number(value)) if value.as_u64() == Some(2) => "claude",
                        Some(Value::String(value)) if value == "Claude" => "claude",
                        _ => "codex",
                    }
                } else {
                    sender
                }
                .into(),
                content,
                status: if imported_warning.is_some() {
                    "unconfirmed"
                } else if failed {
                    "failed"
                } else if interrupted {
                    "interrupted"
                } else {
                    "complete"
                }
                .into(),
                created_at: row
                    .get("Time")
                    .and_then(Value::as_str)
                    .and_then(legacy_time)
                    .unwrap_or_else(now),
                error: match (row["Note"].as_str(), imported_warning) {
                    (Some(note), Some(warning)) => Some(format!("{note}\n{warning}")),
                    (note, warning) => note.or(warning).map(str::to_owned),
                },
                activity: row["WorkLog"]
                    .as_str()
                    .unwrap_or_default()
                    .lines()
                    .filter(|line| !line.trim().is_empty())
                    .take(80)
                    .map(|line| line.chars().take(2000).collect())
                    .collect(),
                activity_details: vec![],
                attachment_ids: vec![],
                delivery_id: None,
                source_workspace: row["Workspace"]
                    .as_str()
                    .filter(|path| sender != "user" && Path::new(path).is_absolute())
                    .map(str::to_owned),
                remote_thread_id: None,
                remote_turn_id: None,
                desktop_delivery_marker: None,
                decision: None,
                decision_audience: None,
                resolves_decision: None,
            });
        }
        let mut session = Session {
            id,
            title: object
                .get("Title")
                .and_then(Value::as_str)
                .unwrap_or("Imported discussion")
                .into(),
            workspace: object
                .get("WorkspaceFolder")
                .and_then(Value::as_str)
                .or_else(|| object.get("CodexWorkspace").and_then(Value::as_str))
                .map(str::to_owned),
            inherited_workspace: None,
            workspace_from_folder: false,
            explorer_folders: vec![],
            messages,
            updated_at: object
                .get("Updated")
                .and_then(Value::as_str)
                .and_then(legacy_time)
                .unwrap_or_else(now),
            provider_sessions: Default::default(),
            route_bindings: Default::default(),
            desktop_draft: false,
            claude_binding: None,
            claude_run_profile: None,
            codex_model: None,
            codex_effort: None,
            claude_model: legacy_claude_option(&value, "ClaudeModel", "model"),
            claude_effort: legacy_claude_option(&value, "ClaudeEffort", "effort"),
            // Imported discussions start by asking; broader Claude permissions are chosen again here.
            claude_permission_mode: None,
            shared_brief: object
                .get("Brief")
                .and_then(Value::as_str)
                .map(str::to_owned),
            queue: vec![],
            queue_paused: false,
            draft: legacy_draft(&value),
            revision: 0,
            parent_room: object
                .get("ParentRoom")
                .and_then(Value::as_str)
                .and_then(|id| Uuid::parse_str(id).ok())
                .map(|id| id.to_string()),
            aside_agent: object
                .get("AsideAgent")
                .and_then(|value| match value.as_str() {
                    Some("Claude") => Some("claude".into()),
                    Some("Codex") => Some("codex".into()),
                    _ => None,
                }),
            last_visit: None,
            legacy_import_token: receipt.map(str::to_owned),
            missing_legacy_attachments: vec![],
            review_marks: Default::default(),
        };
        if let Some(id) = object
            .get("CodexChatId")
            .and_then(Value::as_str)
            .filter(|id| {
                Uuid::parse_str(id).is_ok() && *id != "00000000-0000-0000-0000-000000000000"
            })
        {
            let provider = if object.get("CodexDesktop").and_then(Value::as_bool) == Some(true) {
                "codex-desktop"
            } else {
                "codex"
            };
            if provider != "codex" || !is_retired_route_id(id) {
                session.provider_sessions.insert(provider.into(), id.into());
            }
        }
        if let Some(id) = object
            .get("Claude")
            .and_then(|v| v.get("Id"))
            .and_then(Value::as_str)
            .and_then(|id| Uuid::parse_str(id).ok())
            .filter(|id| !id.is_nil())
        {
            if receipt.is_none() {
                session
                    .provider_sessions
                    .insert("claude".into(), id.to_string());
            } else if let Some(message) = session.messages.last_mut() {
                let notice = format!("Reconnect the original Claude chat ({id}) in the chat picker to confirm its profile.");
                message.error = Some(match message.error.take() {
                    Some(note) => format!("{note}\n{notice}"),
                    None => notice,
                });
            }
        }
        let attachments = crate::attachments::AttachmentStore::new(self.root.join("attachments"))?;
        if receipt.is_some() {
            // A crash can leave only attachment copies behind. An absent journal-owned
            // target starts with an empty attachment store on the next attempt.
            attachments.delete_session(&session.id)?;
        }
        if let Err(error) = import_legacy_attachments(path, &value, &mut session, &attachments)
            .and_then(|_| self.create_imported_session(&session))
        {
            let _ = attachments.delete_session(&session.id);
            return Err(error);
        }
        Ok(session)
    }

    fn create_imported_session(&self, session: &Session) -> Result<(), String> {
        use std::io::Write;
        let mut observed = self.gate.lock().map_err(|error| error.to_string())?;
        let path = self.session_path(&session.id)?;
        for extension in ["json", "recovery", "backup", "deleted"] {
            if path
                .with_extension(extension)
                .try_exists()
                .map_err(|error| error.to_string())?
            {
                return Err("A discussion already occupies the reserved import ID.".into());
            }
        }
        let mut file =
            tempfile::NamedTempFile::new_in(path.parent().ok_or("Missing sessions directory.")?)
                .map_err(|error| error.to_string())?;
        serde_json::to_writer_pretty(&mut file, session).map_err(|error| error.to_string())?;
        file.flush().map_err(|error| error.to_string())?;
        file.as_file()
            .sync_all()
            .map_err(|error| error.to_string())?;
        file.persist_noclobber(&path)
            .map_err(|error| error.error.to_string())?;
        history_search::saved(&path, session, &mut observed, false);
        observe(&mut observed, session);
        Ok(())
    }
    pub fn load_settings(&self) -> Result<Value, String> {
        let _guard = self.gate.lock().map_err(|e| e.to_string())?;
        let path = self.root.join("settings.json");
        if !path.exists() {
            return Ok(serde_json::json!({"theme":"dark"}));
        }
        serde_json::from_slice(&retry(|| fs::read(&path)).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())
    }
    pub fn save_settings(&self, settings: &Value) -> Result<(), String> {
        let _guard = self.gate.lock().map_err(|e| e.to_string())?;
        write_json(&self.root.join("settings.json"), settings)
    }
}

pub(crate) fn write_json(path: &Path, value: &impl Serialize) -> Result<(), String> {
    let temp = path.with_extension(format!("{}.tmp", Uuid::new_v4()));
    let result = (|| {
        let bytes = serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?;
        use std::io::Write;
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)
            .map_err(|e| e.to_string())?;
        file.write_all(&bytes).map_err(|e| e.to_string())?;
        file.sync_all().map_err(|e| e.to_string())?;
        drop(file);
        retry(|| fs::rename(&temp, path)).map_err(|e| e.to_string())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

fn legacy_time(value: &str) -> Option<u64> {
    let (date, clock) = value.split_once('T')?;
    let fields: Vec<i64> = date
        .split('-')
        .map(str::parse)
        .collect::<Result<_, _>>()
        .ok()?;
    if fields.len() != 3 {
        return None;
    }
    let (mut year, month, day) = (fields[0], fields[1], fields[2]);
    if !(1..=9999).contains(&year) || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let zone = clock.find(['Z', '+', '-'])?;
    let time: Vec<i64> = clock[..zone]
        .split(':')
        .map(|v| v.split('.').next()?.parse().ok())
        .collect::<Option<_>>()?;
    if time.len() != 3 || time[0] > 23 || time[1] > 59 || time[2] > 59 {
        return None;
    }
    let offset = if &clock[zone..] == "Z" {
        0
    } else {
        let offset: Vec<i64> = clock[zone + 1..]
            .split(':')
            .map(str::parse)
            .collect::<Result<_, _>>()
            .ok()?;
        if offset.len() != 2 || offset[0] > 23 || offset[1] > 59 {
            return None;
        }
        (offset[0] * 3600 + offset[1] * 60)
            * if clock.as_bytes()[zone] == b'-' {
                -1
            } else {
                1
            }
    };
    year -= if month <= 2 { 1 } else { 0 };
    let era = year.div_euclid(400);
    let y = year - era * 400;
    let m = month + if month > 2 { -3 } else { 9 };
    let days = era * 146097 + y * 365 + y / 4 - y / 100 + (153 * m + 2) / 5 + day - 1 - 719468;
    u64::try_from(days * 86400 + time[0] * 3600 + time[1] * 60 + time[2] - offset).ok()
}

fn import_legacy_attachments(
    source: &Path,
    value: &Value,
    session: &mut Session,
    store: &crate::attachments::AttachmentStore,
) -> Result<(), String> {
    const MARKER: &str = "[Attached files — open them before answering:]";
    let Some(id) = value["Id"].as_str().and_then(|id| Uuid::parse_str(id).ok()) else {
        return Ok(());
    };
    let parent = source.parent().ok_or("Legacy source has no parent")?;
    let folder = parent.join("attachments").join(id.simple().to_string());
    let legacy_root = fs::canonicalize(parent).map_err(|error| error.to_string())?;
    let base = match fs::symlink_metadata(&folder) {
        Ok(_) => crate::legacy_catalog::safe_root(&folder).and_then(|path| {
            if !path.starts_with(&legacy_root) {
                return Err("Legacy attachment folder is outside its source.".into());
            }
            Ok(Some(path))
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.to_string()),
    };
    let mut copied = std::collections::BTreeMap::<PathBuf, (String, String)>::new();
    let mut missing = std::collections::BTreeSet::new();
    let mut copied_bytes = 0u64;
    let mut copy = |source: &str| -> Result<Option<(String, String)>, String> {
        let declared = Path::new(source);
        let legacy_parent = declared.parent().ok_or("Invalid legacy attachment path.")?;
        if legacy_parent
            .file_name()
            .and_then(|id| id.to_str())
            .and_then(|id| Uuid::parse_str(id).ok())
            != Some(id)
            || !legacy_parent
                .parent()
                .and_then(Path::file_name)
                .is_some_and(|name| name.eq_ignore_ascii_case("attachments"))
        {
            return Err("Legacy attachment is outside its session folder.".into());
        }
        let name = declared
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| !name.contains([':', '\\', '/']))
            .ok_or("Invalid legacy attachment filename.")?;
        let Some(base) = base.as_ref().map_err(Clone::clone)? else {
            missing.insert(name.to_owned());
            return Ok(None);
        };
        let local = base.join(name);
        let metadata = match fs::symlink_metadata(&local) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                missing.insert(name.to_owned());
                return Ok(None);
            }
            Err(error) => return Err(error.to_string()),
        };
        if crate::legacy_catalog::reparse(&metadata) || !metadata.is_file() {
            return Err("Legacy attachment must be a plain file.".into());
        }
        if let Some(saved) = copied.get(&local) {
            return Ok(Some(saved.clone()));
        }
        copied_bytes = copied_bytes.saturating_add(metadata.len());
        if copied_bytes > 128 * 1024 * 1024 || copied.len() >= 256 {
            return Err("This discussion exceeds the supported attachment import size.".into());
        }
        let records = store.add(&session.id, &[local.clone()])?;
        let record = records
            .first()
            .ok_or("Could not copy a legacy attachment.")?;
        let target = store
            .path(&session.id, &record.id)?
            .to_string_lossy()
            .to_string();
        let pair = (record.id.clone(), target);
        copied.insert(local, pair.clone());
        Ok(Some(pair))
    };
    for message in &mut session.messages {
        let Some((body, list)) = message.content.rsplit_once(&format!("\n\n{MARKER}")) else {
            continue;
        };
        let mut paths = Vec::new();
        for line in list.lines().filter_map(|line| line.strip_prefix("- ")) {
            let Some((attachment_id, target)) = copy(line.trim())? else {
                continue;
            };
            if !message.attachment_ids.contains(&attachment_id) {
                message.attachment_ids.push(attachment_id);
            }
            paths.push(target);
        }
        message.content = if paths.is_empty() {
            body.to_string()
        } else {
            format!(
                "{body}\n\n{MARKER}\n{}",
                paths
                    .iter()
                    .map(|p| format!("- {p}"))
                    .collect::<Vec<_>>()
                    .join("\n")
            )
        };
    }
    if let (Some(draft), Some(files)) = (&mut session.draft, value["Draft"]["Files"].as_array()) {
        for path in files.iter().filter_map(Value::as_str) {
            let Some((attachment_id, _)) = copy(path)? else {
                continue;
            };
            if !draft.attachment_ids.contains(&attachment_id) {
                draft.attachment_ids.push(attachment_id);
            }
        }
    }
    session.missing_legacy_attachments = missing.into_iter().collect();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn new_discussions_ask_before_running_claude_tools() {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::new(folder.path().join("new")).unwrap();
        let created = store.create_session("New".into(), None).unwrap();
        assert_eq!(created.claude_permission_mode, None);
        let configured = store
            .create_session_configured("Linked".into(), None, |_| {})
            .unwrap();
        assert_eq!(configured.claude_permission_mode, None);
    }
    #[test]
    fn import_discards_retired_local_route_but_keeps_desktop_threads() {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::new(folder.path().join("new")).unwrap();
        for desktop in [false, true] {
            let source = folder.path().join(format!("legacy-{desktop}.json"));
            let value = serde_json::json!({"Title":"Imported session","CodexChatId":RETIRED_LOCAL_ROUTE_ID,"CodexDesktop":desktop,"Messages":[]});
            fs::write(&source, serde_json::to_vec(&value).unwrap()).unwrap();
            let imported = store.import_legacy(&source).unwrap();
            assert!(!imported.provider_sessions.contains_key("codex"));
            assert_eq!(
                imported
                    .provider_sessions
                    .get("codex-desktop")
                    .map(String::as_str),
                desktop.then_some(RETIRED_LOCAL_ROUTE_ID)
            );
        }
        let real = Uuid::new_v4().to_string();
        let source = folder.path().join("desktop.json");
        fs::write(
            &source,
            serde_json::to_vec(
                &serde_json::json!({"CodexChatId":real,"CodexDesktop":true,"Messages":[]}),
            )
            .unwrap(),
        )
        .unwrap();
        let imported = store.import_legacy(&source).unwrap();
        assert_eq!(imported.provider_sessions.get("codex-desktop"), Some(&real));
    }
    #[test]
    fn reading_released_rust_marker_preserves_real_threads_and_other_state() {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::new(folder.path().join("new")).unwrap();
        let session = store
            .create_session_configured("Legacy Rust".into(), None, |_| {})
            .unwrap();
        let path = store.session_path(&session.id).unwrap();
        let mut value = serde_json::to_value(&session).unwrap();
        let claude = Uuid::new_v4().to_string();
        value["providerSessions"] = serde_json::json!({"codex":RETIRED_LOCAL_ROUTE_ID.to_uppercase(),"codex-desktop":RETIRED_LOCAL_ROUTE_ID,"claude":claude});
        fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
        let normalized = read_record(&path).unwrap();
        assert!(!normalized.provider_sessions.contains_key("codex"));
        assert_eq!(
            normalized
                .provider_sessions
                .get("codex-desktop")
                .map(String::as_str),
            Some(RETIRED_LOCAL_ROUTE_ID)
        );
        assert_eq!(normalized.provider_sessions.get("claude"), Some(&claude));
        assert_eq!(normalized.title, "Legacy Rust");
        let real = Uuid::new_v4().to_string();
        value["providerSessions"]["codex"] = serde_json::json!(real);
        fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
        let normal = read_record(&path).unwrap();
        assert_eq!(normal.provider_sessions.get("codex"), Some(&real));
    }
    #[test]
    fn importing_legacy_keeps_source_and_creates_independent_session() {
        let folder = tempfile::tempdir().unwrap();
        let source = folder.path().join("legacy.json");
        let original = r#"{"Id":"69af2300-4c79-41e8-b951-76f0e85857a2","Title":"Legacy","WorkspaceFolder":"E:\\project","Messages":[{"Sender":0,"Text":"Question"},{"Sender":2,"Text":"Partial reply","Interrupted":true}]}"#;
        fs::write(&source, original).unwrap();
        let store = Store::new(folder.path().join("new")).unwrap();
        let session = store.import_legacy(&source).unwrap();
        assert_ne!(session.id, "69af2300-4c79-41e8-b951-76f0e85857a2");
        assert_eq!(session.messages[0].role, "user");
        assert_eq!(session.messages[1].agent, "claude");
        assert_eq!(session.messages[1].status, "interrupted");
        assert_eq!(fs::read_to_string(source).unwrap(), original);
        assert_eq!(store.list_sessions().unwrap().len(), 1);
    }
    #[test]
    fn imports_chat_and_draft_with_available_files_and_records_the_missing_names() {
        let temp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(temp.path()).unwrap();
        let id = Uuid::new_v4();
        let source = root.join("legacy.json");
        let old = root.join("attachments").join(id.simple().to_string());
        fs::create_dir_all(&old).unwrap();
        let present = old.join("present.txt");
        let missing = old.join("missing.txt");
        let draft_only = old.join("draft-only.txt");
        fs::write(&present, "available bytes").unwrap();
        let original = serde_json::json!({
            "Id": id.to_string(),
            "Messages": [{
                "Sender": 0,
                "Text": format!("Question\n\n[Attached files — open them before answering:]\n- {}\n- {}", missing.display(), present.display())
            }, {
                "Sender": 1,
                "Text": "Reply"
            }],
            "Draft": { "Text": "Draft text", "Files": [present, missing, draft_only] }
        });
        let bytes = serde_json::to_vec(&original).unwrap();
        fs::write(&source, &bytes).unwrap();
        let store = Store::new(root.join("new")).unwrap();
        let imported = store.import_legacy(&source).unwrap();
        let persisted = read_record(&store.session_path(&imported.id).unwrap()).unwrap();

        assert!(persisted.messages[0].content.starts_with("Question\n"));
        assert!(!persisted.messages[0].content.contains("missing.txt"));
        assert_eq!(persisted.messages[1].content, "Reply");
        assert_eq!(persisted.messages[0].attachment_ids.len(), 1);
        let draft = persisted.draft.unwrap();
        assert_eq!(draft.text, "Draft text");
        assert_eq!(draft.attachment_ids, persisted.messages[0].attachment_ids);
        assert_eq!(
            persisted.missing_legacy_attachments,
            ["draft-only.txt", "missing.txt"]
        );
        let copies =
            crate::attachments::AttachmentStore::new(root.join("new/attachments")).unwrap();
        let copied = copies.path(&imported.id, &draft.attachment_ids[0]).unwrap();
        assert_eq!(fs::read_to_string(copied).unwrap(), "available bytes");
        assert_eq!(copies.list(&imported.id).unwrap().len(), 1);
        assert_eq!(fs::read(source).unwrap(), bytes);
    }

    #[test]
    fn imports_text_when_the_classic_attachment_folder_is_gone() {
        let temp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(temp.path()).unwrap();
        let id = Uuid::new_v4();
        let source = root.join("legacy.json");
        let missing = root
            .join("attachments")
            .join(id.simple().to_string())
            .join("gone.txt");
        fs::write(&source, serde_json::to_vec(&serde_json::json!({
            "Id": id.to_string(),
            "Messages": [{"Sender":0, "Text":format!("Question\n\n[Attached files — open them before answering:]\n- {}",missing.display())}]
        })).unwrap()).unwrap();
        let store = Store::new(root.join("new")).unwrap();
        let imported = store.import_legacy(&source).unwrap();
        assert_eq!(imported.messages[0].content, "Question");
        assert!(imported.messages[0].attachment_ids.is_empty());
        assert_eq!(imported.missing_legacy_attachments, ["gone.txt"]);
    }

    #[test]
    fn legacy_dates_and_attachments_survive_source_changes() {
        let temp = tempfile::tempdir().unwrap();
        let id = Uuid::new_v4();
        let old = temp
            .path()
            .join("attachments")
            .join(id.simple().to_string());
        fs::create_dir_all(&old).unwrap();
        let attached = old.join("file.txt");
        fs::write(&attached, "source bytes").unwrap();
        let source = temp.path().join("legacy.json");
        let value = serde_json::json!({"Id":id.to_string(),"Title":"Imported","Updated":"2026-12-04T18:00:00+02:00","Brief":"Keep context","Messages":[{"Sender":0,"To":2,"Time":"2026-12-04T18:00:00+02:00","Text":format!("Question\n\n[Attached files — open them before answering:]\n- {}",attached.display())}]});
        fs::write(&source, serde_json::to_vec(&value).unwrap()).unwrap();
        let store = Store::new(temp.path().join("new")).unwrap();
        let imported = store.import_legacy(&source).unwrap();
        assert_eq!(imported.shared_brief.as_deref(), Some("Keep context"));
        assert_eq!(imported.messages[0].agent, "claude");
        assert_eq!(
            imported.updated_at,
            legacy_time("2026-12-04T16:00:00Z").unwrap()
        );
        assert_eq!(imported.messages[0].created_at, imported.updated_at);
        let copies =
            crate::attachments::AttachmentStore::new(temp.path().join("new/attachments")).unwrap();
        let files = copies.list(&imported.id).unwrap();
        assert_eq!(files.len(), 1);
        fs::write(&attached, "changed").unwrap();
        assert_eq!(
            copies
                .preview(&imported.id, &files[0].id)
                .unwrap()
                .text
                .as_deref(),
            Some("source bytes")
        );
        assert!(imported.messages[0].content.contains(
            &copies
                .path(&imported.id, &files[0].id)
                .unwrap()
                .display()
                .to_string()
        ));
    }
}

fn remove_session_files(path: &Path) -> std::io::Result<()> {
    let remove = |file: &Path| match fs::remove_file(file) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        result => result,
    };
    [
        "json",
        "recovery",
        "backup",
        "damaged-primary",
        "damaged-recovery",
        "sidebar",
        "stream",
    ]
    .into_iter()
    .fold(Ok(()), |result, ext| {
        result.and(retry(|| remove(&path.with_extension(ext))))
    })
}

// Classic used this UUID as a route selector. It never identified a local thread.
const RETIRED_LOCAL_ROUTE_ID: &str = "535f53d3-bb51-4ee7-842e-bd1cd30451df";

fn is_retired_route_id(id: &str) -> bool {
    match (Uuid::parse_str(id), Uuid::parse_str(RETIRED_LOCAL_ROUTE_ID)) {
        (Ok(id), Ok(sentinel)) => id == sentinel,
        _ => false,
    }
}
#[cfg(test)]
fn read_record(path: &Path) -> Result<Session, String> {
    decode_record(&fs::read(path).map_err(|e| e.to_string())?)
}

fn decode_record(bytes: &[u8]) -> Result<Session, String> {
    let mut session: Session = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    if session.workspace_from_folder {
        session.workspace_from_folder = false;
        session.inherited_workspace = session.workspace.take();
    }
    if session
        .provider_sessions
        .get("codex")
        .is_some_and(|id| is_retired_route_id(id))
    {
        session.provider_sessions.remove("codex");
        session.provider_sessions.remove("codex-app");
    }
    let by_post = session
        .queue
        .iter()
        .filter(|entry| !entry.attachment_ids.is_empty())
        .map(|entry| (&entry.post_id, &entry.attachment_ids))
        .collect::<std::collections::HashMap<_, _>>();
    for message in &mut session.messages {
        if message.attachment_ids.is_empty() {
            if let Some(ids) = by_post.get(&message.id) {
                message.attachment_ids = ids.to_vec();
            }
        }
    }
    Ok(session)
}

enum Record {
    Missing,
    Valid(Box<Session>),
    Invalid,
    Locked(String),
}

fn checked_record(path: &Path) -> Record {
    let bytes = match retry(|| fs::read(path)) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Record::Missing,
        Err(e) => return Record::Locked(e.to_string()),
    };
    match decode_record(&bytes) {
        Ok(s) if Some(s.id.as_str()) == path.file_stem().and_then(|id| id.to_str()) => {
            Record::Valid(Box::new(s))
        }
        _ => Record::Invalid,
    }
}

fn read_session(path: &Path, state: &mut Observed) -> Result<Session, String> {
    #[cfg(test)]
    {
        state.history_reads += 1;
    }

    if path
        .with_extension("deleted")
        .try_exists()
        .map_err(|e| e.to_string())?
    {
        return Err("This session was deleted.".into());
    }
    let id = path
        .file_stem()
        .and_then(|id| id.to_str())
        .ok_or("Invalid discussion file.")?;
    let recovery_path = path.with_extension("recovery");
    let primary = checked_record(path);
    let recovery = checked_record(&recovery_path);
    // A locked recovery can contain a newer revision. Never overwrite it with stale state.
    if let Record::Locked(reason) = &recovery {
        return Err(format!("Recovery file unavailable: {reason}"));
    }
    let invalid = [
        (path, "primary", matches!(primary, Record::Invalid)),
        (
            recovery_path.as_path(),
            "recovery",
            matches!(recovery, Record::Invalid),
        ),
    ];
    let (mut session, source) = match (primary, recovery) {
        (Record::Valid(p), Record::Valid(r)) if p.revision > r.revision => (*p, "primary"),
        (_, Record::Valid(r)) => (*r, "recovery"),
        (Record::Valid(p), _) => (*p, "primary"),
        (Record::Locked(e), _) => return Err(e),
        _ => match checked_record(&path.with_extension("backup")) {
            Record::Valid(b) => (*b, "backup"),
            _ => {
                return Err(
                    "No readable primary, recovery or backup matches this discussion.".to_owned(),
                )
            }
        },
    };
    if invalid.iter().any(|(_, _, bad)| *bad) || source == "backup" {
        for (damaged, label, bad) in invalid {
            if !bad {
                continue;
            }
            let retained = path.with_extension(format!("damaged-{label}"));
            // Keep the most recent malformed bytes before any save can replace them.
            retry(|| fs::rename(damaged, &retained))
                .map_err(|e| format!("Cannot preserve damaged {label}: {e}"))?;
        }
        state.warnings.insert(id.to_owned(),format!("Opened “{}” from its {source} copy. Check recent messages before sending again. Inspect the retained files in sessions ({id}).",session.title));
        if source == "backup" {
            if !session.queue.is_empty() {
                session.queue_paused = true;
            }
            write_json(path, &session)?;
        }
    }
    history_stream::replay(path, &mut session, state)?;
    Ok(session)
}

// A single previous generation lives alongside the current snapshot. Trayvora
// replaces the primary atomically so this link still references the old bytes.
fn rotate_backup(path: &Path) -> Result<(), String> {
    let temp = path.with_extension(format!("{}.tmp", Uuid::new_v4()));
    if let Err(e) = fs::hard_link(path, &temp) {
        if e.kind() == std::io::ErrorKind::NotFound {
            return Ok(());
        }
        if let Err(error) = fs::copy(path, &temp) {
            let _ = fs::remove_file(&temp);
            return Err(error.to_string());
        }
    }
    if let Err(e) = retry(|| fs::rename(&temp, path.with_extension("backup"))) {
        let _ = fs::remove_file(&temp);
        return Err(e.to_string());
    }
    Ok(())
}

fn store_session(path: &Path, session: &Session, preserve: bool) -> Result<(), String> {
    write_snapshot(path, session, preserve)?;
    remove_quietly(&path.with_extension("stream"));
    Ok(())
}

fn write_snapshot(path: &Path, session: &Session, preserve: bool) -> Result<(), String> {
    let recovery = path.with_extension("recovery");
    if recovery.try_exists().map_err(|e| e.to_string())? {
        // Recovery stays authoritative until the same snapshot is durable in the primary.
        write_json(&recovery, session)?;
        if write_json(path, session).is_ok() {
            remove_quietly(&recovery);
        }
        return Ok(());
    }
    // Failure to rotate must never prevent saving a completed reply.
    let _ = rotate_backup(path);
    match write_json(path, session) {
        Ok(()) => Ok(()),
        Err(primary) if preserve => write_json(&recovery, session).map_err(|fallback| {
            format!("Could not save reply. Primary: {primary}; recovery: {fallback}")
        }),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod concurrency_tests {
    use super::*;

    #[test]
    fn reading_while_saving_never_loses_a_session() {
        let folder = tempfile::tempdir().unwrap();
        let writer = Store::new(folder.path().to_owned()).unwrap();
        // A second store over the same folder reads like another Trayvora process (MCP) would.
        let reader = Store::new(folder.path().to_owned()).unwrap();
        let mut session = writer.create_session("Title".into(), None).unwrap();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let failures = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let thread = {
            let stop = stop.clone();
            let failures = failures.clone();
            std::thread::spawn(move || {
                while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                    let ok = reader
                        .list_sessions()
                        .is_ok_and(|sessions| sessions.len() == 1);
                    if !ok {
                        failures.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    }
                }
            })
        };
        for index in 0..300 {
            session.title = format!("Title {index}");
            session.revision += 1;
            writer.save_session(&session).unwrap();
        }
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        thread.join().unwrap();
        assert_eq!(failures.load(std::sync::atomic::Ordering::Relaxed), 0);
        let sessions = writer.list_sessions().unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].title, "Title 299");
    }

    #[test]
    fn retry_gives_up_after_the_last_attempt_and_passes_other_errors_through() {
        let mut calls = 0;
        let result: std::io::Result<()> = retry(|| {
            calls += 1;
            Err(std::io::Error::from(std::io::ErrorKind::NotFound))
        });
        assert!(result.is_err());
        assert_eq!(calls, 1);
        #[cfg(windows)]
        {
            let mut calls = 0;
            let result: std::io::Result<()> = retry(|| {
                calls += 1;
                Err(std::io::Error::from_raw_os_error(32))
            });
            assert_eq!(result.unwrap_err().raw_os_error(), Some(32));
            assert_eq!(calls, ATTEMPTS);
            let mut calls = 0;
            let value = retry(|| {
                calls += 1;
                if calls < 3 {
                    Err(std::io::Error::from_raw_os_error(5))
                } else {
                    Ok(7)
                }
            })
            .unwrap();
            assert_eq!((value, calls), (7, 3));
        }
    }
}

#[cfg(test)]
mod recovery_tests {
    use super::*;
    #[test]
    fn edits_build_on_recovery_and_deletion_blocks_late_snapshots() {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::new(folder.path().to_owned()).unwrap();
        let session = store.create_session("Original".into(), None).unwrap();
        let mut recovered = session.clone();
        recovered.title = "Recovered reply".into();
        recovered.revision = 2;
        write_json(
            &store
                .session_path(&session.id)
                .unwrap()
                .with_extension("recovery"),
            &recovered,
        )
        .unwrap();
        let reopened = Store::new(folder.path().to_owned()).unwrap();
        assert_eq!(
            reopened.list_sessions().unwrap()[0].title,
            "Recovered reply"
        );
        let (edited, ()) = reopened
            .update_session(&session.id, |session| {
                session.title.push_str(" edited");
                Ok(())
            })
            .unwrap();
        assert_eq!(edited.revision, 3);
        assert_eq!(
            reopened.get_session(&session.id).unwrap().title,
            "Recovered reply edited"
        );
        reopened.delete_session(&session.id).unwrap();
        assert!(reopened
            .update_session_preserving_reply(&session.id, |_| Ok(()))
            .is_err());
        assert!(reopened.save_session(&edited).is_err());
        assert!(Store::new(folder.path().to_owned())
            .unwrap()
            .list_sessions()
            .unwrap()
            .is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn locked_primary_saves_reply_and_later_edits_in_recovery() {
        use std::os::windows::fs::OpenOptionsExt;
        let folder = tempfile::tempdir().unwrap();
        let store = Store::new(folder.path().to_owned()).unwrap();
        let original = store.create_session("Original".into(), None).unwrap();
        let path = store.session_path(&original.id).unwrap();
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&path)
            .unwrap();
        let (reply, ()) = store
            .update_session_preserving_reply(&original.id, |session| {
                session.title = "Reply saved".into();
                Ok(())
            })
            .unwrap();
        assert!(path.with_extension("recovery").is_file());
        let reopened = Store::new(folder.path().to_owned()).unwrap();
        assert_eq!(
            reopened.get_session(&original.id).unwrap().title,
            "Reply saved"
        );
        reopened
            .update_session(&original.id, |session| {
                session.queue_paused = true;
                Ok(())
            })
            .unwrap();
        assert!(reopened.get_session(&original.id).unwrap().queue_paused);
        drop(held);
        reopened.update_session(&original.id, |_| Ok(())).unwrap();
        assert!(!path.with_extension("recovery").exists());
        assert_eq!(read_record(&path).unwrap().title, reply.title);
    }

    #[test]
    fn mismatched_ids_cannot_take_precedence_over_a_valid_record() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::new(tmp.path().to_owned()).unwrap();
        let a = store.create_session("keep".into(), None).unwrap();
        let mut b = store.create_session("other".into(), None).unwrap();
        b.revision = 400;
        let path = store.session_path(&a.id).unwrap();
        let recovery = path.with_extension("recovery");
        write_json(&recovery, &b).unwrap();
        assert_eq!(store.get_session(&a.id).unwrap().title, "keep");
        write_json(&recovery, &a).unwrap();
        write_json(&path, &b).unwrap();
        assert_eq!(store.get_session(&a.id).unwrap().title, "keep");
        assert!(path.with_extension("damaged-primary").exists());
        assert!(path.with_extension("damaged-recovery").exists());
        store.delete_session(&a.id).unwrap();
        assert!(!path.with_extension("damaged-primary").exists());
        assert!(!path.with_extension("damaged-recovery").exists());
        assert!(store.history_warnings().unwrap().is_empty());
    }

    #[test]
    fn rotating_backup_recovers_a_truncated_primary_and_follows_deletion() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::new(tmp.path().to_owned()).unwrap();
        let a = store.create_session("prior".into(), None).unwrap();
        store
            .update_session(&a.id, |s| {
                s.title = "latest".into();
                Ok(())
            })
            .unwrap();
        let path = store.session_path(&a.id).unwrap();
        fs::write(&path, b"{").unwrap();
        let reopened = Store::new(tmp.path().to_owned()).unwrap();
        assert_eq!(reopened.get_session(&a.id).unwrap().title, "prior");
        assert_eq!(reopened.history_warnings().unwrap().len(), 1);
        assert_eq!(
            fs::read(path.with_extension("damaged-primary")).unwrap(),
            b"{"
        );
        reopened.delete_session(&a.id).unwrap();
        assert!(!path.with_extension("backup").exists());
        assert!(!path.with_extension("damaged-primary").exists());
        assert!(reopened.get_session(&a.id).is_err());
    }

    #[test]
    fn corrupt_recovery_preserves_damaged_bytes_and_warns_when_using_primary() {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::new(folder.path().to_owned()).unwrap();
        let original = store.create_session("Old".into(), None).unwrap();
        fs::write(
            store
                .session_path(&original.id)
                .unwrap()
                .with_extension("recovery"),
            b"broken",
        )
        .unwrap();
        assert_eq!(store.list_sessions().unwrap()[0].title, "Old");
        assert_eq!(store.get_session(&original.id).unwrap().title, "Old");
        assert_eq!(store.history_warnings().unwrap().len(), 1);
        let path = store.session_path(&original.id).unwrap();
        assert_eq!(
            fs::read(path.with_extension("damaged-recovery")).unwrap(),
            b"broken"
        );
    }
}

/// Recent snapshots preserve received replies during exclusive Windows file locks
/// and support streaming updates while the authoritative file stamps still match.
fn observe(state: &mut Observed, session: &Session) {
    cache_snapshot(state, Arc::new(session.clone()));
}
fn cache_snapshot(state: &mut Observed, session: Arc<Session>) {
    let cache = &mut state.snapshots;
    const MAX_SNAPSHOTS: usize = 64;
    cache.insert(session.id.clone(), session.clone());
    while cache.len() > MAX_SNAPSHOTS {
        let victim = cache.keys().find(|id| *id != &session.id).cloned();
        if let Some(id) = victim {
            cache.remove(&id);
        } else {
            break;
        }
    }
}

fn read_observed(path: &Path, cache: &mut Observed, preserve: bool) -> Result<Session, String> {
    match read_session(path, cache) {
        Ok(session) => {
            observe(cache, &session);
            Ok(session)
        }
        Err(error) => {
            #[cfg(windows)]
            if preserve
                && !path
                    .with_extension("deleted")
                    .try_exists()
                    .map_err(|e| e.to_string())?
                && !path
                    .with_extension("recovery")
                    .try_exists()
                    .map_err(|e| e.to_string())?
            {
                // Retry the typed I/O operation solely to distinguish lock violations from
                // missing files, permissions, malformed JSON and all other read failures.
                if fs::read(path).is_err_and(|e| matches!(e.raw_os_error(), Some(32 | 33))) {
                    let id = path
                        .file_stem()
                        .and_then(|id| id.to_str())
                        .ok_or("Invalid session path")?;
                    if let Some(session) = cache.snapshots.get(id) {
                        return Ok((**session).clone());
                    }
                }
            }
            #[cfg(not(windows))]
            let _ = preserve;
            Err(error)
        }
    }
}

#[cfg(all(test, windows))]
mod exclusive_recovery_tests {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;

    #[test]
    fn exclusive_primary_lock_uses_observed_state_then_survives_restart() {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::new(folder.path().to_owned()).unwrap();
        let session = store.create_session("Initial".into(), None).unwrap();
        let (latest, ()) = store
            .update_session(&session.id, |session| {
                session.title = "Latest before lock".into();
                Ok(())
            })
            .unwrap();
        let path = store.session_path(&session.id).unwrap();
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&path)
            .unwrap();
        let (saved, ()) = store
            .update_session_preserving_reply(&session.id, |session| {
                assert_eq!(session.title, latest.title);
                session.title = "Received final answer".into();
                Ok(())
            })
            .unwrap();
        assert!(path.with_extension("recovery").is_file());
        let reopened = Store::new(folder.path().to_owned()).unwrap();
        assert_eq!(
            reopened.get_session(&session.id).unwrap().title,
            saved.title
        );
        assert_eq!(
            reopened.list_sessions().unwrap()[0].revision,
            saved.revision
        );
        drop(held);
        reopened
            .update_session(&session.id, |session| {
                session.queue_paused = true;
                Ok(())
            })
            .unwrap();
        assert_eq!(read_record(&path).unwrap().title, saved.title);
        assert!(!path.with_extension("recovery").exists());
    }

    #[test]
    fn cache_does_not_mask_deleted_or_corrupt_records_or_recovery() {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::new(folder.path().to_owned()).unwrap();
        let session = store.create_session("Initial".into(), None).unwrap();
        let path = store.session_path(&session.id).unwrap();
        fs::write(&path, b"corrupt").unwrap();
        assert!(store
            .update_session_preserving_reply(&session.id, |_| Ok(()))
            .is_err());
        write_json(&path, &session).unwrap();
        fs::write(path.with_extension("recovery"), b"corrupt").unwrap();
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&path)
            .unwrap();
        assert!(store
            .update_session_preserving_reply(&session.id, |_| Ok(()))
            .is_err());
        drop(held);
        fs::remove_file(path.with_extension("recovery")).unwrap();
        fs::remove_file(&path).unwrap();
        assert!(store
            .update_session_preserving_reply(&session.id, |_| Ok(()))
            .is_err());
        assert!(!path.with_extension("recovery").exists());
    }
}

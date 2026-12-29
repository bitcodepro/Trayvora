use crate::{claude_history, lock, storage::Session, Engine, Settings};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeBinding {
    pub profile: PathBuf,
    pub workspace: PathBuf,
    pub title: String,
    pub thread_id: String,
}

pub fn profile(session: &Session, settings: &Settings) -> Result<PathBuf, String> {
    if let Some(binding) = &session.claude_binding {
        return Ok(binding.profile.clone());
    }
    if let Some(profile) = &session.claude_run_profile {
        return Ok(profile.clone());
    }
    if session.provider_sessions.contains_key("claude") {
        // Saved discussions from before profile selection used the inherited Claude profile.
        return claude_history::profile(None);
    }
    claude_history::profile(settings.claude_profile.as_deref())
}

pub fn workspace(session: &Session) -> Option<&Path> {
    session
        .claude_binding
        .as_ref()
        .map(|chat| chat.workspace.as_path())
        .or_else(|| session.effective_workspace().map(Path::new))
}

pub fn thread(session: &Session) -> Option<&str> {
    session
        .claude_binding
        .as_ref()
        .map(|chat| chat.thread_id.as_str())
        .or_else(|| session.provider_sessions.get("claude").map(String::as_str))
}

pub struct Lease<'a> {
    engine: &'a Engine,
    key: (String, String),
}
impl Drop for Lease<'_> {
    fn drop(&mut self) {
        if let Ok(mut active) = self.engine.claude_active.lock() {
            active.remove(&self.key);
        }
    }
}

pub fn reserve<'a>(engine: &'a Engine, profile: &Path, thread: &str) -> Result<Lease<'a>, String> {
    let normalized = profile
        .canonicalize()
        .unwrap_or_else(|_| profile.to_owned());
    let name = normalized.to_string_lossy().into_owned();
    #[cfg(windows)]
    let name = name.to_lowercase();
    let key = (name, thread.to_owned());
    if !lock(&engine.claude_active)?.insert(key.clone()) {
        return Err("Claude is already using this chat in another Trayvora discussion.".into());
    }
    Ok(Lease { engine, key })
}

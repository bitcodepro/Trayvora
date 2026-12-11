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
        .or_else(|| session.workspace.as_deref().map(Path::new))
}

pub fn thread(session: &Session) -> Option<&str> {
    session
        .claude_binding
        .as_ref()
        .map(|chat| chat.thread_id.as_str())
        .or_else(|| session.provider_sessions.get("claude").map(String::as_str))
}

type ActiveChats = std::sync::Mutex<std::collections::HashSet<(String, String)>>;

/// One writer per provider chat across all Trayvora discussions. Released on drop.
pub struct Lease<'a> {
    active: &'a ActiveChats,
    key: (String, String),
}
impl Drop for Lease<'_> {
    fn drop(&mut self) {
        if let Ok(mut active) = self.active.lock() {
            active.remove(&self.key);
        }
    }
}

fn profile_key(namespace: &str, profile: &Path) -> String {
    let normalized = profile
        .canonicalize()
        .unwrap_or_else(|_| profile.to_owned());
    let name = normalized.to_string_lossy().into_owned();
    #[cfg(windows)]
    let name = name.to_lowercase();
    format!("{namespace}{name}")
}

fn reserve_in<'a>(
    active: &'a ActiveChats,
    key: (String, String),
    busy: &str,
) -> Result<Lease<'a>, String> {
    if !lock(active)?.insert(key.clone()) {
        return Err(busy.into());
    }
    Ok(Lease { active, key })
}

pub fn reserve<'a>(engine: &'a Engine, profile: &Path, thread: &str) -> Result<Lease<'a>, String> {
    reserve_in(
        &engine.claude_active,
        (profile_key("", profile), thread.to_owned()),
        "Claude is already using this chat in another Trayvora discussion.",
    )
}

/// The Codex profile a Desktop connection uses when none is selected explicitly.
fn codex_profile(profile: Option<&Path>) -> std::path::PathBuf {
    profile
        .map(Path::to_path_buf)
        .or_else(|| {
            std::env::var_os("CODEX_HOME")
                .filter(|path| !path.is_empty())
                .map(Into::into)
        })
        .or_else(|| std::env::var_os("USERPROFILE").map(|home| Path::new(&home).join(".codex")))
        .unwrap_or_else(|| ".codex".into())
}

fn codex_key(profile: Option<&Path>, thread: &str) -> (String, String) {
    (
        profile_key("codex-desktop:", &codex_profile(profile)),
        thread.to_owned(),
    )
}

/// Two discussions linked to one Codex Desktop chat must not start turns in it concurrently.
pub fn reserve_codex<'a>(
    engine: &'a Engine,
    profile: Option<&Path>,
    thread: &str,
) -> Result<Lease<'a>, String> {
    reserve_in(
        &engine.claude_active,
        codex_key(profile, thread),
        "Codex is already answering in this Desktop chat for another Trayvora discussion.",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_writer_per_chat_and_profile() {
        let active = ActiveChats::default();
        let folder = tempfile::tempdir().unwrap();
        let profile = folder.path().join("codex");
        std::fs::create_dir(&profile).unwrap();
        let first = reserve_in(&active, codex_key(Some(&profile), "thread"), "busy").unwrap();
        assert_eq!(
            reserve_in(&active, codex_key(Some(&profile), "thread"), "busy").err(),
            Some("busy".to_owned())
        );
        // Another chat, or the same chat ID in another profile, is independent.
        let other = reserve_in(&active, codex_key(Some(&profile), "other"), "busy").unwrap();
        let elsewhere = reserve_in(&active, codex_key(Some(folder.path()), "thread"), "busy");
        assert!(elsewhere.is_ok());
        // Claude and Codex keys never collide.
        assert!(reserve_in(&active, (profile_key("", &profile), "thread".into()), "busy").is_ok());
        drop(first);
        assert!(reserve_in(&active, codex_key(Some(&profile), "thread"), "busy").is_ok());
        drop(other);
    }
}

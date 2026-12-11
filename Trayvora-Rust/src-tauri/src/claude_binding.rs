use crate::{claude_history, lock, storage::Session, Settings};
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

/// Claude chats in use, keyed by normalized profile and session ID. A second writer waits for the first.
#[derive(Default)]
pub struct ActiveChats {
    active: std::sync::Mutex<std::collections::HashSet<(String, String)>>,
    released: tokio::sync::Notify,
}

pub struct Lease<'a> {
    chats: &'a ActiveChats,
    key: (String, String),
}
impl Drop for Lease<'_> {
    fn drop(&mut self) {
        if let Ok(mut active) = self.chats.active.lock() {
            active.remove(&self.key);
        }
        self.chats.released.notify_waiters();
    }
}

fn key(profile: &Path, thread: &str) -> (String, String) {
    let normalized = profile
        .canonicalize()
        .unwrap_or_else(|_| profile.to_owned());
    let name = normalized.to_string_lossy().into_owned();
    #[cfg(windows)]
    let name = name.to_lowercase();
    (name, thread.to_owned())
}

impl ActiveChats {
    fn try_reserve(&self, key: &(String, String)) -> Result<Option<Lease<'_>>, String> {
        Ok(lock(&self.active)?.insert(key.clone()).then(|| Lease {
            chats: self,
            key: key.clone(),
        }))
    }

    /// Waits while another Trayvora discussion is writing to the same Claude chat.
    /// Returns `Ok(None)` when `stop` is set before the chat becomes free.
    pub async fn reserve(
        &self,
        profile: &Path,
        thread: &str,
        stop: &mut tokio::sync::watch::Receiver<bool>,
        mut waiting: impl FnMut(),
    ) -> Result<Option<Lease<'_>>, String> {
        let key = key(profile, thread);
        let mut announced = false;
        loop {
            let released = self.released.notified();
            tokio::pin!(released);
            released.as_mut().enable();
            if *stop.borrow() {
                return Ok(None);
            }
            if let Some(lease) = self.try_reserve(&key)? {
                return Ok(Some(lease));
            }
            if !announced {
                announced = true;
                waiting();
            }
            tokio::select! {
                _ = &mut released => {}
                changed = stop.changed() => {
                    if changed.is_err() || *stop.borrow() {
                        return Ok(None);
                    }
                }
            }
        }
    }
}

#[tauri::command]
pub(crate) fn set_claude_permissions(
    engine: crate::AppState<'_>,
    id: String,
    mode: String,
) -> Result<Session, String> {
    if !crate::claude_cli::PERMISSION_MODES.contains(&mode.as_str()) {
        return Err("Choose Ask, Allow file edits or Allow everything.".into());
    }
    // Applies to the next Claude request; a running request keeps the mode it started with.
    engine
        .store
        .update_session(&id, |session| {
            session.claude_permission_mode = (mode != "default").then_some(mode);
            session.updated_at = crate::storage::now();
            Ok(())
        })
        .map(|(session, ())| session)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::sync::watch;

    #[tokio::test]
    async fn two_writers_to_one_chat_wait_and_cancelled_waiters_release_their_slot() {
        let chats = std::sync::Arc::new(ActiveChats::default());
        let profile = tempfile::tempdir().unwrap();
        let (_keep, mut never) = watch::channel(false);
        let first = chats
            .reserve(profile.path(), "chat", &mut never, || {})
            .await
            .unwrap()
            .expect("first writer");

        // Another chat in the same profile is independent.
        let other = chats
            .reserve(profile.path(), "other", &mut never, || {})
            .await
            .unwrap();
        assert!(other.is_some());
        drop(other);

        // A cancelled waiter gives up without taking the slot.
        let (cancel, mut cancelled) = watch::channel(false);
        let waiter = {
            let chats = chats.clone();
            let path = profile.path().to_owned();
            tokio::spawn(async move {
                chats
                    .reserve(&path, "chat", &mut cancelled, || {})
                    .await
                    .map(|lease| lease.is_some())
            })
        };
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!waiter.is_finished());
        cancel.send_replace(true);
        assert_eq!(waiter.await.unwrap(), Ok(false));

        // The queued second writer starts as soon as the first finishes.
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let second = {
            let chats = chats.clone();
            let path = profile.path().to_owned();
            tokio::spawn(async move {
                let (_keep, mut stop) = watch::channel(false);
                let mut started = Some(started_tx);
                let lease = chats
                    .reserve(&path, "chat", &mut stop, || {
                        if let Some(sender) = started.take() {
                            let _ = sender.send(());
                        }
                    })
                    .await
                    .unwrap();
                lease.is_some()
            })
        };
        started_rx.await.unwrap();
        assert!(!second.is_finished());
        drop(first);
        assert!(tokio::time::timeout(Duration::from_secs(5), second)
            .await
            .unwrap()
            .unwrap());
        // Every lease is released again.
        assert!(chats.active.lock().unwrap().is_empty());
    }
}

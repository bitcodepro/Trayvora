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

/// Provider chats in use, keyed by normalized profile and chat ID. One writer per chat across all
/// Trayvora discussions: a second Claude writer waits for the first, a second Codex Desktop writer is refused.
#[derive(Default)]
pub struct ActiveChats {
    active: std::sync::Mutex<std::collections::HashSet<(String, String)>>,
    released: tokio::sync::Notify,
}

/// Released on drop.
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

fn profile_key(namespace: &str, profile: &Path) -> String {
    let normalized = profile
        .canonicalize()
        .unwrap_or_else(|_| profile.to_owned());
    let name = normalized.to_string_lossy().into_owned();
    #[cfg(windows)]
    let name = name.to_lowercase();
    format!("{namespace}{name}")
}

fn key(profile: &Path, thread: &str) -> (String, String) {
    (profile_key("", profile), thread.to_owned())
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

/// The Codex profile a Desktop connection uses when none is selected explicitly.
pub(crate) fn codex_profile(profile: Option<&Path>) -> std::path::PathBuf {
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

fn reserve_now<'a>(
    chats: &'a ActiveChats,
    key: (String, String),
    busy: &str,
) -> Result<Lease<'a>, String> {
    chats.try_reserve(&key)?.ok_or_else(|| busy.into())
}

/// Two discussions linked to one Codex Desktop chat must not start turns in it concurrently.
pub fn reserve_codex<'a>(
    engine: &'a Engine,
    profile: Option<&Path>,
    thread: &str,
) -> Result<Lease<'a>, String> {
    reserve_now(
        &engine.claude_active,
        codex_key(profile, thread),
        "Codex is already answering in this Desktop chat for another Trayvora discussion.",
    )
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

/// The Claude model and reasoning effort for this discussion's next request, chosen in the composer.
/// "auto" leaves the choice to the Claude Code CLI, like `/model auto`; a value that is not sent
/// is kept, so the model and effort pickers never overwrite each other's newer choice.
#[tauri::command]
pub(crate) fn set_claude_options(
    engine: crate::AppState<'_>,
    id: String,
    model: Option<String>,
    effort: Option<String>,
) -> Result<Session, String> {
    let (model, effort) = claude_options(model, effort)?;
    engine
        .store
        .update_session(&id, |session| {
            if let Some(model) = model {
                session.claude_model = model;
            }
            if let Some(effort) = effort {
                session.claude_effort = effort;
            }
            session.updated_at = crate::storage::now();
            Ok(())
        })
        .map(|(session, ())| session)
}

/// The Codex model and reasoning effort for this discussion's next request, chosen in the composer.
/// "auto" keeps the Codex profile's default model and the model's default effort; a value that is
/// not sent is kept.
#[tauri::command]
pub(crate) fn set_codex_options(
    engine: crate::AppState<'_>,
    id: String,
    model: Option<String>,
    effort: Option<String>,
) -> Result<Session, String> {
    let (model, effort) = codex_options(model, effort)?;
    engine
        .store
        .update_session(&id, |session| {
            if let Some(model) = model {
                session.codex_model = model;
            }
            if let Some(effort) = effort {
                session.codex_effort = effort;
            }
            session.updated_at = crate::storage::now();
            Ok(())
        })
        .map(|(session, ())| session)
}

/// A picker's value: None when not sent (keep), Some(None) for "auto", Some(Some(value)) otherwise.
type Choice = Option<Option<String>>;

fn codex_options(
    model: Option<String>,
    effort: Option<String>,
) -> Result<(Choice, Choice), String> {
    let chosen = |value: String| (value != "auto" && !value.is_empty()).then_some(value);
    let model = model.map(chosen);
    if model
        .as_ref()
        .and_then(Option::as_deref)
        .is_some_and(|model| !crate::codex_desktop::valid_model(model))
    {
        return Err("Choose a Codex model from the list.".into());
    }
    let effort = effort.map(|effort| chosen(effort.to_ascii_lowercase()));
    if effort
        .as_ref()
        .and_then(Option::as_deref)
        .is_some_and(|effort| !crate::codex_desktop::CODEX_EFFORTS.contains(&effort))
    {
        return Err("Choose a supported reasoning effort.".into());
    }
    Ok((model, effort))
}

fn claude_options(
    model: Option<String>,
    effort: Option<String>,
) -> Result<(Choice, Choice), String> {
    let pick = |value: Option<String>, allowed: &[&str], error: &str| -> Result<Choice, String> {
        let Some(value) = value else {
            return Ok(None);
        };
        let value = value.to_ascii_lowercase();
        if !allowed.contains(&value.as_str()) {
            return Err(error.to_owned());
        }
        Ok(Some((value != "auto").then_some(value)))
    };
    Ok((
        pick(
            model,
            crate::provider_commands::CLAUDE_MODELS,
            "Choose a supported Claude model.",
        )?,
        pick(
            effort,
            crate::provider_commands::EFFORT,
            "Choose a supported reasoning effort.",
        )?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::sync::watch;

    #[test]
    fn claude_options_accept_only_offered_values() {
        assert_eq!(
            claude_options(Some("Opus".into()), Some("high".into())).unwrap(),
            (Some(Some("opus".into())), Some(Some("high".into())))
        );
        // "auto" clears the choice; a value that is not sent is kept.
        assert_eq!(
            claude_options(Some("auto".into()), None).unwrap(),
            (Some(None), None)
        );
        assert_eq!(claude_options(None, None).unwrap(), (None, None));
        assert!(claude_options(Some("gpt-5".into()), None).is_err());
        assert!(claude_options(None, Some("extreme".into())).is_err());
    }

    #[test]
    fn codex_options_accept_listed_names_and_known_efforts() {
        assert_eq!(
            codex_options(Some("gpt-5.1-codex".into()), Some("XHigh".into())).unwrap(),
            (
                Some(Some("gpt-5.1-codex".into())),
                Some(Some("xhigh".into()))
            )
        );
        assert_eq!(
            codex_options(Some("auto".into()), Some("auto".into())).unwrap(),
            (Some(None), Some(None))
        );
        assert_eq!(
            codex_options(None, Some("low".into())).unwrap(),
            (None, Some(Some("low".into())))
        );
        assert!(codex_options(Some("gpt 5".into()), None).is_err());
        assert!(codex_options(None, Some("max".into())).is_err());
    }

    #[test]
    fn one_codex_writer_per_chat_and_profile() {
        let active = ActiveChats::default();
        let folder = tempfile::tempdir().unwrap();
        let profile = folder.path().join("codex");
        std::fs::create_dir(&profile).unwrap();
        let first = reserve_now(&active, codex_key(Some(&profile), "thread"), "busy").unwrap();
        assert_eq!(
            reserve_now(&active, codex_key(Some(&profile), "thread"), "busy").err(),
            Some("busy".to_owned())
        );
        // Another chat, or the same chat ID in another profile, is independent.
        let other = reserve_now(&active, codex_key(Some(&profile), "other"), "busy").unwrap();
        let elsewhere = reserve_now(&active, codex_key(Some(folder.path()), "thread"), "busy");
        assert!(elsewhere.is_ok());
        // Claude and Codex keys never collide.
        assert!(reserve_now(&active, key(&profile, "thread"), "busy").is_ok());
        drop(first);
        assert!(reserve_now(&active, codex_key(Some(&profile), "thread"), "busy").is_ok());
        drop(other);
    }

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

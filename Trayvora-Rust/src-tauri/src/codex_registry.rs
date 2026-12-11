//! Codex Desktop chats waiting to appear in Codex Desktop's chat list (C# `CodexDesktopChats`).
//!
//! Codex Desktop lists a chat without a project only when its thread ID is in
//! `projectless-thread-ids` of `<profile>\.codex-global-state.json`. Codex Desktop rewrites that file
//! while it runs, so an ID is added only while Codex Desktop is closed. Trayvora Classic kept the
//! waiting IDs in `settings\codex-pending-chats.json`; they are imported here into
//! `codex-pending-chats.json` with the Codex profile they belong to and added when Codex Desktop
//! is not running. Every other value in the state file is kept, and the first change leaves a
//! `.trayvora-backup` copy beside it.
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
    time::Duration,
};

const FILE: &str = "codex-pending-chats.json";
const KEY: &str = "projectless-thread-ids";
const STATE_LIMIT: u64 = 32 * 1024 * 1024;
const MAX_PENDING: usize = 500;
static GATE: Mutex<()> = Mutex::new(());

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct Pending {
    profile: PathBuf,
    thread: String,
}

fn file(root: &Path) -> PathBuf {
    root.join(FILE)
}

fn read(root: &Path) -> Vec<Pending> {
    fs::read(file(root))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn write(root: &Path, pending: &[Pending]) -> Result<(), String> {
    let path = file(root);
    if pending.is_empty() {
        return match fs::remove_file(&path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.to_string()),
            _ => Ok(()),
        };
    }
    fs::create_dir_all(root).map_err(|error| error.to_string())?;
    let temporary = root.join(format!("{FILE}.{}.tmp", uuid::Uuid::new_v4().simple()));
    let bytes = serde_json::to_vec_pretty(pending).map_err(|error| error.to_string())?;
    let result = fs::write(&temporary, bytes)
        .and_then(|_| crate::storage::retry(|| fs::rename(&temporary, &path)))
        .map_err(|error| error.to_string());
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

/// The Codex profile Trayvora uses when none is named: `CODEX_HOME`, else `%USERPROFILE%\.codex`.
pub(crate) fn default_profile() -> Option<PathBuf> {
    std::env::var_os("CODEX_HOME")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            std::env::var_os("USERPROFILE")
                .filter(|home| !home.is_empty())
                .map(|home| PathBuf::from(home).join(".codex"))
        })
}

fn valid_thread(thread: &str) -> bool {
    uuid::Uuid::parse_str(thread).is_ok_and(|id| !id.is_nil())
}

/// Adds Classic's waiting chats for `profile`. Returns how many thread IDs are now waiting.
pub(crate) fn import(root: &Path, profile: &Path, threads: &[String]) -> Result<usize, String> {
    let _gate = GATE
        .lock()
        .map_err(|_| "Pending Codex chats are unavailable.")?;
    let mut pending = read(root);
    for thread in threads.iter().map(|thread| thread.trim()) {
        let item = Pending {
            profile: profile.to_owned(),
            thread: thread.to_owned(),
        };
        if valid_thread(thread) && !pending.contains(&item) && pending.len() < MAX_PENDING {
            pending.push(item);
        }
    }
    write(root, &pending)?;
    Ok(pending.len())
}

/// Adds waiting chats to Codex Desktop's list while it is closed. True when nothing is left waiting.
pub(crate) fn apply_pending(root: &Path, running: bool) -> bool {
    let Ok(_gate) = GATE.lock() else { return false };
    let pending = read(root);
    if pending.is_empty() {
        return true;
    }
    if running {
        return false;
    }
    let mut profiles: Vec<&Path> = pending.iter().map(|item| item.profile.as_path()).collect();
    profiles.sort();
    profiles.dedup();
    let mut added = Vec::new();
    for profile in profiles {
        let threads: Vec<&str> = pending
            .iter()
            .filter(|item| item.profile == profile)
            .map(|item| item.thread.as_str())
            .collect();
        if add_to_state(root, &profile.join(".codex-global-state.json"), &threads) {
            added.push(profile.to_owned());
        }
    }
    let left: Vec<Pending> = pending
        .into_iter()
        .filter(|item| !added.contains(&item.profile))
        .collect();
    write(root, &left).is_ok() && left.is_empty()
}

/// Adds thread IDs to the projectless list through the shared writer, which keeps every other
/// value and its order. A linked, oversized or missing state file is left alone.
fn add_to_state(root: &Path, state: &Path, threads: &[&str]) -> bool {
    let Ok(metadata) = fs::symlink_metadata(state) else {
        return false;
    };
    if crate::legacy_catalog::reparse(&metadata) || !metadata.is_file() || metadata.len() > STATE_LIMIT
    {
        return false;
    }
    let threads: Vec<String> = threads.iter().map(|thread| (*thread).to_owned()).collect();
    crate::desktop_registration::add_to_codex_state(state, &threads, root)
}

/// True while the Codex Desktop app (not the codex CLI) is running. Unknown counts as running.
pub(crate) fn desktop_running() -> bool {
    crate::desktop_registration::codex_desktop_running()
}

/// Adds waiting chats every 15 seconds while Trayvora runs, as soon as Codex Desktop is closed.
/// Chats wait here when Trayvora created them while Codex Desktop was open, or came from Classic.
pub(crate) fn watch(root: PathBuf) {
    if !cfg!(windows) {
        return;
    }
    std::thread::spawn(move || loop {
        // Nothing waits in most sessions; skip looking at the running processes then.
        if file(&root).exists() {
            apply_pending(&root, desktop_running());
        }
        std::thread::sleep(Duration::from_secs(15));
    });
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn waits_while_codex_desktop_runs_then_keeps_other_state_values() {
        let data = tempfile::tempdir().unwrap();
        let profile = tempfile::tempdir().unwrap();
        let state = profile.path().join(".codex-global-state.json");
        let known = uuid::Uuid::new_v4().to_string();
        let new = uuid::Uuid::new_v4().to_string();
        fs::write(
            &state,
            serde_json::json!({"theme":"dark", KEY: [known]}).to_string(),
        )
        .unwrap();
        let threads = vec![
            new.clone(),
            known.clone(),
            "not-a-thread".into(),
            new.clone(),
        ];
        assert_eq!(import(data.path(), profile.path(), &threads).unwrap(), 2);
        assert!(!apply_pending(data.path(), true));
        let unchanged: Value = serde_json::from_slice(&fs::read(&state).unwrap()).unwrap();
        assert_eq!(unchanged[KEY].as_array().unwrap().len(), 1);

        assert!(apply_pending(data.path(), false));
        let updated: Value = serde_json::from_slice(&fs::read(&state).unwrap()).unwrap();
        assert_eq!(updated["theme"], "dark");
        assert_eq!(updated[KEY], serde_json::json!([known, new]));
        assert!(profile
            .path()
            .join(".codex-global-state.json.trayvora-backup")
            .exists());
        assert!(!file(data.path()).exists());
        assert!(apply_pending(data.path(), false));
    }

    #[test]
    fn keeps_waiting_until_the_profile_has_a_state_file() {
        let data = tempfile::tempdir().unwrap();
        let profile = tempfile::tempdir().unwrap();
        let thread = uuid::Uuid::new_v4().to_string();
        import(data.path(), profile.path(), &[thread.clone()]).unwrap();
        assert!(!apply_pending(data.path(), false));
        assert_eq!(read(data.path()).len(), 1);
        fs::write(profile.path().join(".codex-global-state.json"), "{}").unwrap();
        assert!(apply_pending(data.path(), false));
        let state: Value = serde_json::from_slice(
            &fs::read(profile.path().join(".codex-global-state.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(state[KEY], serde_json::json!([thread]));
    }
}

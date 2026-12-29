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
    time::Duration,
};

const FILE: &str = "codex-pending-chats.json";
#[cfg(test)]
const KEY: &str = "projectless-thread-ids";
const MAX_PENDING: usize = 500;

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Pending {
    profile: PathBuf,
    thread: String,
}

fn file(root: &Path) -> PathBuf {
    root.join(FILE)
}

// Never replace a queue that we could not read. Keep errors free of JSON values
// because registration failures can be displayed in the activity log.
fn read(root: &Path) -> Result<Vec<Pending>, String> {
    let path = file(root);
    let metadata = match fs::symlink_metadata(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(format!("Cannot inspect {FILE}: {error}")),
        Ok(metadata) => metadata,
    };
    if !metadata.is_file() || crate::legacy_catalog::reparse(&metadata) {
        return Err(format!("{FILE} is not a regular file."));
    }
    let bytes = fs::read(path).map_err(|error| format!("Cannot read {FILE}: {error}"))?;
    let pending: Vec<Pending> = serde_json::from_slice(&bytes).map_err(|error| {
        format!(
            "Invalid {FILE} at line {}, column {}. The queue was left unchanged.",
            error.line(),
            error.column()
        )
    })?;
    if pending
        .iter()
        .any(|row| !row.profile.is_absolute() || !valid_thread(&row.thread))
    {
        return Err(format!(
            "Invalid profile or thread in {FILE}. The queue was left unchanged."
        ));
    }
    Ok(pending)
}

// The watcher, imports and live deliveries can run in separate Trayvora processes.
// Lock a stable sidecar because the queue itself is atomically renamed or deleted.
fn lock_queue(root: &Path) -> Result<fs::File, String> {
    fs::create_dir_all(root).map_err(|error| error.to_string())?;
    let guard = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(root.join("codex-pending-chats.lock"))
        .map_err(|error| format!("Cannot lock {FILE}: {error}"))?;
    guard
        .lock()
        .map_err(|error| format!("Cannot lock {FILE}: {error}"))?;
    Ok(guard)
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
    if !profile.is_absolute() {
        return Err("Choose an absolute Codex profile path.".into());
    }
    let _gate = lock_queue(root)?;
    let mut pending = read(root)?;
    let previous = pending.len();
    for thread in threads.iter().map(|thread| thread.trim()) {
        let item = Pending {
            profile: profile.to_owned(),
            thread: thread.to_owned(),
        };
        if valid_thread(thread) && !pending.contains(&item) {
            if pending.len() >= MAX_PENDING {
                return Err(format!("{FILE} is full. The queue was left unchanged."));
            }
            pending.push(item);
        }
    }
    if pending.len() != previous {
        write(root, &pending)?;
    }
    Ok(pending.len())
}

/// Adds waiting chats to Codex Desktop's list while it is closed. True when nothing is left waiting.
pub(crate) fn apply_pending(root: &Path, running: impl Fn() -> bool) -> Result<bool, String> {
    let _gate = lock_queue(root)?;
    let pending = read(root)?;
    if pending.is_empty() {
        return Ok(true);
    }
    if running() {
        return Ok(false);
    }
    let mut profiles: Vec<&Path> = pending.iter().map(|item| item.profile.as_path()).collect();
    profiles.sort();
    profiles.dedup();
    let mut added = Vec::new();
    for profile in profiles {
        let threads: Vec<String> = pending
            .iter()
            .filter(|item| item.profile == profile)
            .map(|item| item.thread.clone())
            .collect();
        let state = crate::desktop_registration::codex_state_file(profile);
        if crate::desktop_registration::add_to_codex_state_if_closed(
            &state, &threads, root, &running,
        ) {
            added.push(profile.to_owned());
        }
    }
    if added.is_empty() {
        return Ok(false);
    }
    let left: Vec<Pending> = pending
        .into_iter()
        .filter(|item| !added.contains(&item.profile))
        .collect();
    write(root, &left)?;
    Ok(left.is_empty())
}

/// Adds waiting chats every 15 seconds while Trayvora runs, as soon as Codex Desktop is closed.
/// Chats wait here when Trayvora created them while Codex Desktop was open, or came from Classic.
pub(crate) fn watch(root: PathBuf) {
    if !cfg!(windows) {
        return;
    }
    std::thread::spawn(move || {
        let mut warned = false;
        loop {
            // Nothing waits in most sessions; skip looking at the running processes then.
            if !matches!(
                fs::symlink_metadata(file(&root)),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound
            ) {
                match apply_pending(&root, crate::desktop_registration::codex_desktop_running) {
                    Err(error) if !warned => {
                        crate::error_log::write(&root, "Codex Desktop chat list", None, &error);
                        warned = true;
                    }
                    Ok(_) => warned = false,
                    Err(_) => {}
                }
            }
            std::thread::sleep(Duration::from_secs(15));
        }
    });
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn invalid_queue_is_never_replaced_or_reported_as_drained() {
        let data = tempfile::tempdir().unwrap();
        let profile = tempfile::tempdir().unwrap();
        let state = profile.path().join(".codex-global-state.json");
        fs::write(&state, "{}").unwrap();
        let thread = uuid::Uuid::new_v4().to_string();
        let path = file(data.path());
        for damaged in [
            String::new(),
            r#"[{"thread":"truncated"#.to_owned(),
            serde_json::json!([{"profile":profile.path(),"thread":"invalid"}]).to_string(),
            serde_json::json!([{"profile":"relative","thread":thread}]).to_string(),
        ] {
            fs::write(&path, &damaged).unwrap();
            assert!(import(data.path(), profile.path(), std::slice::from_ref(&thread)).is_err());
            assert!(apply_pending(data.path(), || false).is_err());
            assert!(crate::desktop_registration::register_codex_chat(
                profile.path(),
                data.path(),
                &thread,
                || false
            )
            .is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), damaged);
            assert_eq!(fs::read_to_string(&state).unwrap(), "{}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn unreadable_queue_survives_import_then_accepts_new_chats_after_unlock() {
        use std::os::windows::fs::OpenOptionsExt;
        let data = tempfile::tempdir().unwrap();
        let profile = tempfile::tempdir().unwrap();
        let path = file(data.path());
        let old = uuid::Uuid::new_v4().to_string();
        let new = uuid::Uuid::new_v4().to_string();
        import(data.path(), profile.path(), std::slice::from_ref(&old)).unwrap();
        let before = fs::read(&path).unwrap();
        // A rename is allowed even though reading is not. A lossy fallback to
        // an empty queue would succeed in overwriting the original here.
        let lock = fs::OpenOptions::new()
            .read(true)
            .share_mode(4)
            .open(&path)
            .unwrap();
        assert!(import(data.path(), profile.path(), std::slice::from_ref(&new)).is_err());
        assert!(apply_pending(data.path(), || false).is_err());
        drop(lock);
        assert_eq!(fs::read(&path).unwrap(), before);
        assert_eq!(
            import(data.path(), profile.path(), std::slice::from_ref(&new)).unwrap(),
            2
        );
        let pending = read(data.path()).unwrap();
        assert_eq!(pending[0].thread, old);
        assert_eq!(pending[1].thread, new);
    }

    #[test]
    fn desktop_start_between_checks_leaves_both_files_unchanged_until_retry() {
        let data = tempfile::tempdir().unwrap();
        let profile = tempfile::tempdir().unwrap();
        let state = profile.path().join(".codex-global-state.json");
        fs::write(&state, r#"{"theme":"dark"}"#).unwrap();
        let thread = uuid::Uuid::new_v4().to_string();
        import(data.path(), profile.path(), std::slice::from_ref(&thread)).unwrap();
        let before = fs::read(file(data.path())).unwrap();
        let checked = std::cell::Cell::new(false);
        assert!(!apply_pending(data.path(), || checked.replace(true)).unwrap());
        assert_eq!(fs::read_to_string(&state).unwrap(), r#"{"theme":"dark"}"#);
        assert_eq!(fs::read(file(data.path())).unwrap(), before);
        fs::write(&state, r#"{"theme":"light"}"#).unwrap();
        assert!(apply_pending(data.path(), || false).unwrap());
        let after: Value = serde_json::from_slice(&fs::read(&state).unwrap()).unwrap();
        assert_eq!(after["theme"], "light");
        assert_eq!(after[KEY], serde_json::json!([thread]));
    }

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
        assert!(!apply_pending(data.path(), || true).unwrap());
        let unchanged: Value = serde_json::from_slice(&fs::read(&state).unwrap()).unwrap();
        assert_eq!(unchanged[KEY].as_array().unwrap().len(), 1);

        assert!(apply_pending(data.path(), || false).unwrap());
        let updated: Value = serde_json::from_slice(&fs::read(&state).unwrap()).unwrap();
        assert_eq!(updated["theme"], "dark");
        assert_eq!(updated[KEY], serde_json::json!([known, new]));
        assert!(profile
            .path()
            .join(".codex-global-state.json.trayvora-backup")
            .exists());
        assert!(!file(data.path()).exists());
        assert!(apply_pending(data.path(), || false).unwrap());
    }

    #[test]
    fn keeps_waiting_until_the_profile_has_a_state_file() {
        let data = tempfile::tempdir().unwrap();
        let profile = tempfile::tempdir().unwrap();
        let thread = uuid::Uuid::new_v4().to_string();
        import(data.path(), profile.path(), &[thread.clone()]).unwrap();
        assert!(!apply_pending(data.path(), || false).unwrap());
        assert_eq!(read(data.path()).unwrap().len(), 1);
        fs::write(profile.path().join(".codex-global-state.json"), "{}").unwrap();
        assert!(apply_pending(data.path(), || false).unwrap());
        let state: Value = serde_json::from_slice(
            &fs::read(profile.path().join(".codex-global-state.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(state[KEY], serde_json::json!([thread]));
    }
}

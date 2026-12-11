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
use serde_json::Value;
use std::{
    fs,
    io::Read,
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
        if add_to_state(&profile.join(".codex-global-state.json"), &threads) {
            added.push(profile.to_owned());
        }
    }
    let left: Vec<Pending> = pending
        .into_iter()
        .filter(|item| !added.contains(&item.profile))
        .collect();
    write(root, &left).is_ok() && left.is_empty()
}

/// Adds thread IDs to the projectless list, keeping every other value in the file as it is.
fn add_to_state(state: &Path, threads: &[&str]) -> bool {
    let result = (|| -> Result<bool, String> {
        let metadata = fs::symlink_metadata(state).map_err(|error| error.to_string())?;
        if crate::legacy_catalog::reparse(&metadata)
            || !metadata.is_file()
            || metadata.len() > STATE_LIMIT
        {
            return Ok(false);
        }
        let mut bytes = Vec::new();
        fs::File::open(state)
            .and_then(|file| file.take(STATE_LIMIT + 1).read_to_end(&mut bytes))
            .map_err(|error| error.to_string())?;
        let mut root: Value = serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
        let Some(object) = root.as_object_mut() else {
            return Ok(false);
        };
        let list = object
            .entry(KEY)
            .or_insert_with(|| Value::Array(Vec::new()));
        if !list.is_array() {
            *list = Value::Array(Vec::new());
        }
        let list = list.as_array_mut().expect("array");
        let mut changed = false;
        for thread in threads {
            if !list.iter().any(|item| item.as_str() == Some(thread)) {
                list.push(Value::String((*thread).to_owned()));
                changed = true;
            }
        }
        if !changed {
            return Ok(true);
        }
        let backup = state.with_file_name(format!(
            "{}.trayvora-backup",
            state
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or(".codex-global-state.json")
        ));
        if !backup.exists() {
            fs::copy(state, &backup).map_err(|error| error.to_string())?;
        }
        let temporary = state.with_file_name(format!(
            ".codex-global-state.json.trayvora-{}.tmp",
            uuid::Uuid::new_v4().simple()
        ));
        let output = serde_json::to_vec(&root).map_err(|error| error.to_string())?;
        let written = fs::write(&temporary, output)
            .and_then(|_| crate::storage::retry(|| fs::rename(&temporary, state)));
        if let Err(error) = written {
            let _ = fs::remove_file(&temporary);
            return Err(error.to_string());
        }
        Ok(true)
    })();
    result.unwrap_or(false)
}

/// True while the Codex Desktop app (not the codex CLI) is running. Unknown counts as running.
#[cfg(windows)]
pub(crate) fn desktop_running() -> bool {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
                TH32CS_SNAPPROCESS,
            },
            Threading::{
                OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
            },
        },
    };
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return true;
    }
    let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
    let mut found = false;
    let mut more = unsafe { Process32FirstW(snapshot, &mut entry) } != 0;
    while more && !found {
        let end = entry
            .szExeFile
            .iter()
            .position(|unit| *unit == 0)
            .unwrap_or(entry.szExeFile.len());
        // The Codex Desktop app is "Codex.exe"; the CLI is "codex.exe".
        if String::from_utf16_lossy(&entry.szExeFile[..end]) == "Codex.exe" {
            let process =
                unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, entry.th32ProcessID) };
            found = true;
            if !process.is_null() {
                let mut image = vec![0u16; 32768];
                let mut length = image.len() as u32;
                if unsafe {
                    QueryFullProcessImageNameW(process, 0, image.as_mut_ptr(), &mut length)
                } != 0
                {
                    let path = String::from_utf16_lossy(&image[..length as usize]).to_lowercase();
                    found = path.contains(r"\openai.codex");
                }
                unsafe { CloseHandle(process) };
            }
        }
        more = unsafe { Process32NextW(snapshot, &mut entry) } != 0;
    }
    unsafe { CloseHandle(snapshot) };
    found
}

#[cfg(not(windows))]
pub(crate) fn desktop_running() -> bool {
    true
}

/// Adds waiting chats once Codex Desktop is closed, checking every 30 seconds while any wait.
pub(crate) fn watch(root: PathBuf) {
    if !file(&root).exists() {
        return;
    }
    std::thread::spawn(move || {
        while !apply_pending(&root, desktop_running()) {
            std::thread::sleep(Duration::from_secs(30));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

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

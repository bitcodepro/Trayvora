use crate::{storage, AppState};
use serde::{Deserialize, Serialize};
use std::{fs, io::Read, path::Path, sync::Mutex};

const RETENTION: u64 = 7 * 24 * 60 * 60;
const CAPACITY: usize = 512;
const FILE_LIMIT: u64 = 128 * 1024;
static WRITER: Mutex<()> = Mutex::new(());

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Event {
    Started,
    WindowsSuspended,
    WindowsResumed,
    VoiceActionFailed,
    AudioExportFailed,
    AudioExported,
    CodexCompleted,
    CodexFailed,
    ClaudeCompleted,
    ClaudeFailed,
    ReplyPersistenceFailed,
    #[serde(other)]
    Unknown,
}

impl Event {
    fn is_error(self) -> bool {
        matches!(
            self,
            Self::VoiceActionFailed
                | Self::AudioExportFailed
                | Self::CodexFailed
                | Self::ClaudeFailed
                | Self::ReplyPersistenceFailed
        )
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Entry {
    timestamp: u64,
    event: Event,
}

fn read(root: &Path, now: u64) -> Result<Vec<Entry>, String> {
    let file = match fs::File::open(root.join("diagnostics.json")) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => return Err("Could not open the local diagnostics log.".into()),
    };
    let mut bytes = Vec::new();
    file.take(FILE_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "Could not read the local diagnostics log.")?;
    if bytes.len() as u64 > FILE_LIMIT {
        return Err("The local diagnostics log exceeds its storage limit.".into());
    }
    let mut entries: Vec<Entry> =
        serde_json::from_slice(&bytes).map_err(|_| "The local diagnostics log is unreadable.")?;
    entries.retain(|entry| {
        !matches!(entry.event, Event::Unknown)
            && entry.timestamp >= now.saturating_sub(RETENTION)
            && entry.timestamp <= now
    });
    let excess = entries.len().saturating_sub(CAPACITY);
    entries.drain(..excess);
    Ok(entries)
}

pub(crate) fn record(root: &Path, event: Event) {
    let Ok(_guard) = WRITER.lock() else { return };
    let timestamp = storage::now();
    let Ok(mut entries) = read(root, timestamp) else {
        return;
    };
    if entries.len() == CAPACITY {
        entries.remove(0);
    }
    entries.push(Entry { timestamp, event });
    let _ = storage::write_json(&root.join("diagnostics.json"), &entries);
}

#[tauri::command]
pub(crate) fn app_diagnostics(
    window: tauri::WebviewWindow,
    engine: AppState<'_>,
    errors_only: bool,
) -> Result<Vec<Entry>, String> {
    if window.label() != "main" {
        return Err("Open diagnostics in the main window.".into());
    }
    let mut entries = read(&engine.data_root, storage::now())?;
    if errors_only {
        entries.retain(|entry| entry.event.is_error());
    }
    entries.reverse();
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn expired_events_are_excluded_and_only_fixed_fields_are_written() {
        let root = tempfile::tempdir().unwrap();
        let now = storage::now();
        storage::write_json(
            &root.path().join("diagnostics.json"),
            &vec![
                Entry {
                    timestamp: now.saturating_sub(RETENTION + 1),
                    event: Event::Started,
                },
                Entry {
                    timestamp: now,
                    event: Event::CodexCompleted,
                },
            ],
        )
        .unwrap();
        record(root.path(), Event::VoiceActionFailed);
        let entries = read(root.path(), storage::now()).unwrap();
        assert_eq!(entries.len(), 2);
        assert!(entries.last().unwrap().event.is_error());
        assert_eq!(
            serde_json::to_value(&entries[0]).unwrap(),
            serde_json::json!({"timestamp":now,"event":"codexCompleted"})
        );
    }
}

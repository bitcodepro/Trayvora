//! The last 30 shortcut presses and what came of them (recording, recognition, OpenAI requests),
//! kept in `logs/activity.json`. Transcripts and answers are never stored, only their size.
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};
use tauri::Emitter;

pub(crate) const LIMIT: usize = 30;
/// The kind that starts a press; every later line until the next one belongs to it.
pub(crate) const PRESS_KIND: &str = "Shortcut";
/// Steps started without a shortcut (window buttons) cannot grow the file forever.
pub(crate) const MAX_LINES: usize = LIMIT * 12;
const FILE_LIMIT: u64 = 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ActivityEntry {
    /// Unix time in milliseconds.
    pub time: u64,
    pub kind: String,
    pub text: String,
}

pub(crate) struct ActivityLog {
    file: Option<PathBuf>,
    entries: Mutex<Vec<ActivityEntry>>,
}

static SHARED: OnceLock<ActivityLog> = OnceLock::new();
static NOTIFY: OnceLock<tauri::AppHandle> = OnceLock::new();

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|time| time.as_millis() as u64)
        .unwrap_or_default()
}

pub(crate) fn file(root: &Path) -> PathBuf {
    root.join("logs").join("activity.json")
}

/// Opens the app-wide log in the data folder. Later calls keep the first log.
pub(crate) fn start(root: &Path, app: tauri::AppHandle) {
    let _ = SHARED.set(ActivityLog::new(Some(file(root))));
    let _ = NOTIFY.set(app);
}

/// Adds a line to the app-wide log, if it is open.
pub(crate) fn add(kind: &str, text: impl Into<String>) {
    if let Some(log) = SHARED.get() {
        log.add(kind, text);
        if let Some(app) = NOTIFY.get() {
            let _ = app.emit("activity-log-changed", ());
        }
    }
}

impl ActivityLog {
    pub(crate) fn new(file: Option<PathBuf>) -> Self {
        let entries = file.as_deref().map(load).unwrap_or_default();
        Self {
            file,
            entries: Mutex::new(entries),
        }
    }

    fn guard(&self) -> std::sync::MutexGuard<'_, Vec<ActivityEntry>> {
        self.entries
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    /// Newest first.
    pub(crate) fn entries(&self) -> Vec<ActivityEntry> {
        self.guard().iter().rev().cloned().collect()
    }

    pub(crate) fn add(&self, kind: &str, text: impl Into<String>) {
        self.push(ActivityEntry {
            time: now_ms(),
            kind: kind.to_owned(),
            text: text.into(),
        });
    }

    pub(crate) fn push(&self, entry: ActivityEntry) {
        let mut entries = self.guard();
        entries.push(entry);
        trim(&mut entries);
        self.save(&entries);
    }

    pub(crate) fn clear(&self) {
        let mut entries = self.guard();
        entries.clear();
        self.save(&entries);
    }

    fn save(&self, entries: &[ActivityEntry]) {
        if let Some(file) = &self.file {
            if let Some(parent) = file.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let _ = crate::storage::write_json(file, &entries);
        }
    }
}

/// Keeps the last LIMIT presses with all their steps: everything before the oldest kept press is
/// dropped, so a result never loses the press that started it.
pub(crate) fn trim(entries: &mut Vec<ActivityEntry>) {
    let mut presses = 0;
    let mut oldest_kept = None;
    for index in (0..entries.len()).rev() {
        if entries[index].kind != PRESS_KIND {
            continue;
        }
        presses += 1;
        if presses <= LIMIT {
            oldest_kept = Some(index);
            continue;
        }
        if let Some(kept) = oldest_kept {
            entries.drain(..kept);
        }
        break;
    }
    if entries.len() <= MAX_LINES {
        return;
    }
    let start = entries.len() - MAX_LINES;
    // Cut on a press boundary when possible so the first kept line still starts a press.
    let cut = entries[start..]
        .iter()
        .position(|entry| entry.kind == PRESS_KIND)
        .map(|offset| start + offset)
        .unwrap_or(start);
    entries.drain(..cut);
}

/// A missing, unreadable or damaged file starts an empty log.
fn load(file: &Path) -> Vec<ActivityEntry> {
    let Ok(meta) = fs::metadata(file) else {
        return Vec::new();
    };
    if meta.len() > FILE_LIMIT {
        return Vec::new();
    }
    let mut entries: Vec<ActivityEntry> = fs::read(file)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    trim(&mut entries);
    entries
}

/// A readable name for a shortcut action.
pub(crate) fn describe(action: crate::hotkeys::Action) -> &'static str {
    use crate::hotkeys::Action;
    match action {
        Action::Dictate => "Dictate into the composer",
        Action::Anywhere => "Dictate anywhere",
        Action::DesktopDictation => "Dictate into Codex Desktop",
        Action::StopAudio => "Stop audio",
        Action::SystemAudio => "Computer sound",
        Action::AutoSend => "Record and send at once",
        Action::Review => "Record with preview",
        Action::SendReview => "Send preview",
        Action::Quick => "Quick question",
        Action::Deep => "Deep question",
    }
}

#[tauri::command]
pub(crate) fn activity_log_entries(
    window: tauri::WebviewWindow,
) -> Result<Vec<ActivityEntry>, String> {
    if window.label() != "main" {
        return Err("Open activity in the main window.".into());
    }
    Ok(SHARED.get().map(ActivityLog::entries).unwrap_or_default())
}

#[tauri::command]
pub(crate) fn clear_activity_log(window: tauri::WebviewWindow) -> Result<(), String> {
    if window.label() != "main" {
        return Err("Open activity in the main window.".into());
    }
    if let Some(log) = SHARED.get() {
        log.clear();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(kind: &str, text: &str) -> ActivityEntry {
        ActivityEntry {
            time: now_ms(),
            kind: kind.into(),
            text: text.into(),
        }
    }

    #[test]
    fn keeps_only_the_last_thirty_newest_first_and_survives_restart() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("logs").join("activity.json");
        let log = ActivityLog::new(Some(path.clone()));
        for index in 1..=35 {
            log.add(PRESS_KIND, format!("press {index}"));
        }
        let entries = log.entries();
        assert_eq!(entries.len(), LIMIT);
        assert_eq!(entries[0].text, "press 35");
        assert_eq!(entries.last().unwrap().text, "press 6");

        let reopened = ActivityLog::new(Some(path.clone()));
        assert_eq!(reopened.entries(), entries);
        reopened.clear();
        assert!(ActivityLog::new(Some(path)).entries().is_empty());
    }

    #[test]
    fn keeps_thirty_presses_with_all_their_steps() {
        let log = ActivityLog::new(None);
        for index in 1..=35 {
            log.add(PRESS_KIND, format!("press {index}"));
            log.add("Recording", format!("start {index}"));
            log.add("Recorded", format!("stop {index}"));
            log.add("OpenAI", format!("answer {index}"));
        }
        let entries = log.entries();
        assert_eq!(entries.len(), LIMIT * 4);
        assert_eq!(
            entries
                .iter()
                .filter(|entry| entry.kind == PRESS_KIND)
                .count(),
            LIMIT
        );
        assert_eq!(entries.last().unwrap().text, "press 6");
        assert_eq!(entries[0].text, "answer 35");
    }

    #[test]
    fn steps_without_a_press_are_capped_on_a_press_boundary() {
        let mut list = vec![entry("Recording", "window button")];
        for index in 0..5 {
            list.push(entry(PRESS_KIND, &format!("press {index}")));
            for _ in 0..MAX_LINES / 4 {
                list.push(entry("Recording", "step"));
            }
        }
        trim(&mut list);
        assert!(list.len() <= MAX_LINES);
        assert_eq!(list[0].kind, PRESS_KIND);
    }

    #[test]
    fn a_damaged_file_starts_empty() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("activity.json");
        fs::write(&path, "{ not json").unwrap();
        assert!(ActivityLog::new(Some(path)).entries().is_empty());
    }
}

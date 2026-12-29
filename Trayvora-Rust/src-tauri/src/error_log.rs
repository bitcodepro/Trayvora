//! Errors from anywhere in Trayvora, kept for seven days in `logs/errors.jsonl` in the data folder.
//! Only where it happened, the discussion or session it concerned and the error itself are stored,
//! never message text or keys.
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs,
    io::{BufRead, Write},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};
use tauri::Emitter;

pub(crate) const KEEP_FOR: u64 = 7 * 24 * 60 * 60 * 1000;
const PRUNE_EVERY: u64 = 60 * 60 * 1000;
const MAX_BYTES: u64 = 8 * 1024 * 1024;
const KEEP_WHEN_FULL: usize = 200;
const MAX_DETAILS: usize = 16_000;
const MAX_FIELD: usize = 2_000;

static GATE: Mutex<()> = Mutex::new(());
static PRUNED: Mutex<Option<HashMap<PathBuf, u64>>> = Mutex::new(None);
static NOTIFY: OnceLock<tauri::AppHandle> = OnceLock::new();

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ErrorEntry {
    /// Unix time in milliseconds.
    pub time: u64,
    #[serde(rename = "where")]
    pub place: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
    #[serde(rename = "type")]
    pub kind: String,
    pub message: String,
    #[serde(default)]
    pub details: String,
}

pub(crate) fn file(root: &Path) -> PathBuf {
    root.join("logs").join("errors.jsonl")
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|time| time.as_millis() as u64)
        .unwrap_or_default()
}

/// Sends `error-log-changed` to the interface after a write or a clear.
pub(crate) fn notify_with(app: tauri::AppHandle) {
    let _ = NOTIFY.set(app);
}

fn changed() {
    if let Some(app) = NOTIFY.get() {
        let _ = app.emit("error-log-changed", ());
    }
}

/// Replaces API keys, tokens and authorization values with `[redacted]`.
pub(crate) fn redact(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut index = 0;
    let token_char = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    let starts = |at: usize, prefix: &str| {
        let candidate: String = chars[at..].iter().take(prefix.len()).collect();
        candidate.eq_ignore_ascii_case(prefix)
    };
    while index < chars.len() {
        let boundary = index == 0 || !token_char(chars[index - 1]);
        if boundary {
            if let Some(prefix) = ["github_pat_", "github_pat-", "sk-", "sk_", "ghp_", "ghp-"]
                .into_iter()
                .find(|prefix| starts(index, prefix))
            {
                let mut end = index + prefix.len();
                while end < chars.len() && token_char(chars[end]) {
                    end += 1;
                }
                if end - index - prefix.len() >= 8 {
                    out.push_str("[redacted]");
                    index = end;
                    continue;
                }
            }
            if starts(index, "authorization") {
                let mut end = index + "authorization".len();
                while end < chars.len() && chars[end] == ' ' {
                    end += 1;
                }
                if end < chars.len() && matches!(chars[end], ':' | '=') {
                    end += 1;
                    while end < chars.len() && chars[end] == ' ' {
                        end += 1;
                    }
                    let scheme = ["bearer ", "basic "]
                        .into_iter()
                        .find(|scheme| starts(end, scheme));
                    if let Some(scheme) = scheme {
                        end += scheme.len();
                        while end < chars.len() && chars[end] == ' ' {
                            end += 1;
                        }
                        out.extend(&chars[index..end]);
                        while end < chars.len() && !chars[end].is_whitespace() {
                            end += 1;
                        }
                        out.push_str("[redacted]");
                        index = end;
                        continue;
                    }
                }
            }
        }
        out.push(chars[index]);
        index += 1;
    }
    out
}

fn clip(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_owned();
    }
    let mut clipped: String = text.chars().take(limit).collect();
    clipped.push_str("\n…");
    clipped
}

/// Records a failure. `message` is the error text the user saw; message text and keys must not be passed.
pub(crate) fn write(root: &Path, place: &str, context: Option<&str>, message: &str) {
    write_kind(root, place, context, "Error", message, "");
}

pub(crate) fn write_kind(
    root: &Path,
    place: &str,
    context: Option<&str>,
    kind: &str,
    message: &str,
    details: &str,
) {
    if message.trim().is_empty() {
        return;
    }
    let message = clip(&redact(message.trim()), MAX_FIELD);
    let entry = ErrorEntry {
        time: now_ms(),
        place: clip(place, 200),
        context: context
            .map(str::trim)
            .filter(|context| !context.is_empty())
            .map(|context| clip(&redact(context), MAX_FIELD)),
        kind: clip(kind, 100),
        details: clip(
            &redact(if details.is_empty() {
                &message
            } else {
                details
            }),
            MAX_DETAILS,
        ),
        message,
    };
    if append(root, &entry).is_ok() {
        changed();
    }
}

fn append(root: &Path, entry: &ErrorEntry) -> std::io::Result<()> {
    let _gate = GATE.lock().unwrap_or_else(|poison| poison.into_inner());
    let file = file(root);
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent)?;
    }
    if fs::metadata(&file).is_ok_and(|meta| meta.len() > MAX_BYTES) {
        let newest = read(&file).into_iter().take(KEEP_WHEN_FULL).collect();
        rewrite(&file, newest)?;
    }
    let now = now_ms();
    let due = {
        let mut pruned = PRUNED.lock().unwrap_or_else(|poison| poison.into_inner());
        let last = pruned
            .get_or_insert_with(HashMap::new)
            .entry(root.to_owned())
            .or_insert(0);
        now.saturating_sub(*last) > PRUNE_EVERY
    };
    if due {
        prune_locked(root, &file, now)?;
    }
    let mut line = serde_json::to_vec(entry).map_err(std::io::Error::other)?;
    line.push(b'\n');
    fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&file)?
        .write_all(&line)
}

/// Entries from the last seven days, newest first. Older ones are removed from the file.
pub(crate) fn entries(root: &Path) -> Vec<ErrorEntry> {
    let _gate = GATE.lock().unwrap_or_else(|poison| poison.into_inner());
    prune_locked(root, &file(root), now_ms()).unwrap_or_default()
}

/// Removes entries older than seven days (at startup and at most hourly while writing).
pub(crate) fn prune(root: &Path) {
    let _ = entries(root);
}

fn prune_locked(root: &Path, file: &Path, now: u64) -> std::io::Result<Vec<ErrorEntry>> {
    PRUNED
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .get_or_insert_with(HashMap::new)
        .insert(root.to_owned(), now);
    if !file.exists() {
        return Ok(Vec::new());
    }
    let all = read(file);
    let total = count_lines(file);
    let kept: Vec<ErrorEntry> = all
        .iter()
        .filter(|entry| now.saturating_sub(entry.time) <= KEEP_FOR && entry.time <= now + 60_000)
        .cloned()
        .collect();
    if kept.len() != total {
        rewrite(file, kept.clone())?;
    }
    Ok(kept)
}

fn count_lines(file: &Path) -> usize {
    fs::File::open(file)
        .map(|handle| {
            std::io::BufReader::new(handle)
                .lines()
                .map_while(Result::ok)
                .filter(|line| !line.trim().is_empty())
                .count()
        })
        .unwrap_or_default()
}

/// Newest first. A damaged line is skipped and the rest stays readable.
fn read(file: &Path) -> Vec<ErrorEntry> {
    let Ok(handle) = fs::File::open(file) else {
        return Vec::new();
    };
    let mut entries: Vec<ErrorEntry> = std::io::BufReader::new(handle)
        .lines()
        .map_while(Result::ok)
        .filter_map(|line| serde_json::from_str(&line).ok())
        .collect();
    entries.reverse();
    entries
}

fn rewrite(file: &Path, newest_first: Vec<ErrorEntry>) -> std::io::Result<()> {
    let mut bytes = Vec::new();
    for entry in newest_first.iter().rev() {
        bytes.extend(serde_json::to_vec(entry).map_err(std::io::Error::other)?);
        bytes.push(b'\n');
    }
    let temp = file.with_extension("jsonl.tmp");
    fs::write(&temp, bytes)?;
    fs::rename(&temp, file)
}

pub(crate) fn clear(root: &Path) {
    {
        let _gate = GATE.lock().unwrap_or_else(|poison| poison.into_inner());
        let _ = fs::remove_file(file(root));
    }
    changed();
}

fn utc(ms: u64) -> String {
    let seconds = ms / 1000;
    let (days, rest) = (seconds / 86_400, seconds % 86_400);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02} UTC",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

/// The entry as plain text, for a bug report.
pub(crate) fn format(entry: &ErrorEntry) -> String {
    let context = entry
        .context
        .as_deref()
        .filter(|context| !context.is_empty())
        .map(|context| format!(" · {context}"))
        .unwrap_or_default();
    format!(
        "{} · {}{context}\n{}: {}\n\n{}",
        utc(entry.time),
        entry.place,
        entry.kind,
        entry.message,
        entry.details
    )
}

/// Writes a panic to the error log, then runs the default hook.
pub(crate) fn install_panic_hook(root: PathBuf) {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let message = info
            .payload()
            .downcast_ref::<&str>()
            .map(|text| (*text).to_owned())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "Unknown panic".into());
        let location = info
            .location()
            .map(|place| format!("{}:{}", place.file(), place.line()))
            .unwrap_or_default();
        let thread = std::thread::current()
            .name()
            .unwrap_or("unnamed")
            .to_owned();
        let details = format!(
            "{message}\nat {location} (thread {thread})\n\n{}",
            std::backtrace::Backtrace::force_capture()
        );
        write_kind(&root, "Crash", None, "Panic", &message, &details);
        default(info);
    }));
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct View {
    #[serde(flatten)]
    entry: ErrorEntry,
    text: String,
}

#[tauri::command]
pub(crate) fn error_log_entries(
    window: tauri::WebviewWindow,
    engine: crate::AppState<'_>,
) -> Result<Vec<View>, String> {
    if window.label() != "main" {
        return Err("Open the error log in the main window.".into());
    }
    Ok(entries(&engine.data_root)
        .into_iter()
        .map(|entry| View {
            text: format(&entry),
            entry,
        })
        .collect())
}

#[tauri::command]
pub(crate) fn clear_error_log(
    window: tauri::WebviewWindow,
    engine: crate::AppState<'_>,
) -> Result<(), String> {
    if window.label() != "main" {
        return Err("Open the error log in the main window.".into());
    }
    clear(&engine.data_root);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_are_kept_seven_days_with_where_and_which_chat() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let path = file(root);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let old = ErrorEntry {
            time: now_ms() - 8 * 24 * 60 * 60 * 1000,
            place: "Old".into(),
            context: None,
            kind: "Error".into(),
            message: "old".into(),
            details: "old".into(),
        };
        fs::write(
            &path,
            format!(
                "{}\n{{ damaged line\n",
                serde_json::to_string(&old).unwrap()
            ),
        )
        .unwrap();

        write(
            root,
            "Sessions · Codex",
            Some("discussion \"Synthetic\""),
            "Codex App Server emitted an oversized JSON line.",
        );
        write(root, "Ignored", None, "   ");
        // Writing already removed the 8-day-old entry and the damaged line; the log was never opened.
        let raw = fs::read_to_string(&path).unwrap();
        assert!(!raw.contains("\"Old\""));
        assert!(!raw.contains("damaged"));

        let all = entries(root);
        assert_eq!(all.len(), 1);
        let entry = &all[0];
        assert_eq!(entry.place, "Sessions · Codex");
        assert!(entry.context.as_deref().unwrap().contains("Synthetic"));
        assert_eq!(entry.kind, "Error");
        assert!(format(entry).contains("oversized JSON line"));
        assert!(format(entry).contains("Sessions · Codex · discussion"));

        clear(root);
        assert!(entries(root).is_empty());
    }

    #[test]
    fn keys_and_tokens_are_redacted() {
        let folder = tempfile::tempdir().unwrap();
        write(
            folder.path(),
            "OpenAI",
            Some("key sk-proj-ABCDEFGH1234"),
            "HTTP 401 Authorization: Bearer abc.def.ghi for ghp_0123456789abcdef",
        );
        let raw = fs::read_to_string(file(folder.path())).unwrap();
        assert!(!raw.contains("sk-proj-ABCDEFGH1234"));
        assert!(!raw.contains("abc.def.ghi"));
        assert!(!raw.contains("ghp_0123456789abcdef"));
        assert!(raw.contains("Authorization: Bearer [redacted]"));
        assert_eq!(redact("task-list ok"), "task-list ok");
    }

    #[test]
    fn an_oversized_log_keeps_the_newest_entries() {
        let folder = tempfile::tempdir().unwrap();
        let path = file(folder.path());
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let entry = ErrorEntry {
            time: now_ms(),
            place: "Bulk".into(),
            context: None,
            kind: "Error".into(),
            message: "x".into(),
            details: "d".repeat(16_000),
        };
        let line = serde_json::to_string(&entry).unwrap() + "\n";
        fs::write(&path, line.repeat((MAX_BYTES as usize / line.len()) + 2)).unwrap();
        write(folder.path(), "Last", None, "newest");
        let all = entries(folder.path());
        assert_eq!(all.len(), KEEP_WHEN_FULL + 1);
        assert_eq!(all[0].place, "Last");
        assert!(fs::metadata(&path).unwrap().len() < MAX_BYTES);
    }

    #[test]
    fn utc_time_is_formatted() {
        assert_eq!(utc(0), "1970-01-01 00:00:00 UTC");
        assert_eq!(utc(1_765_400_000_000), "2025-12-10 20:53:20 UTC");
    }
}

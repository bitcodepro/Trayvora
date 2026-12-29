//! Where a new Codex Desktop chat without a project goes. Codex Desktop puts such chats in
//! `<workspaces>\yyyy-MM-dd\new-chat`, `new-chat-2`, …; Trayvora uses the same place so the
//! chat shows up in Codex next to the ones it created itself.
use std::{
    fs,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    time::SystemTime,
};

const RECENT_SESSIONS: usize = 60;

fn profile() -> Option<PathBuf> {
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

/// The workspaces folder Codex Desktop uses, found from the folders of its recent chats.
pub(crate) fn workspaces_root() -> Option<PathBuf> {
    profile()
        .and_then(|profile| from_sessions(&profile.join("sessions")))
        .or_else(|| {
            std::env::var_os("USERPROFILE")
                .filter(|home| !home.is_empty())
                .map(|home| {
                    PathBuf::from(home)
                        .join("Documents")
                        .join("Codex")
                        .join("workspaces")
                })
        })
}

fn is_day(name: &str) -> bool {
    let bytes = name.as_bytes();
    bytes.len() == 10
        && bytes.iter().enumerate().all(|(index, byte)| match index {
            4 | 7 => *byte == b'-',
            _ => byte.is_ascii_digit(),
        })
}

fn collect(folder: &Path, files: &mut Vec<(SystemTime, PathBuf)>, depth: usize) {
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if kind.is_dir() && depth < 6 {
            collect(&path, files, depth + 1);
        } else if kind.is_file() && path.extension().is_some_and(|ext| ext == "jsonl") {
            if let Ok(modified) = entry.metadata().and_then(|meta| meta.modified()) {
                files.push((modified, path));
            }
        }
    }
}

fn find_cwd(value: &serde_json::Value) -> Option<&str> {
    match value {
        serde_json::Value::Object(map) => map
            .get("cwd")
            .and_then(serde_json::Value::as_str)
            .or_else(|| map.values().find_map(find_cwd)),
        _ => None,
    }
}

/// `<root>` from the `cwd` of the newest recorded chat that lives in `<root>\yyyy-MM-dd\<name>`.
pub(crate) fn from_sessions(sessions: &Path) -> Option<PathBuf> {
    let mut files = Vec::new();
    collect(sessions, &mut files, 0);
    files.sort_by(|a, b| b.0.cmp(&a.0));
    for (_, file) in files.into_iter().take(RECENT_SESSIONS) {
        let Ok(handle) = fs::File::open(&file) else {
            continue;
        };
        let mut first = String::new();
        if BufReader::new(std::io::Read::take(handle, 1024 * 1024))
            .read_line(&mut first)
            .is_err()
        {
            continue;
        }
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&first) else {
            continue;
        };
        let Some(cwd) = find_cwd(&value).map(PathBuf::from) else {
            continue;
        };
        let day = cwd.parent();
        if cwd.is_absolute()
            && day
                .and_then(Path::file_name)
                .and_then(|name| name.to_str())
                .is_some_and(is_day)
        {
            if let Some(root) = day.and_then(Path::parent) {
                return Some(root.to_owned());
            }
        }
    }
    None
}

/// Creates the next free `<root>\<day>\new-chat[-N]` folder.
pub(crate) fn create_new(root: &Path, day: &str) -> std::io::Result<PathBuf> {
    let day = root.join(day);
    fs::create_dir_all(&day)?;
    for number in 1..10_000 {
        let folder = day.join(if number == 1 {
            "new-chat".to_owned()
        } else {
            format!("new-chat-{number}")
        });
        match fs::create_dir(&folder) {
            Ok(()) => return Ok(folder),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(std::io::Error::other(
        "No free new-chat folder is left for today.",
    ))
}

/// Today's local date as yyyy-MM-dd.
pub(crate) fn today() -> String {
    #[cfg(windows)]
    {
        let mut time = unsafe { std::mem::zeroed() };
        unsafe { windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut time) };
        let time: windows_sys::Win32::Foundation::SYSTEMTIME = time;
        format!("{:04}-{:02}-{:02}", time.wYear, time.wMonth, time.wDay)
    }
    #[cfg(not(windows))]
    {
        let days = crate::storage::now() / 86_400;
        let z = days as i64 + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = doy - (153 * mp + 2) / 5 + 1;
        let month = if mp < 10 { mp + 3 } else { mp - 9 };
        format!(
            "{:04}-{month:02}-{day:02}",
            yoe + era * 400 + i64::from(month <= 2)
        )
    }
}

/// A fresh folder for a new Codex Desktop chat, where Codex Desktop itself would put it.
pub(crate) fn new_chat_folder() -> Result<PathBuf, String> {
    let root = workspaces_root().ok_or("Could not find the Codex workspaces folder.")?;
    create_new(&root, &today()).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_chats_go_where_codex_desktop_puts_its_chats() {
        let root = tempfile::tempdir().unwrap();
        let sessions = root.path().join("sessions").join("2026").join("11");
        fs::create_dir_all(&sessions).unwrap();
        let workspaces = root.path().join("CodexData").join("workspaces");
        let line = serde_json::json!({
            "type": "session_meta",
            "payload": {"cwd": workspaces.join("2026-11-14").join("new-chat-5")}
        });
        fs::write(sessions.join("a.jsonl"), format!("{line}\n")).unwrap();
        fs::write(
            sessions.join("b.jsonl"),
            "{\"type\":\"session_meta\",\"payload\":{\"cwd\":\"relative\\\\2026-11-14\\\\x\"}}\n",
        )
        .unwrap();
        assert_eq!(
            from_sessions(&root.path().join("sessions")).as_deref(),
            Some(workspaces.as_path())
        );
        assert_eq!(from_sessions(&root.path().join("missing")), None);

        let target = root.path().join("workspaces");
        assert_eq!(
            create_new(&target, "2026-11-16").unwrap(),
            target.join("2026-11-16").join("new-chat")
        );
        assert_eq!(
            create_new(&target, "2026-11-16").unwrap(),
            target.join("2026-11-16").join("new-chat-2")
        );
    }

    #[test]
    fn today_is_a_date() {
        assert!(is_day(&today()));
        assert!(!is_day("2026-1-161"));
    }
}

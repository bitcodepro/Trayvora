use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fs::{self, File},
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeChat {
    pub id: String,
    pub title: String,
    pub workspace: PathBuf,
    pub updated_at: u64,
}

pub fn profile(configured: Option<&Path>) -> Result<PathBuf, String> {
    if let Some(path) = configured.filter(|path| !path.as_os_str().is_empty()) {
        return absolute_profile(path.to_owned());
    }
    if let Some(path) = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|path| !path.is_empty()) {
        return absolute_profile(path.into());
    }
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(|home| PathBuf::from(home).join(".claude"))
        .ok_or_else(|| {
            "Could not locate the Claude profile. Choose a profile directory.".to_owned()
        })
        .and_then(absolute_profile)
}

pub fn find(profile: &Path) -> Result<Vec<ClaudeChat>, String> {
    if !profile.is_absolute() {
        return Err("Choose an absolute Claude profile directory.".into());
    }
    let projects = profile.join("projects");
    if !projects.try_exists().map_err(|e| e.to_string())? {
        return Ok(Vec::new());
    }
    let base = fs::canonicalize(profile).map_err(|e| e.to_string())?;
    let projects = fs::canonicalize(projects).map_err(|e| e.to_string())?;
    if !projects.starts_with(&base) {
        return Err("Claude projects directory escapes the selected profile.".into());
    }
    let mut chats = Vec::new();
    for (index, directory) in fs::read_dir(&projects)
        .map_err(|e| e.to_string())?
        .flatten()
        .enumerate()
    {
        if index >= 10_000 {
            return Err(
                "Claude profile contains too many project entries to search reliably.".into(),
            );
        }
        let Ok(project) = fs::canonicalize(directory.path()) else {
            continue;
        };
        if project.parent() != Some(projects.as_path())
            || project.file_name() != directory.path().file_name()
            || !project.is_dir()
        {
            continue;
        }
        let Ok(files) = fs::read_dir(&project) else {
            continue;
        };
        for (index, file) in files.flatten().enumerate() {
            if index >= 10_000 {
                return Err("Claude project contains too many entries to search reliably.".into());
            }
            let path = file.path();
            if path.extension().and_then(|part| part.to_str()) != Some("jsonl") {
                continue;
            }
            let Some(id) = path
                .file_stem()
                .and_then(|part| part.to_str())
                .and_then(|id| Uuid::parse_str(id).ok())
            else {
                continue;
            };
            let Ok(canonical) = fs::canonicalize(&path) else {
                continue;
            };
            if canonical.parent() != Some(project.as_path())
                || canonical.file_name() != path.file_name()
                || !canonical.is_file()
            {
                continue;
            }
            if let Ok(Some(chat)) = read_chat(&canonical, id) {
                chats.push(chat);
            }
            if chats.len() >= 10_000 {
                return Err("Claude profile contains too many sessions to search reliably.".into());
            }
        }
        if chats.len() >= 10_000 {
            return Err("Claude profile contains too many sessions to search reliably.".into());
        }
    }
    chats.sort_by(|a, b| {
        b.updated_at
            .cmp(&a.updated_at)
            .then_with(|| a.id.cmp(&b.id))
    });
    Ok(chats)
}

pub fn lookup(profile: &Path, id: &str) -> Result<ClaudeChat, String> {
    let id = Uuid::parse_str(id)
        .map_err(|_| "Invalid Claude session ID.")?
        .to_string();
    let mut matches = find(profile)?.into_iter().filter(|chat| chat.id == id);
    let chat = matches
        .next()
        .ok_or("Claude session was not found in the selected profile.")?;
    if matches.next().is_some() {
        return Err("Claude session ID is ambiguous in the selected profile.".into());
    }
    Ok(chat)
}

#[derive(Default)]
struct Metadata {
    workspace: Option<PathBuf>,
    title: Option<String>,
    custom: Option<String>,
    mismatched: bool,
}
impl Metadata {
    fn accept(&mut self, value: Value, id: Uuid) {
        if value.get("isMeta").and_then(Value::as_bool) == Some(true)
            || value.get("isSidechain").and_then(Value::as_bool) == Some(true)
            || !value.get("parent_tool_use_id").is_none_or(Value::is_null)
        {
            return;
        }
        if let Some(found) = value.get("sessionId").and_then(Value::as_str) {
            if Uuid::parse_str(found).ok().is_some_and(|found| found != id) {
                self.mismatched = true;
                return;
            }
        }
        if self.workspace.is_none() {
            if let Some(cwd) = value.get("cwd").and_then(Value::as_str) {
                let cwd = Path::new(cwd);
                if cwd.is_absolute() {
                    if let Ok(path) = fs::canonicalize(cwd) {
                        if path.is_dir() {
                            self.workspace = Some(path);
                        }
                    }
                }
            }
        }
        let kind = value.get("type").and_then(Value::as_str).unwrap_or("");
        if kind == "custom-title" {
            if let Some(title) = value
                .get("customTitle")
                .and_then(Value::as_str)
                .and_then(clean_title)
            {
                self.custom = Some(title);
            }
        }
        if kind == "title" {
            if let Some(title) = value
                .get("title")
                .and_then(Value::as_str)
                .and_then(clean_title)
            {
                self.title = Some(title);
            }
        }
        if self.title.is_none()
            && kind == "user"
            && value.get("isMeta").and_then(Value::as_bool) != Some(true)
            && value.get("isSidechain").and_then(Value::as_bool) != Some(true)
        {
            if let Some(content) = value.pointer("/message/content") {
                let text = content.as_str().or_else(|| {
                    content.as_array()?.iter().find_map(|block| {
                        (block.get("type")?.as_str()? == "text")
                            .then(|| block.get("text")?.as_str())
                            .flatten()
                    })
                });
                self.title = text
                    .filter(|text| {
                        !text.trim().starts_with('<') && !text.trim().starts_with("Caveat:")
                    })
                    .and_then(clean_title);
            }
        }
    }
}

fn clean_title(text: &str) -> Option<String> {
    let title: String = text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(110)
        .collect();
    (!title.is_empty()).then_some(title)
}

fn scan(
    reader: &mut impl BufRead,
    metadata: &mut Metadata,
    id: Uuid,
    max_records: usize,
) -> std::io::Result<()> {
    const LINE_LIMIT: usize = 256 * 1024;
    for _ in 0..max_records {
        let mut line = Vec::new();
        let mut oversized = false;
        loop {
            let available = reader.fill_buf()?;
            if available.is_empty() {
                if !line.is_empty() && !oversized {
                    if let Ok(value) = serde_json::from_slice(&line) {
                        metadata.accept(value, id);
                    }
                }
                return Ok(());
            }
            let end = available.iter().position(|byte| *byte == b'\n');
            let count = end.map_or(available.len(), |end| end + 1);
            if !oversized && line.len() + count <= LINE_LIMIT {
                line.extend_from_slice(&available[..count]);
            } else {
                oversized = true;
                line.clear();
            }
            reader.consume(count);
            if end.is_some() {
                break;
            }
        }
        if !oversized {
            if let Ok(value) = serde_json::from_slice(&line) {
                metadata.accept(value, id);
            }
        }
    }
    Ok(())
}

fn read_chat(path: &Path, id: Uuid) -> Result<Option<ClaudeChat>, String> {
    const HEAD: u64 = 2 * 1024 * 1024;
    const TAIL: u64 = 2 * 1024 * 1024;
    let mut file = File::open(path).map_err(|e| e.to_string())?;
    let info = file.metadata().map_err(|e| e.to_string())?;
    let mut metadata = Metadata::default();
    scan(
        &mut BufReader::new((&mut file).take(HEAD)),
        &mut metadata,
        id,
        if info.len() <= HEAD { usize::MAX } else { 64 },
    )
    .map_err(|e| e.to_string())?;
    if info.len() > HEAD {
        file.seek(SeekFrom::End(-(TAIL as i64)))
            .map_err(|e| e.to_string())?;
        let mut tail = BufReader::new(file.take(TAIL));
        // Discard a partial leading record without allocating the entire line.
        loop {
            let available = tail.fill_buf().map_err(|e| e.to_string())?;
            if available.is_empty() {
                break;
            }
            let newline = available.iter().position(|byte| *byte == b'\n');
            let count = newline.map_or(available.len(), |end| end + 1);
            tail.consume(count);
            if newline.is_some() {
                break;
            }
        }
        scan(&mut tail, &mut metadata, id, usize::MAX).map_err(|e| e.to_string())?;
    }
    if metadata.mismatched {
        return Ok(None);
    }
    let Some(workspace) = metadata.workspace else {
        return Ok(None);
    };
    let title = metadata.custom.or(metadata.title).unwrap_or_else(|| {
        format!(
            "{} · {}",
            workspace.file_name().unwrap_or_default().to_string_lossy(),
            &id.to_string()[..8]
        )
    });
    Ok(Some(ClaudeChat {
        id: id.to_string(),
        title,
        workspace,
        updated_at: info
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |time| time.as_secs()),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn fixture(root: &Path, project: &str, id: Uuid, workspace: &Path) -> PathBuf {
        let directory = root.join("projects").join(project);
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join(format!("{id}.jsonl"));
        fs::write(
            &path,
            format!(
                "broken JSON\n{}\n{}\n{{partial",
                json!({"cwd":workspace,"type":"user","message":{"content":"Привет Claude"}}),
                json!({"type":"custom-title","customTitle":"Новый чат 🦀"})
            ),
        )
        .unwrap();
        path
    }
    #[test]
    fn discovers_utf8_and_ignores_broken_metadata() {
        let temp = tempfile::tempdir().unwrap();
        let id = Uuid::new_v4();
        let path = fixture(temp.path(), "project", id, temp.path());
        let mut file = fs::OpenOptions::new().append(true).open(path).unwrap();
        use std::io::Write;
        writeln!(
            file,
            "\n{}",
            json!({"type":"title","title":"Ordinary later title"})
        )
        .unwrap();
        writeln!(
            file,
            "{}",
            json!({"type":"custom-title","customTitle":"Final custom"})
        )
        .unwrap();
        let chat = lookup(temp.path(), &id.to_string()).unwrap();
        assert_eq!(chat.title, "Final custom");
        assert_eq!(chat.workspace, fs::canonicalize(temp.path()).unwrap());
        fs::write(temp.path().join("projects/project/not-an-id.jsonl"), "{}").unwrap();
        assert_eq!(find(temp.path()).unwrap().len(), 1);
    }
    #[test]
    fn duplicate_ids_are_ambiguous_and_missing_workspaces_are_skipped() {
        let temp = tempfile::tempdir().unwrap();
        let id = Uuid::new_v4();
        fixture(temp.path(), "one", id, temp.path());
        fixture(temp.path(), "two", id, temp.path());
        assert!(lookup(temp.path(), &id.to_string())
            .unwrap_err()
            .contains("ambiguous"));
        fixture(
            temp.path(),
            "missing",
            Uuid::new_v4(),
            &temp.path().join("missing"),
        );
        assert_eq!(find(temp.path()).unwrap().len(), 2);
        assert!(lookup(temp.path(), "../outside").is_err());
    }
    #[test]
    fn oversized_line_does_not_hide_later_records() {
        let temp = tempfile::tempdir().unwrap();
        let id = Uuid::new_v4();
        let path = fixture(temp.path(), "one", id, temp.path());
        let mut file = fs::OpenOptions::new().append(true).open(path).unwrap();
        use std::io::Write;
        writeln!(file, "\n{}", "x".repeat(300_000)).unwrap();
        writeln!(
            file,
            "{}",
            json!({"type":"custom-title","customTitle":"After large record"})
        )
        .unwrap();
        assert_eq!(
            lookup(temp.path(), &id.to_string()).unwrap().title,
            "After large record"
        );
    }
}

fn absolute_profile(path: PathBuf) -> Result<PathBuf, String> {
    if !path.is_absolute() {
        return Err("Choose an absolute Claude profile directory.".into());
    }
    Ok(path)
}

#[cfg(test)]
mod root_metadata_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn sidechain_and_meta_workspaces_do_not_override_main_workspace() {
        let temp = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let id = Uuid::new_v4();
        let mut metadata = Metadata::default();
        metadata.accept(json!({"isSidechain":true,"cwd":other.path(),"type":"user","message":{"content":"Sidechain"}}), id);
        metadata.accept(json!({"isMeta":true,"cwd":other.path(),"type":"user","message":{"content":"Metadata"}}), id);
        metadata.accept(
            json!({"cwd":temp.path(),"type":"user","message":{"content":"Main task"}}),
            id,
        );
        assert_eq!(
            metadata.workspace.unwrap(),
            fs::canonicalize(temp.path()).unwrap()
        );
        assert_eq!(metadata.title.as_deref(), Some("Main task"));
        assert!(profile(Some(Path::new("relative/profile"))).is_err());
        assert!(find(Path::new("relative/profile")).is_err());
    }
    #[cfg(unix)]
    #[test]
    fn mismatched_uuid_symlink_alias_is_skipped() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("projects/main");
        fs::create_dir_all(&project).unwrap();
        let original = Uuid::new_v4();
        let alias = Uuid::new_v4();
        let target = project.join(format!("{original}.jsonl"));
        fs::write(
            &target,
            format!(
                "{}\n",
                json!({"cwd":temp.path(),"type":"user","message":{"content":"Main"}})
            ),
        )
        .unwrap();
        std::os::unix::fs::symlink(&target, project.join(format!("{alias}.jsonl"))).unwrap();
        assert_eq!(find(temp.path()).unwrap().len(), 1);
        assert!(lookup(temp.path(), &alias.to_string()).is_err());
    }
}

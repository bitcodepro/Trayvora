//! Read-only catalog of an explicitly selected legacy discussion directory.
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};
use uuid::Uuid;
const MAX_FILES: usize = 10_000;
const MAX_CHAT: u64 = 32 * 1024 * 1024;
const MAX_LAYOUT: u64 = 2 * 1024 * 1024;
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Catalog {
    pub root: PathBuf,
    pub chats: BTreeMap<String, LegacyChat>,
    pub folders: BTreeMap<String, LegacyFolder>,
    pub rooms: BTreeMap<String, String>,
    pub diagnostics: Vec<String>,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacyChat {
    pub id: String,
    pub path: PathBuf,
    pub recovery: bool,
    pub bytes: u64,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacyFolder {
    pub name: String,
    pub parent: Option<String>,
    pub collapsed: bool,
}
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
struct Layout {
    folders: BTreeMap<String, serde_json::Value>,
    rooms: BTreeMap<String, serde_json::Value>,
}
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
struct Folder {
    name: String,
    parent: String,
    collapsed: bool,
}
fn id(value: &str) -> Option<String> {
    Uuid::parse_str(value)
        .ok()
        .filter(|v| !v.is_nil())
        .map(|v| v.to_string())
}
pub(crate) fn reparse(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}
pub(crate) fn safe_root(root: &Path) -> Result<PathBuf, String> {
    if !root.is_absolute() {
        return Err("Choose an absolute legacy discussions directory.".into());
    }
    for ancestor in root.ancestors() {
        let metadata = fs::symlink_metadata(ancestor)
            .map_err(|e| format!("Cannot inspect legacy source: {e}"))?;
        if reparse(&metadata) {
            return Err("Legacy source cannot contain symlinks or reparse directories.".into());
        }
    }
    let root = fs::canonicalize(root).map_err(|e| e.to_string())?;
    if !root.is_dir() {
        return Err("Legacy source is not a directory.".into());
    }
    Ok(root)
}
pub(crate) fn bounded_json(path: &Path, limit: u64) -> Result<serde_json::Value, String> {
    use std::io::Read;
    let metadata = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if reparse(&metadata) || !metadata.is_file() {
        return Err("Source is not a plain file.".into());
    }
    if metadata.len() > limit {
        return Err("Source exceeds its size limit.".into());
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .map_err(|e| e.to_string())?
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > limit {
        return Err("Source grew past its size limit.".into());
    }
    serde_json::from_slice(&bytes).map_err(|e| format!("Invalid JSON: {e}"))
}
/// Never writes, follows attachments, resumes an agent, or scans outside the chosen root.
/// Each selected chat still needs revalidation when a later transaction reads it.
pub fn catalog(root: &Path) -> Result<Catalog, String> {
    let root = safe_root(root)?;
    let mut result = Catalog {
        root: root.clone(),
        chats: BTreeMap::new(),
        folders: BTreeMap::new(),
        rooms: BTreeMap::new(),
        diagnostics: vec![],
    };
    let mut candidates = BTreeMap::<String, (Option<PathBuf>, Option<PathBuf>)>::new();
    let mut count = 0;
    let mut total_bytes = 0u64;
    for entry in fs::read_dir(&root).map_err(|e| e.to_string())? {
        count += 1;
        if count > MAX_FILES {
            return Err("Legacy source has too many directory entries.".into());
        }
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        let Some(ext) = path.extension().and_then(|v| v.to_str()) else {
            continue;
        };
        if !ext.eq_ignore_ascii_case("json") && !ext.eq_ignore_ascii_case("recovery") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|v| v.to_str()) else {
            continue;
        };
        // Legacy enumerates only exact N-format GUID filenames.
        if stem.len() != 32 || !stem.bytes().all(|v| v.is_ascii_hexdigit()) {
            continue;
        }
        let Some(id) = id(stem) else {
            continue;
        };
        let pair = candidates.entry(id).or_default();
        let target = if ext.eq_ignore_ascii_case("recovery") {
            &mut pair.1
        } else {
            &mut pair.0
        };
        if target.is_some() {
            return Err("Duplicate legacy UUID filenames with differing case.".into());
        }
        *target = Some(path);
    }
    for (chat_id, (primary, recovery)) in candidates {
        let recovering = recovery.is_some();
        let path = recovery.or(primary).unwrap();
        // A broken recovery is reported; never silently substitute an older primary.
        total_bytes = total_bytes.saturating_add(
            fs::symlink_metadata(&path)
                .map_err(|e| e.to_string())?
                .len(),
        );
        if total_bytes > 256 * 1024 * 1024 {
            return Err("Legacy catalog exceeds its 256 MB total read limit.".into());
        }
        let parsed = bounded_json(&path, MAX_CHAT).and_then(|value| {
            if value
                .get("Id")
                .and_then(|v| v.as_str())
                .and_then(id)
                .as_deref()
                != Some(chat_id.as_str())
                || !value.get("Messages").is_some_and(|v| v.is_array())
            {
                return Err("Discussion ID/messages do not match its filename.".into());
            }
            Ok(value)
        });
        match parsed {
            Ok(_) => {
                let bytes = fs::metadata(&path).map_err(|e| e.to_string())?.len();
                result.chats.insert(
                    chat_id.clone(),
                    LegacyChat {
                        id: chat_id,
                        path,
                        recovery: recovering,
                        bytes,
                    },
                );
            }
            Err(error) => result
                .diagnostics
                .push(format!("Skipped discussion {chat_id}: {error}")),
        }
    }
    let layout_path = root.join("folders.json");
    if layout_path.try_exists().map_err(|e| e.to_string())? {
        let value = bounded_json(&layout_path, MAX_LAYOUT)?;
        let layout: Layout =
            serde_json::from_value(value).map_err(|e| format!("Invalid legacy folders: {e}"))?;
        if layout.folders.len() + layout.rooms.len() > MAX_FILES {
            return Err("Legacy organizer exceeds its entry limit.".into());
        }
        let mut pending = BTreeMap::new();
        for (old, value) in layout.folders {
            let Some(folder_id) = id(&old) else {
                result
                    .diagnostics
                    .push("Skipped folder with invalid ID.".into());
                continue;
            };
            let Ok(folder) = serde_json::from_value::<Folder>(value) else {
                result
                    .diagnostics
                    .push(format!("Skipped invalid folder {folder_id}."));
                continue;
            };
            let name = folder.name.trim();
            if name.is_empty() || name.chars().count() > 200 || name.chars().any(char::is_control) {
                result
                    .diagnostics
                    .push(format!("Skipped invalid folder name {folder_id}."));
                continue;
            }
            let parent = if folder.parent.is_empty()
                || Uuid::parse_str(&folder.parent).is_ok_and(|p| p.is_nil())
            {
                None
            } else {
                match id(&folder.parent) {
                    Some(id) => Some(id),
                    None => {
                        result
                            .diagnostics
                            .push(format!("Skipped invalid parent for {folder_id}."));
                        continue;
                    }
                }
            };
            if pending
                .insert(
                    folder_id.clone(),
                    LegacyFolder {
                        name: name.into(),
                        parent,
                        collapsed: folder.collapsed,
                    },
                )
                .is_some()
            {
                return Err("Duplicate normalized legacy folder ID.".into());
            }
        }
        loop {
            let ready: Vec<_> = pending
                .iter()
                .filter(|(_, v)| {
                    v.parent
                        .as_ref()
                        .is_none_or(|p| result.folders.contains_key(p))
                })
                .map(|(k, _)| k.clone())
                .collect();
            if ready.is_empty() {
                break;
            }
            for key in ready {
                result
                    .folders
                    .insert(key.clone(), pending.remove(&key).unwrap());
            }
        }
        for key in pending.keys() {
            result
                .diagnostics
                .push(format!("Skipped cyclic or orphan folder {key}."));
        }
        let mut seen = BTreeSet::new();
        for (old, parent) in layout.rooms {
            let room = id(&old);
            let folder = parent.as_str().and_then(id);
            if let (Some(room), Some(folder)) = (room, folder) {
                if !seen.insert(room.clone()) {
                    return Err("Duplicate normalized legacy room mapping.".into());
                }
                if result.chats.contains_key(&room) && result.folders.contains_key(&folder) {
                    result.rooms.insert(room, folder);
                } else {
                    result
                        .diagnostics
                        .push(format!("Skipped orphan room mapping {room}."));
                }
            }
        }
    }
    Ok(result)
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn chat(root: &Path, id: Uuid, ext: &str, text: &str) {
        fs::write(
            root.join(format!("{}.{ext}", id.simple())),
            json!({"Id":id.to_string(),"Messages":[],"Title":text}).to_string(),
        )
        .unwrap();
    }
    #[test]
    fn recovery_wins_and_nested_layout_is_preserved() {
        let root = tempfile::tempdir().unwrap();
        let room = Uuid::new_v4();
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        chat(root.path(), room, "json", "old");
        chat(root.path(), room, "recovery", "new");
        fs::write(root.path().join("folders.json"),json!({"Folders":{a.to_string():{"Name":"Root","Parent":Uuid::nil().to_string(),"Collapsed":true},b.to_string():{"Name":"Child","Parent":a.to_string()}},"Rooms":{room.to_string():b.to_string()}}).to_string()).unwrap();
        let c = catalog(root.path()).unwrap();
        assert!(c.chats[&room.to_string()].recovery);
        assert!(c.folders[&a.to_string()].collapsed);
        assert_eq!(
            c.folders[&b.to_string()].parent.as_deref(),
            Some(a.to_string().as_str())
        );
        assert_eq!(c.rooms[&room.to_string()], b.to_string());
    }
    #[test]
    fn corrupt_recovery_does_not_fall_back() {
        let root = tempfile::tempdir().unwrap();
        let room = Uuid::new_v4();
        chat(root.path(), room, "json", "old");
        fs::write(
            root.path().join(format!("{}.recovery", room.simple())),
            "broken",
        )
        .unwrap();
        let c = catalog(root.path()).unwrap();
        assert!(c.chats.is_empty());
        assert_eq!(c.diagnostics.len(), 1);
    }
    #[test]
    fn cycles_orphans_and_bad_ids_are_ignored() {
        let root = tempfile::tempdir().unwrap();
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        fs::write(root.path().join("folders.json"),json!({"Folders":{a.to_string():{"Name":"A","Parent":b.to_string()},b.to_string():{"Name":"B","Parent":a.to_string()},"invalid":{"Name":"Bad"}},"Rooms":{}}).to_string()).unwrap();
        let c = catalog(root.path()).unwrap();
        assert!(c.folders.is_empty());
        assert_eq!(c.diagnostics.len(), 3);
    }
    #[test]
    fn mismatched_identity_is_not_imported() {
        let root = tempfile::tempdir().unwrap();
        fs::write(
            root.path()
                .join(format!("{}.json", Uuid::new_v4().simple())),
            json!({"Id":Uuid::new_v4().to_string(),"Messages":[]}).to_string(),
        )
        .unwrap();
        assert!(catalog(root.path()).unwrap().chats.is_empty());
        assert!(catalog(Path::new("relative")).is_err());
    }
}

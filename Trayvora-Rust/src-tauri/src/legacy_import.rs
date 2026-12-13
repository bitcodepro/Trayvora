//! Explicit organizer migration coordinator. All copying and layout mutation are delegated.
use crate::{discussion_folders::Folder, legacy_catalog};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::Mutex,
};
use uuid::Uuid;
const JOURNAL_LIMIT: u64 = 8 * 1024 * 1024;
static TRANSACTION: Mutex<()> = Mutex::new(());
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetState {
    Absent,
    Owned,
    Deleted,
    Conflict,
}
pub trait Backend {
    /// Ownership is a persisted receipt token, not merely a matching target UUID.
    fn target_state(&mut self, id: &str, token: &str) -> Result<TargetState, String>;
    /// Create-only. Revalidate source UUID-N basename against inner Id immediately before copying;
    /// Revalidate local files and persist the receipt. Return any non-fatal import notices.
    fn import_new(&mut self, source: &Path, id: &str, token: &str) -> Result<Vec<String>, String>;
    /// Idempotent merge under organizer lock. Preserve any existing user's moved/renamed entries.
    fn apply_layout(&mut self, placement: &Placement) -> Result<(), String>;
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Placement {
    pub root_id: String,
    pub folders: BTreeMap<String, Folder>,
    pub rooms: BTreeMap<String, String>,
}
#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub imported: Vec<String>,
    pub already_imported: Vec<String>,
    pub deleted: Vec<String>,
    pub diagnostics: Vec<String>,
    pub root_id: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RoomReceipt {
    target: String,
    token: String,
    saved: bool,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Journal {
    version: u32,
    source: PathBuf,
    root_id: String,
    folders: BTreeMap<String, String>,
    rooms: BTreeMap<String, RoomReceipt>,
    layout_saved: bool,
    planned_folders: BTreeMap<String, Folder>,
    planned_rooms: BTreeMap<String, String>,
}
pub struct LegacyImport {
    directory: PathBuf,
}
fn uuid(s: &str) -> bool {
    Uuid::parse_str(s).is_ok_and(|v| !v.is_nil())
}
fn reparse(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}
fn safe_directory(path: &Path) -> Result<(), String> {
    if !path.is_absolute() {
        return Err("Import receipts require an absolute app-local directory.".into());
    }
    for p in path.ancestors() {
        match fs::symlink_metadata(p) {
            Ok(m) if reparse(&m) => {
                return Err("Import receipts cannot use reparse directories.".into())
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(())
}
fn read_journal(path: &Path) -> Result<Journal, String> {
    let meta = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if reparse(&meta) || !meta.is_file() || meta.len() > JOURNAL_LIMIT {
        return Err("Invalid import receipt file.".into());
    }
    let mut bytes = vec![];
    fs::File::open(path)
        .map_err(|e| e.to_string())?
        .take(JOURNAL_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > JOURNAL_LIMIT {
        return Err("Import receipt exceeds its size limit.".into());
    }
    let journal: Journal =
        serde_json::from_slice(&bytes).map_err(|e| format!("Invalid import receipt: {e}"))?;
    if journal.version != 1
        || !uuid(&journal.root_id)
        || journal.folders.len() + journal.rooms.len() > 20_000
        || journal.folders.iter().any(|(a, b)| !uuid(a) || !uuid(b))
        || journal
            .rooms
            .iter()
            .any(|(a, b)| !uuid(a) || !uuid(&b.target) || !uuid(&b.token))
    {
        return Err("Invalid import receipt identities.".into());
    }
    let mut targets = std::collections::BTreeSet::new();
    targets.insert(journal.root_id.clone());
    if journal
        .folders
        .values()
        .chain(journal.rooms.values().map(|r| &r.target))
        .any(|id| !targets.insert(id.clone()))
    {
        return Err("Import receipt target IDs collide.".into());
    }
    let folder_ids: std::collections::BTreeSet<_> = journal
        .folders
        .values()
        .cloned()
        .chain(Some(journal.root_id.clone()))
        .collect();
    if journal.planned_folders.iter().any(|(key, f)| {
        !folder_ids.contains(key)
            || key == &journal.root_id
            || f.name.trim().is_empty()
            || f.name.chars().count() > 200
            || f.name.chars().any(char::is_control)
            || f.parent.as_ref().is_none_or(|p| !folder_ids.contains(p))
    }) || journal
        .planned_rooms
        .iter()
        .any(|(old, parent)| !journal.rooms.contains_key(old) || !folder_ids.contains(parent))
    {
        return Err("Invalid planned organizer placement.".into());
    }
    for key in journal.planned_folders.keys() {
        let mut seen = std::collections::BTreeSet::new();
        let mut next = Some(key.as_str());
        while let Some(id) = next {
            if !seen.insert(id) {
                return Err("Cyclic import folder receipt.".into());
            }
            next = journal
                .planned_folders
                .get(id)
                .and_then(|f| f.parent.as_deref());
        }
    }
    Ok(journal)
}
fn save_journal(path: &Path, journal: &Journal) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(journal).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > JOURNAL_LIMIT {
        return Err("Import receipt exceeds its size limit.".into());
    }
    let tmp = path.with_extension(format!("{}.tmp", Uuid::new_v4()));
    let result = (|| {
        let mut f = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&tmp)
            .map_err(|e| e.to_string())?;
        f.write_all(&bytes).map_err(|e| e.to_string())?;
        f.sync_all().map_err(|e| e.to_string())?;
        drop(f);
        fs::rename(&tmp, path).map_err(|e| e.to_string())
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}
impl LegacyImport {
    /// `app_data_root` is supplied by Rust application state, never an arbitrary IPC target.
    pub fn new(app_data_root: &Path) -> Result<Self, String> {
        let directory = app_data_root.join("legacy-imports");
        safe_directory(&directory)?;
        fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
        Ok(Self { directory })
    }
    pub fn run(&self, source: &Path, backend: &mut impl Backend) -> Result<Report, String> {
        let _guard = TRANSACTION
            .lock()
            .map_err(|_| "Import transaction unavailable.")?;
        safe_directory(&self.directory)?;
        let catalog = legacy_catalog::catalog(source)?;
        let mut existing = None;
        let mut count = 0;
        for entry in fs::read_dir(&self.directory).map_err(|e| e.to_string())? {
            count += 1;
            if count > 256 {
                return Err("Too many import receipt files.".into());
            }
            let path = entry.map_err(|e| e.to_string())?.path();
            if path.extension().and_then(|s| s.to_str()) != Some("json") {
                continue;
            }
            let journal = read_journal(&path)?;
            if journal.source == catalog.root {
                if existing.is_some() {
                    return Err("Duplicate source import receipts require repair.".into());
                }
                existing = Some((path, journal));
            }
        }
        let (path, mut journal) = existing.unwrap_or_else(|| {
            (
                self.directory.join(format!("{}.json", Uuid::new_v4())),
                Journal {
                    version: 1,
                    source: catalog.root.clone(),
                    root_id: Uuid::new_v4().to_string(),
                    folders: BTreeMap::new(),
                    rooms: BTreeMap::new(),
                    layout_saved: false,
                    planned_folders: BTreeMap::new(),
                    planned_rooms: BTreeMap::new(),
                },
            )
        });
        let mut changed = false;
        for id in catalog.folders.keys() {
            if !journal.folders.contains_key(id) {
                journal
                    .folders
                    .insert(id.clone(), Uuid::new_v4().to_string());
                changed = true;
            }
        }
        for id in catalog.chats.keys() {
            if !journal.rooms.contains_key(id) {
                journal.rooms.insert(
                    id.clone(),
                    RoomReceipt {
                        target: Uuid::new_v4().to_string(),
                        token: Uuid::new_v4().to_string(),
                        saved: false,
                    },
                );
                changed = true;
            }
        }
        for (old, folder) in &catalog.folders {
            let target = journal.folders[old].clone();
            let parent = folder
                .parent
                .as_ref()
                .and_then(|p| journal.folders.get(p))
                .unwrap_or(&journal.root_id)
                .clone();
            journal.planned_folders.entry(target).or_insert(Folder {
                name: folder.name.clone(),
                parent: Some(parent),
                collapsed: folder.collapsed,
                workspace: None,
            });
        }
        for old in catalog.chats.keys() {
            let parent = catalog
                .rooms
                .get(old)
                .and_then(|f| journal.folders.get(f))
                .unwrap_or(&journal.root_id)
                .clone();
            journal.planned_rooms.entry(old.clone()).or_insert(parent);
        }
        if changed {
            journal.layout_saved = false;
        }
        // The full ID reservation is durable BEFORE the first attachment/file copy.
        save_journal(&path, &journal)?;
        let mut report = Report {
            root_id: journal.root_id.clone(),
            diagnostics: catalog.diagnostics.clone(),
            ..Report::default()
        };
        let mut owned = BTreeMap::new();
        for old in journal.rooms.keys().cloned().collect::<Vec<_>>() {
            let receipt = journal.rooms.get_mut(&old).unwrap();
            match backend.target_state(&receipt.target, &receipt.token)? {
                TargetState::Deleted => {
                    report.deleted.push(receipt.target.clone());
                    continue;
                }
                TargetState::Conflict => {
                    return Err(format!(
                        "Import target {} already belongs to other data; nothing was overwritten.",
                        receipt.target
                    ))
                }
                TargetState::Owned => {
                    report.already_imported.push(receipt.target.clone());
                }
                TargetState::Absent => {
                    // Re-catalogue the individual file immediately before delegation: do not trust a stale
                    // path from the receipt. Backend must revalidate again at actual consumption/copy.
                    let Some(chat) = catalog.chats.get(&old) else {
                        report.diagnostics.push(format!("Source discussion {old} is unavailable; its reserved target is unchanged."));
                        continue;
                    };
                    if !source_identity(&catalog.root, &chat.path, &old).unwrap_or(false) {
                        report.diagnostics.push(format!(
                            "Discussion {old} changed during import; retry to import it."
                        ));
                        continue;
                    }
                    let notices =
                        match backend.import_new(&chat.path, &receipt.target, &receipt.token) {
                            Ok(notices) => notices,
                            Err(error) => {
                                report
                                    .diagnostics
                                    .push(format!("Discussion {old} did not import: {error}"));
                                continue;
                            }
                        };
                    if backend.target_state(&receipt.target, &receipt.token)? != TargetState::Owned
                    {
                        return Err("Import did not persist its ownership receipt.".into());
                    }
                    report.imported.push(receipt.target.clone());
                    report.diagnostics.extend(notices);
                }
            }
            receipt.saved = true;
            owned.insert(old.clone(), receipt.target.clone());
            // If this write fails, next run recognizes persisted ownership and does not copy again.
            save_journal(&path, &journal)?;
        }
        let placement = placement(&journal, &owned);
        backend.apply_layout(&placement)?;
        journal.layout_saved = true;
        save_journal(&path, &journal)?;
        Ok(report)
    }
}
fn source_identity(root: &Path, path: &Path, expected: &str) -> Result<bool, String> {
    if path.parent() != Some(root) {
        return Err("Import source escaped its selected directory.".into());
    }
    let meta = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if reparse(&meta) || !meta.is_file() || meta.len() > 32 * 1024 * 1024 {
        return Err("Import source is no longer a bounded plain file.".into());
    }
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or("Invalid import source filename")?;
    if Uuid::parse_str(stem).ok().map(|v| v.to_string()).as_deref() != Some(expected) {
        return Err("Import source identity changed.".into());
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .map_err(|e| e.to_string())?
        .take(32 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > 32 * 1024 * 1024 {
        return Err("Import source grew past its limit.".into());
    }
    let value: serde_json::Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    Ok(value["Id"]
        .as_str()
        .and_then(|s| Uuid::parse_str(s).ok())
        .map(|v| v.to_string())
        .as_deref()
        == Some(expected)
        && value["Messages"].is_array())
}
fn placement(j: &Journal, owned: &BTreeMap<String, String>) -> Placement {
    let mut folders = j.planned_folders.clone();
    folders.insert(
        j.root_id.clone(),
        Folder {
            name: "Imported Trayvora".into(),
            parent: None,
            collapsed: false,
            workspace: None,
        },
    );
    let rooms = owned
        .iter()
        .map(|(old, new)| {
            (
                new.clone(),
                j.planned_rooms.get(old).unwrap_or(&j.root_id).clone(),
            )
        })
        .collect();
    Placement {
        root_id: j.root_id.clone(),
        folders,
        rooms,
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[derive(Default)]
    struct Fake {
        targets: BTreeMap<String, String>,
        copies: usize,
        notices: Vec<String>,
        layout_fail: bool,
        last: Option<Placement>,
    }
    impl Backend for Fake {
        fn target_state(&mut self, id: &str, token: &str) -> Result<TargetState, String> {
            Ok(match self.targets.get(id) {
                None => TargetState::Absent,
                Some(t) if t == token => TargetState::Owned,
                Some(t) if t == "deleted" => TargetState::Deleted,
                _ => TargetState::Conflict,
            })
        }
        fn import_new(&mut self, _: &Path, id: &str, token: &str) -> Result<Vec<String>, String> {
            if self.targets.contains_key(id) {
                return Err("overwrite".into());
            }
            self.targets.insert(id.into(), token.into());
            self.copies += 1;
            Ok(self.notices.clone())
        }
        fn apply_layout(&mut self, p: &Placement) -> Result<(), String> {
            if self.layout_fail {
                return Err("locked layout".into());
            }
            self.last = Some(p.clone());
            Ok(())
        }
    }
    fn source(root: &Path) -> String {
        let id = Uuid::new_v4();
        fs::write(
            root.join(format!("{}.json", id.simple())),
            json!({"Id":id.to_string(),"Messages":[]}).to_string(),
        )
        .unwrap();
        id.to_string()
    }
    #[test]
    fn non_fatal_notices_are_reported_for_a_successfully_imported_discussion() {
        let src = tempfile::tempdir().unwrap();
        let app = tempfile::tempdir().unwrap();
        let src = fs::canonicalize(src.path()).unwrap();
        let app = fs::canonicalize(app.path()).unwrap();
        source(&src);
        let notice = "Imported without missing.txt".to_owned();
        let mut backend = Fake {
            notices: vec![notice.clone()],
            ..Default::default()
        };
        let report = LegacyImport::new(&app)
            .unwrap()
            .run(&src, &mut backend)
            .unwrap();
        assert_eq!(report.imported.len(), 1);
        assert!(report.diagnostics.contains(&notice));
        assert_eq!(backend.copies, 1);
    }

    #[test]
    fn retry_after_layout_failure_reuses_owned_chat_without_copying() {
        let src = tempfile::tempdir().unwrap();
        let app = tempfile::tempdir().unwrap();
        source(src.path());
        let import = LegacyImport::new(app.path()).unwrap();
        let mut b = Fake {
            layout_fail: true,
            ..Fake::default()
        };
        assert!(import.run(src.path(), &mut b).is_err());
        assert_eq!(b.copies, 1);
        b.layout_fail = false;
        let r = import.run(src.path(), &mut b).unwrap();
        assert_eq!(b.copies, 1);
        assert_eq!(r.already_imported.len(), 1);
        assert_eq!(b.last.as_ref().unwrap().rooms.len(), 1);
        let r2 = import.run(src.path(), &mut b).unwrap();
        assert_eq!(r.root_id, r2.root_id);
    }
    #[test]
    fn pending_receipt_recovers_after_session_commit_before_journal_mark() {
        let src = tempfile::tempdir().unwrap();
        let app = tempfile::tempdir().unwrap();
        source(src.path());
        let import = LegacyImport::new(app.path()).unwrap();
        let mut b = Fake::default();
        import.run(src.path(), &mut b).unwrap();
        let path = fs::read_dir(app.path().join("legacy-imports"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let mut j = read_journal(&path).unwrap();
        for r in j.rooms.values_mut() {
            r.saved = false;
        }
        save_journal(&path, &j).unwrap();
        import.run(src.path(), &mut b).unwrap();
        assert_eq!(b.copies, 1);
    }
    #[test]
    fn deleted_target_is_never_resurrected() {
        let src = tempfile::tempdir().unwrap();
        let app = tempfile::tempdir().unwrap();
        source(src.path());
        let import = LegacyImport::new(app.path()).unwrap();
        let mut b = Fake::default();
        import.run(src.path(), &mut b).unwrap();
        for value in b.targets.values_mut() {
            *value = "deleted".into();
        }
        let r = import.run(src.path(), &mut b).unwrap();
        assert_eq!(r.deleted.len(), 1);
        assert!(b.last.as_ref().unwrap().rooms.is_empty());
        assert_eq!(b.copies, 1);
    }
}

#[cfg(test)]
mod lost_source_tests {
    use super::*;
    struct BackendFixture {
        owned: BTreeMap<String, String>,
        fail: bool,
        placed: Option<Placement>,
    }
    impl Backend for BackendFixture {
        fn target_state(&mut self, id: &str, token: &str) -> Result<TargetState, String> {
            Ok(if self.owned.get(id).is_some_and(|t| t == token) {
                TargetState::Owned
            } else {
                TargetState::Absent
            })
        }
        fn import_new(&mut self, _: &Path, id: &str, token: &str) -> Result<Vec<String>, String> {
            self.owned.insert(id.into(), token.into());
            Ok(vec![])
        }
        fn apply_layout(&mut self, p: &Placement) -> Result<(), String> {
            if self.fail {
                Err("simulated interrupted organizer write".into())
            } else {
                self.placed = Some(p.clone());
                Ok(())
            }
        }
    }
    #[test]
    fn saved_chat_recovers_original_nested_placement_after_source_removed() {
        let src = tempfile::tempdir().unwrap();
        let app = tempfile::tempdir().unwrap();
        let room = Uuid::new_v4();
        let folder = Uuid::new_v4();
        let file = src.path().join(format!("{}.json", room.simple()));
        fs::write(
            &file,
            serde_json::json!({"Id":room.to_string(),"Messages":[]}).to_string(),
        )
        .unwrap();
        let layout = src.path().join("folders.json");
        fs::write(&layout,serde_json::json!({"Folders":{folder.to_string():{"Name":"Nested","Parent":Uuid::nil().to_string()}},"Rooms":{room.to_string():folder.to_string()}}).to_string()).unwrap();
        let importer = LegacyImport::new(app.path()).unwrap();
        let mut backend = BackendFixture {
            owned: BTreeMap::new(),
            fail: true,
            placed: None,
        };
        assert!(importer.run(src.path(), &mut backend).is_err());
        fs::remove_file(file).unwrap();
        fs::remove_file(layout).unwrap();
        backend.fail = false;
        let report = importer.run(src.path(), &mut backend).unwrap();
        assert_eq!(report.already_imported.len(), 1);
        let placed = backend.placed.unwrap();
        let parent = placed.rooms.values().next().unwrap();
        assert_eq!(placed.folders[parent].name, "Nested");
    }
}

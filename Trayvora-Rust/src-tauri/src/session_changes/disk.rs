//! Windows-local delivery snapshots. Never store activity, commands, provider
//! settings, or credentials. Only DPAPI ciphertext reaches the file system.
use super::{Base, Changes, Key, Run, Snapshot};
use crate::Engine;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use zeroize::Zeroizing;

const MAX_FILE: u64 = 8 * 1024 * 1024;
const MAX_TOTAL: u64 = 128 * 1024 * 1024;
const MAX_ITEMS: usize = 128;
const FAILED:&str="This snapshot is available only until you close Trayvora. Local encrypted storage was unavailable or the patch exceeded 8 MB.";
const LOST:&str="This snapshot cannot be opened by the current Windows user. Review the current working tree instead.";
static IO: Mutex<()> = Mutex::new(());

#[derive(Serialize, Deserialize)]
struct Envelope<A, B> {
    version: u8,
    id: String,
    delivery: String,
    root: PathBuf,
    overlap: bool,
    base: Option<A>,
    finished: Option<B>,
}
fn prefix(id: &str) -> String {
    format!("{:x}-", Sha256::digest(id.as_bytes()))
}
fn name(key: &Key) -> String {
    format!(
        "{}{:x}.dpapi",
        prefix(&key.1),
        Sha256::digest(key.2.as_bytes())
    )
}

fn normal(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    !meta.file_type().is_symlink()
}
fn directory(root: &Path, create: bool) -> Result<Option<PathBuf>, String> {
    let dir = root.join("review-snapshots");
    if create {
        match fs::create_dir(&dir) {
            Ok(()) => (),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
            Err(_) => return Err(FAILED.into()),
        }
    }
    match fs::symlink_metadata(&dir) {
        Ok(meta) if normal(&meta) && meta.is_dir() => Ok(Some(dir)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        _ => Err(LOST.into()),
    }
}

fn ours(name: &str) -> bool {
    name.len() == 135
        && name.ends_with(".dpapi")
        && name.as_bytes()[64] == b'-'
        && name.as_bytes()[..129]
            .iter()
            .enumerate()
            .all(|(idx, b)| idx == 64 || b.is_ascii_hexdigit())
}
fn trim(dir: &Path, target: &Path, pending: u64) -> Result<(), String> {
    let mut entries = vec![];
    let mut total = pending;
    for entry in fs::read_dir(dir).map_err(|_| FAILED)? {
        let entry = entry.map_err(|_| FAILED)?;
        if !ours(&entry.file_name().to_string_lossy()) || entry.path() == target {
            continue;
        }
        let meta = entry.metadata().map_err(|_| FAILED)?;
        if !normal(&meta) || !meta.is_file() {
            continue;
        }
        total = total.saturating_add(meta.len());
        entries.push((meta.modified().ok(), entry.path(), meta.len()));
    }
    entries.sort_unstable();
    let mut count = entries.len() + 1;
    for (_, path, bytes) in entries {
        if count <= MAX_ITEMS && total <= MAX_TOTAL {
            break;
        }
        fs::remove_file(path).map_err(|_| FAILED)?;
        total = total.saturating_sub(bytes);
        count -= 1;
    }
    Ok(())
}

pub(super) fn save(engine: &Engine, run: &Run) -> Result<(), String> {
    let (base, finished) = match &run.snapshot {
        Snapshot::Running(base) if !base.root.as_os_str().is_empty() => (Some(base.as_ref()), None),
        Snapshot::Done(value) if value.baseline => (None, Some(value.as_ref())),
        _ => return Err(FAILED.into()),
    };
    let key = &run.key;
    let data = Envelope {
        version: 1,
        id: key.1.clone(),
        delivery: key.2.clone(),
        root: run.root.clone(),
        overlap: run.overlap,
        base,
        finished,
    };
    let mut bytes = Zeroizing::new(serde_json::to_vec(&data).map_err(|_| FAILED)?);
    if bytes.len() as u64 > MAX_FILE {
        return Err(FAILED.into());
    }
    let encrypted = crate::secret::transform(&mut bytes, true).map_err(|_| FAILED)?;
    if encrypted.len() as u64 > MAX_FILE {
        return Err(FAILED.into());
    }
    // Deletion marks the session first, then takes IO for cleanup. An in-flight
    // write either finishes before cleanup or observes the durable tombstone.
    let _guard = IO.lock().map_err(|_| FAILED)?;
    if engine.store.was_deleted(&key.1).unwrap_or(true) {
        return Err(FAILED.into());
    }
    let dir = directory(&key.0, true)?.ok_or(FAILED)?;
    let target = dir.join(name(key));
    trim(&dir, &target, encrypted.len() as u64)?;
    let mut temp = tempfile::Builder::new()
        .prefix(&prefix(&key.1))
        .suffix(".tmp")
        .tempfile_in(&dir)
        .map_err(|_| FAILED)?;
    temp.write_all(&encrypted)
        .and_then(|_| temp.as_file().sync_all())
        .map_err(|_| FAILED)?;
    temp.persist(&target).map_err(|_| FAILED)?;
    Ok(())
}

pub(super) fn load(key: &Key, root: &Path, allow_pending: bool) -> Result<Option<Run>, String> {
    let _guard = IO.lock().map_err(|_| LOST)?;
    let Some(dir) = directory(&key.0, false)? else {
        return Ok(None);
    };
    let path = dir.join(name(key));
    match fs::symlink_metadata(&path) {
        Ok(meta) if normal(&meta) && meta.is_file() && meta.len() <= MAX_FILE => (),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        _ => return Err(LOST.into()),
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .and_then(|file| file.take(MAX_FILE + 1).read_to_end(&mut bytes))
        .map_err(|_| LOST)?;
    if bytes.len() as u64 > MAX_FILE {
        return Err(LOST.into());
    }
    let decoded = Zeroizing::new(crate::secret::transform(&mut bytes, false).map_err(|_| LOST)?);
    let value: Envelope<Base, Changes> = serde_json::from_slice(&decoded).map_err(|_| LOST)?;
    if value.version != 1 || value.id != key.1 || value.delivery != key.2 || value.root != root {
        return Err(LOST.into());
    }
    let snapshot = match (value.base, value.finished) {
        (Some(base), None)
            if allow_pending && base.root == root && base.dirty.len() <= super::MAX_FILES =>
        {
            Snapshot::Running(Arc::new(base))
        }
        (None, Some(changes))
            if !allow_pending && changes.baseline && changes.patches.len() <= super::MAX_FILES =>
        {
            Snapshot::Done(Arc::new(changes))
        }
        _ => return Err(LOST.into()),
    };
    Ok(Some(Run {
        key: key.clone(),
        root: value.root,
        overlap: value.overlap,
        snapshot,
        live: None,
    }))
}

pub(super) fn discard(key: &Key) {
    let Ok(_guard) = IO.lock() else { return };
    if let Ok(Some(dir)) = directory(&key.0, false) {
        let _ = fs::remove_file(dir.join(name(key)));
    }
}

pub(crate) fn purge_disk(root: &Path, id: &str) -> Result<(), String> {
    let _guard = IO.lock().map_err(|_| "The review cache is locked.")?;
    let Some(dir) = directory(root, false)? else {
        return Ok(());
    };
    let prefix = prefix(id);
    let mut failed = false;
    for entry in fs::read_dir(&dir).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name();
        let text = name.to_string_lossy();
        if text.starts_with(&prefix)
            && (ours(&text) || text.ends_with(".tmp"))
            && fs::remove_file(entry.path()).is_err()
        {
            failed = true
        }
    }
    if failed {
        Err("Some encrypted review snapshots could not be removed. Retry after closing other applications.".into())
    } else {
        Ok(())
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::session_changes::{self as review, Base, Patch, RUNS};

    #[tokio::test]
    async fn restart_keeps_pending_base_and_finished_patch_without_resurrecting_deleted_data() {
        let tmp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(tmp.path()).unwrap();
        let engine = crate::setup_engine(root.join("data")).unwrap();
        let id = engine
            .store
            .create_session("Snapshot".into(), Some(super::super::display(&root)))
            .unwrap()
            .id;
        let task = review::key(&engine, &id, "delivery-1");
        let before = "a unique local line before starting";
        let mut base = Base {
            root: root.clone(),
            ..Default::default()
        };
        base.dirty
            .insert("file.rs".into(), (root.clone(), Ok(Some(before.into()))));
        let mut run = Run {
            key: task.clone(),
            root: root.clone(),
            overlap: false,
            snapshot: Snapshot::Running(Arc::new(base)),
            live: None,
        };
        save(&engine, &run).unwrap();
        let path = directory(&task.0, false)
            .unwrap()
            .unwrap()
            .join(name(&task));
        assert!(ours(&name(&task)));
        assert!(!fs::read(&path)
            .unwrap()
            .windows(before.len())
            .any(|bytes| bytes == before.as_bytes()));
        review::begin(&engine, &id, &task.2, true).await;
        {
            let mut runs = RUNS.lock().unwrap();
            let saved = runs.iter().find(|r| r.key == task).unwrap();
            let Snapshot::Running(base) = &saved.snapshot else {
                panic!("baseline lost at resume")
            };
            assert_eq!(
                base.dirty["file.rs"].1.as_ref().unwrap().as_deref(),
                Some(before)
            );
            runs.retain(|r| r.key != task);
        }
        let mut changes = Changes {
            baseline: true,
            ..Default::default()
        };
        changes.patches.insert(
            "file.rs".into(),
            Patch {
                raw: "change in final response".into(),
                after: None,
                added: 1,
                removed: 0,
                mixed: true,
            },
        );
        run.snapshot = Snapshot::Done(Arc::new(changes));
        save(&engine, &run).unwrap();
        assert!(load(&task, &root, true).is_err());
        assert!(load(&task, &root.join("other"), false).is_err());
        let loaded = load(&task, &root, false).unwrap().unwrap();
        let Snapshot::Done(data) = loaded.snapshot else {
            panic!("lost completed patch")
        };
        assert_eq!(data.patches["file.rs"].raw, "change in final response");
        fs::write(&path, b"damaged").unwrap();
        assert!(load(&task, &root, false).is_err());
        engine.store.delete_session(&id).unwrap();
        review::purge(&engine, &id).unwrap();
        assert!(!path.exists());
        assert!(save(&engine, &run).is_err());
        assert!(!path.exists());
    }

    #[tokio::test]
    async fn missing_handoff_does_not_recapture_a_new_baseline() {
        let tmp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(tmp.path()).unwrap();
        let engine = crate::setup_engine(root.join("data")).unwrap();
        let id = engine
            .store
            .create_session("Snapshot".into(), Some(super::super::display(&root)))
            .unwrap()
            .id;
        let key = review::key(&engine, &id, "missing");
        review::begin(&engine, &id, &key.2, true).await;
        assert!(review::snapshot(&engine, &key, &root, false).await.is_err());
        review::abandon(&engine, &id, &key.2);
    }
}

//! Fixed official multilingual whisper.cpp artifacts. No model download is automatic.
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, SystemTime},
};
use tokio::sync::{mpsc, watch};
const REVISION: &str = "5359861c739e955e79d9a303bcbc70fb988958b1";
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Model {
    pub id: &'static str,
    pub filename: &'static str,
    pub bytes: u64,
    pub sha256: &'static str,
}
static MODELS: [Model; 4] = [
    Model {
        id: "base",
        filename: "ggml-base.bin",
        bytes: 147951465,
        sha256: "60ed5bc3dd14eea856493d334349b405782ddcaf0028d4b5df4088345fba2efe",
    },
    Model {
        id: "small",
        filename: "ggml-small.bin",
        bytes: 487601967,
        sha256: "1be3a9b2063867b937e64e2ec7483364a79917e157fa98c5d94b5c1fffea987b",
    },
    Model {
        id: "medium",
        filename: "ggml-medium.bin",
        bytes: 1533763059,
        sha256: "6c14d5adee5f86394037b4e4e8b59f1673b6cee10e3cf0b11bbdbee79c156208",
    },
    Model {
        id: "large-v3-turbo",
        filename: "ggml-large-v3-turbo.bin",
        bytes: 1624555275,
        sha256: "1fc70f774d38eb169993ac391eea357ef47c88757ef72ee5943879b7e8e2bc69",
    },
];
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub model: String,
    pub phase: &'static str,
    pub downloaded: u64,
    pub total: u64,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelStatus {
    pub model: String,
    pub state: &'static str,
    pub bytes: u64,
    pub expected_bytes: u64,
}
pub fn models() -> &'static [Model] {
    &MODELS
}
fn model(id: &str) -> Result<Model, String> {
    MODELS
        .iter()
        .find(|m| m.id == id)
        .copied()
        .ok_or_else(|| "Choose a supported Whisper model.".into())
}
fn reparse(m: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        m.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        m.file_type().is_symlink()
    }
}
fn directory(path: &Path) -> Result<(), String> {
    if !path.is_absolute() {
        return Err("Models require an absolute native application directory.".into());
    }
    for p in path.ancestors() {
        match fs::symlink_metadata(p) {
            Ok(m) if reparse(&m) => return Err("Models cannot use reparse directories.".into()),
            Ok(m) if !m.is_dir() => return Err("Model directory is not a directory.".into()),
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(())
}
/// Cheap metadata only; `unverified` NEVER means ready. Call verify explicitly off the UI thread.
pub fn status(root: &Path, id: &str) -> Result<ModelStatus, String> {
    let model = model(id)?;
    directory(root)?;
    let path = root.join(model.filename);
    let (state, bytes) = match fs::symlink_metadata(path) {
        Ok(m) if reparse(&m) || !m.is_file() => ("invalid", m.len()),
        Ok(m) if m.len() != model.bytes => ("invalid", m.len()),
        Ok(m) => ("unverified", m.len()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => ("missing", 0),
        Err(e) => return Err(e.to_string()),
    };
    Ok(ModelStatus {
        model: id.into(),
        state,
        bytes,
        expected_bytes: model.bytes,
    })
}
fn check_file(path: &Path, model: Model, stop: &watch::Receiver<bool>) -> Result<(), String> {
    let metadata = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if reparse(&metadata) || !metadata.is_file() || metadata.len() != model.bytes {
        return Err("Existing Whisper model has the wrong file type or size.".into());
    }
    let mut file = fs::File::open(path).map_err(|e| e.to_string())?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 65536];
    let mut total = 0u64;
    loop {
        if *stop.borrow() || stop.has_changed().is_err() {
            return Err("Model verification cancelled.".into());
        }
        let n = file.read(&mut buffer).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > model.bytes {
            return Err("Whisper model grew during verification.".into());
        }
        hasher.update(&buffer[..n]);
    }
    if total != model.bytes || format!("{:x}", hasher.finalize()) != model.sha256 {
        return Err("Whisper model failed SHA-256 verification. Remove the invalid file explicitly before downloading again.".into());
    }
    Ok(())
}
/// Models whose file was verified, by path and (size, modified time), so each file is hashed once.
static VERIFIED: Mutex<Option<HashMap<PathBuf, (u64, SystemTime)>>> = Mutex::new(None);
/// Model ids whose file failed verification and should be replaced.
static FAILED: Mutex<Option<HashSet<&'static str>>> = Mutex::new(None);

fn fingerprint(path: &Path) -> Option<(u64, SystemTime)> {
    let metadata = fs::metadata(path).ok()?;
    Some((metadata.len(), metadata.modified().ok()?))
}

/// Whether a known model failed its SHA-256 check and should be replaced (C# _modelNeedsReplacement).
pub fn needs_replacement(id: &str) -> bool {
    FAILED
        .lock()
        .is_ok_and(|failed| failed.as_ref().is_some_and(|set| set.contains(id)))
}

fn flag(model: Model, failed: bool) {
    if let Ok(mut set) = FAILED.lock() {
        let set = set.get_or_insert_with(HashSet::new);
        if failed {
            set.insert(model.id);
        } else {
            set.remove(model.id);
        }
    }
}

/// Verifies a known Whisper model by size and SHA-256 before it is used (C# WhisperModel.OpenVerified).
/// A file is hashed once until it changes. Models with other file names were chosen explicitly in
/// Settings and are used as they are.
pub async fn verify_before_use(path: &Path, stop: watch::Receiver<bool>) -> Result<(), String> {
    let Some(model) = path
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| MODELS.iter().find(|m| m.filename.eq_ignore_ascii_case(name)))
        .copied()
    else {
        return Ok(());
    };
    let current = fingerprint(path);
    let cached = VERIFIED
        .lock()
        .ok()
        .and_then(|map| map.as_ref().and_then(|map| map.get(path).copied()));
    if current.is_some() && cached == current {
        return Ok(());
    }
    let file = path.to_path_buf();
    let result = tokio::task::spawn_blocking(move || check_file(&file, model, &stop))
        .await
        .map_err(|e| format!("Model verification worker failed: {e}"))?;
    match result {
        Ok(()) => {
            flag(model, false);
            if let (Some(value), Ok(mut map)) = (current, VERIFIED.lock()) {
                map.get_or_insert_with(HashMap::new).insert(path.to_path_buf(), value);
            }
            Ok(())
        }
        Err(error) if error.contains("cancelled") => Err(error),
        Err(_) => {
            flag(model, true);
            Err(format!(
                "The Whisper model {} failed verification and needs to be replaced. Remove it and download it again in Settings → Audio & voice.",
                model.filename
            ))
        }
    }
}

/// Free bytes for the current user on the volume that holds `path`.
#[cfg(windows)]
fn free_space(path: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    let wide = path
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect::<Vec<u16>>();
    let mut available = 0u64;
    unsafe {
        windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
            windows::core::PCWSTR(wide.as_ptr()),
            Some(&mut available),
            None,
            None,
        )
    }
    .ok()?;
    Some(available)
}

#[cfg(not(windows))]
fn free_space(_path: &Path) -> Option<u64> {
    None
}

fn require_space(available: Option<u64>, model: Model) -> Result<(), String> {
    match available {
        Some(free) if free < model.bytes => Err(format!(
            "Free at least {} MB for this Whisper model.",
            model.bytes.div_ceil(1_000_000)
        )),
        _ => Ok(()),
    }
}

/// Full hashing is explicit and blocking-worker based, never repeated on each status/render call.
pub async fn verify(root: &Path, id: &str, stop: watch::Receiver<bool>) -> Result<PathBuf, String> {
    let model = model(id)?;
    directory(root)?;
    let path = root.join(model.filename);
    let result = path.clone();
    let checked = tokio::task::spawn_blocking(move || check_file(&path, model, &stop))
        .await
        .map_err(|e| format!("Model verification worker failed: {e}"))?;
    match &checked {
        Ok(()) => flag(model, false),
        Err(error) if !error.contains("cancelled") => flag(model, true),
        Err(_) => {}
    }
    checked.map(|()| result)
}
async fn cancelled(stop: &mut watch::Receiver<bool>) {
    loop {
        if *stop.borrow() || stop.has_changed().is_err() {
            return;
        }
        if stop.changed().await.is_err() {
            return;
        }
    }
}
struct Staged(PathBuf);
impl Drop for Staged {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}
enum Part {
    Bytes(Vec<u8>),
    Complete,
}
fn writer(
    path: PathBuf,
    model: Model,
    mut receive: mpsc::Receiver<Part>,
) -> Result<Staged, String> {
    // Guard precedes file: failure closes the file before removing it on Windows.
    let file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|e| e.to_string())?;
    let staged = Staged(path);
    let mut file = file;
    let mut hash = Sha256::new();
    let mut total = 0u64;
    while let Some(part) = receive.blocking_recv() {
        match part {
            Part::Bytes(bytes) => {
                total += bytes.len() as u64;
                if total > model.bytes {
                    return Err("Model download exceeded the expected size.".into());
                }
                file.write_all(&bytes)
                    .map_err(|e| format!("Could not write model on its selected drive: {e}"))?;
                hash.update(bytes);
            }
            Part::Complete => {
                if total != model.bytes || format!("{:x}", hash.finalize()) != model.sha256 {
                    return Err("Downloaded model failed size or SHA-256 verification.".into());
                }
                file.sync_all().map_err(|e| e.to_string())?;
                drop(file);
                return Ok(staged);
            }
        }
    }
    Err("Model download cancelled before completion.".into())
}
/// `root` comes from native exe-sibling models, never a frontend-supplied filesystem path.
/// Existing files are verified, never silently replaced. Temporary files live beside the model.
pub async fn download(
    root: &Path,
    id: &str,
    mut stop: watch::Receiver<bool>,
    emit: impl Fn(Progress) + Send + Sync,
) -> Result<PathBuf, String> {
    let model = model(id)?;
    directory(root)?;
    if *stop.borrow() || stop.has_changed().is_err() {
        return Err("Model download cancelled.".into());
    }
    let target = root.join(model.filename);
    if target.try_exists().map_err(|e| e.to_string())? {
        emit(Progress {
            model: id.into(),
            phase: "verifying",
            downloaded: 0,
            total: model.bytes,
        });
        return verify(root, id, stop).await;
    }
    fs::create_dir_all(root)
        .map_err(|e| format!("Could not create local models directory: {e}"))?;
    directory(root)?;
    require_space(free_space(root), model)?;
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(3600))
        .https_only(true)
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= 5 {
                return attempt.error("Too many model redirects");
            }
            if attempt.url().scheme() == "https" {
                attempt.follow()
            } else {
                attempt.error("Insecure model redirect refused")
            }
        }))
        .build()
        .map_err(|e| e.to_string())?;
    let url = format!(
        "https://huggingface.co/ggerganov/whisper.cpp/resolve/{REVISION}/{}",
        model.filename
    );
    let mut response = tokio::select! {_ = cancelled(&mut stop)=>return Err("Model download cancelled.".into()),result=client.get(url).send()=>result.map_err(|_|"Could not connect to the official Whisper model host.")?};
    if !response.status().is_success() {
        return Err(format!(
            "Official Whisper host returned HTTP {}.",
            response.status().as_u16()
        ));
    }
    if response.content_length().is_some_and(|n| n != model.bytes) {
        return Err("Official model response has an unexpected size.".into());
    }
    let temp = root.join(format!(".{}.{}.part", model.id, uuid::Uuid::new_v4()));
    let (sender, receiver) = mpsc::channel(8);
    let worker = tokio::task::spawn_blocking(move || writer(temp, model, receiver));
    let mut downloaded = 0u64;
    emit(Progress {
        model: id.into(),
        phase: "downloading",
        downloaded,
        total: model.bytes,
    });
    loop {
        let chunk = tokio::select! {_ = cancelled(&mut stop)=>return Err("Model download cancelled.".into()),chunk=response.chunk()=>chunk.map_err(|_|"Whisper download connection was interrupted.")?};
        let Some(chunk) = chunk else {
            break;
        };
        downloaded = downloaded
            .checked_add(chunk.len() as u64)
            .ok_or("Model size overflow")?;
        if downloaded > model.bytes {
            return Err("Model response exceeded its fixed size.".into());
        }
        for part in chunk.chunks(65536) {
            tokio::select! {_ = cancelled(&mut stop)=>return Err("Model download cancelled.".into()),sent=sender.send(Part::Bytes(part.to_vec()))=>sent.map_err(|_|"Model writer stopped; check free space on the selected drive.")?};
        }
        emit(Progress {
            model: id.into(),
            phase: "downloading",
            downloaded,
            total: model.bytes,
        });
    }
    if *stop.borrow() || stop.has_changed().is_err() {
        return Err("Model download cancelled.".into());
    }
    emit(Progress {
        model: id.into(),
        phase: "verifying",
        downloaded,
        total: model.bytes,
    });
    tokio::select! {
        _ = cancelled(&mut stop) => return Err("Model download cancelled.".into()),
        sent = sender.send(Part::Complete) => sent.map_err(|_| "Model writer stopped before validation.")?,
    }
    drop(sender);
    let staged = tokio::select! {_ = cancelled(&mut stop)=>return Err("Model download cancelled.".into()),result=worker=>result.map_err(|e|format!("Model writer failed: {e}"))??};
    directory(root)?;
    // Hard link is an atomic, same-volume, no-clobber publication. Drop removes the staging name.
    fs::hard_link(&staged.0, &target)
        .map_err(|e| format!("Could not publish model without replacing existing data: {e}"))?;
    flag(model, false);
    emit(Progress {
        model: id.into(),
        phase: "complete",
        downloaded: model.bytes,
        total: model.bytes,
    });
    Ok(target)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn model_ids_never_become_untrusted_paths() {
        assert!(model("../evil").is_err());
        assert!(model("base.en").is_err());
        for m in models() {
            assert_eq!(m.sha256.len(), 64);
            assert!(m.bytes > 100_000_000);
            assert!(!m.filename.contains('/'));
        }
    }
    #[test]
    fn fake_existing_file_is_not_ready_or_replaced() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("ggml-base.bin");
        fs::write(&path, b"fake").unwrap();
        assert_eq!(status(root.path(), "base").unwrap().state, "invalid");
        let (_tx, stop) = watch::channel(false);
        assert!(check_file(&path, MODELS[0], &stop).is_err());
        assert_eq!(fs::read(path).unwrap(), b"fake");
    }
    #[tokio::test]
    async fn pre_cancel_never_creates_or_downloads() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("models");
        let (_tx, stop) = watch::channel(true);
        assert!(
            download(&target, "base", stop, |_| panic!("unexpected progress"))
                .await
                .is_err()
        );
        assert!(!target.exists());
    }
    #[tokio::test]
    async fn cancelled_writer_cleans_partial_file() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("partial");
        let p = path.clone();
        let (tx, rx) = mpsc::channel(2);
        tx.send(Part::Bytes(vec![1, 2, 3])).await.unwrap();
        drop(tx);
        assert!(
            tokio::task::spawn_blocking(move || writer(p, MODELS[0], rx))
                .await
                .unwrap()
                .is_err()
        );
        assert!(!path.exists());
    }
    #[test]
    fn download_requires_free_space_for_the_model() {
        let base = MODELS[0];
        assert!(require_space(Some(base.bytes - 1), base)
            .unwrap_err()
            .contains("148 MB"));
        assert!(require_space(Some(base.bytes), base).is_ok());
        assert!(require_space(None, base).is_ok());
        #[cfg(windows)]
        assert!(free_space(&std::env::temp_dir()).is_some_and(|free| free > 0));
    }

    #[tokio::test]
    async fn a_damaged_model_is_rejected_before_use_and_flagged() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("ggml-medium.bin");
        fs::write(&path, b"damaged").unwrap();
        let (_tx, stop) = watch::channel(false);
        let error = verify_before_use(&path, stop.clone()).await.unwrap_err();
        assert!(error.contains("needs to be replaced"));
        assert!(needs_replacement("medium"));
        // A model chosen under another name is used as it is.
        let custom = root.path().join("custom-model.bin");
        fs::write(&custom, b"custom").unwrap();
        assert!(verify_before_use(&custom, stop).await.is_ok());
    }

    #[test]
    fn checksum_rejects_same_size_fake() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("test");
        fs::write(&path, b"bad").unwrap();
        let fake = Model {
            id: "test",
            filename: "test",
            bytes: 3,
            sha256: "0000000000000000000000000000000000000000000000000000000000000000",
        };
        let (_tx, stop) = watch::channel(false);
        assert!(check_file(&path, fake, &stop)
            .unwrap_err()
            .contains("SHA-256"));
    }
}

#[cfg(test)]
mod staging_tests {
    use super::*;
    #[tokio::test]
    async fn existing_staging_file_is_never_removed_or_overwritten() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("existing.part");
        fs::write(&path, b"owned-by-someone-else").unwrap();
        let p = path.clone();
        let (_tx, rx) = mpsc::channel(1);
        assert!(
            tokio::task::spawn_blocking(move || writer(p, MODELS[0], rx))
                .await
                .unwrap()
                .is_err()
        );
        assert_eq!(fs::read(path).unwrap(), b"owned-by-someone-else");
    }
}

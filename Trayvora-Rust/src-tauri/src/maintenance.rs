//! Only clear explicitly known WebView2 rendering caches, before it opens its profile.
use crate::AppState;
use serde::Serialize;
use std::{
    fs,
    path::{Path, PathBuf},
};

const PENDING: &str = "clear-render-cache.on-start";
const DIRS: &[&str] = &[
    "Cache",
    "Code Cache",
    "GPUCache",
    "DawnCache",
    "DawnGraphiteCache",
    "DawnWebGPUCache",
];
#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Report {
    history: u64,
    attachments: u64,
    recordings: u64,
    cache: u64,
    pending: bool,
    incomplete: bool,
}

fn linked(m: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        m.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    m.file_type().is_symlink()
}

fn measure(path: &Path, depth: u8, incomplete: &mut bool) -> u64 {
    let m = match fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return 0,
        Ok(m) if !linked(&m) => m,
        _ => {
            *incomplete = true;
            return 0;
        }
    };
    if m.is_file() {
        return m.len();
    }
    if depth == 0 {
        *incomplete = true;
        return 0;
    }
    let Ok(entries) = fs::read_dir(path) else {
        *incomplete = true;
        return 0;
    };
    entries.fold(0u64, |bytes, item| match item {
        Ok(entry) => bytes.saturating_add(measure(&entry.path(), depth - 1, incomplete)),
        Err(_) => {
            *incomplete = true;
            bytes
        }
    })
}

fn cache_paths(root: &Path) -> Result<Vec<PathBuf>, String> {
    let mut path = root.to_owned();
    for part in ["webview", "EBWebView", "Default"] {
        path.push(part);
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
            Ok(m) if m.is_dir() && !linked(&m) => (),
            _ => return Err("The WebView2 profile is unavailable or redirected.".into()),
        }
    }
    let mut paths = vec![];
    for name in DIRS {
        let dir = path.join(name);
        match fs::symlink_metadata(&dir) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Ok(m) if m.is_dir() && !linked(&m) => paths.push(dir),
            _ => return Err("The rendering cache is unavailable or redirected.".into()),
        }
    }
    Ok(paths)
}

fn report(root: &Path) -> Report {
    let mut r = Report::default();
    r.history = measure(&root.join("sessions"), 4, &mut r.incomplete);
    r.attachments = measure(&root.join("attachments"), 5, &mut r.incomplete);
    r.recordings = measure(&root.join("recordings"), 5, &mut r.incomplete);
    r.pending = root.join(PENDING).exists();
    if let Ok(dirs) = cache_paths(root) {
        for dir in dirs {
            r.cache = r.cache.saturating_add(measure(&dir, 8, &mut r.incomplete))
        }
    } else {
        r.incomplete = true
    }
    r
}

pub(crate) fn before_webview(root: &Path) {
    let marker = root.join(PENDING);
    if !marker.is_file() {
        return;
    }
    let Ok(dirs) = cache_paths(root) else { return };
    for dir in dirs {
        // Rust remove_dir_all does not follow symlinks. Never delete the profile itself.
        if fs::remove_dir_all(&dir).is_err() {
            return;
        }
    }
    let _ = fs::remove_file(marker);
}

#[tauri::command]
pub(crate) async fn space_report(engine: AppState<'_>) -> Result<Report, String> {
    let root = engine.data_root.clone();
    tauri::async_runtime::spawn_blocking(move || report(&root))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) fn clear_cache(
    window: tauri::WebviewWindow,
    engine: AppState<'_>,
    enable: bool,
) -> Result<(), String> {
    if window.label() != "main" {
        return Err("Use Settings in the main window.".into());
    }
    let marker = engine.data_root.join(PENDING);
    if enable {
        fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(marker)
            .map(|_| ())
            .map_err(|e| e.to_string())
    } else {
        fs::remove_file(marker).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cleanup_is_opt_in_and_keeps_user_data() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("webview/EBWebView/Default");
        fs::create_dir_all(dir.join("Cache/data")).unwrap();
        fs::create_dir_all(root.path().join("attachments")).unwrap();
        let data = root.path().join("attachments/user.txt");
        fs::write(&data, "hello").unwrap();
        fs::write(dir.join("Cookies"), "keep").unwrap();
        fs::write(dir.join("Cache/data/object"), "abc").unwrap();
        before_webview(root.path());
        let size = report(root.path());
        assert_eq!((size.cache, size.attachments), (3, 5));
        fs::write(root.path().join(PENDING), "").unwrap();
        before_webview(root.path());
        assert_eq!(report(root.path()).cache, 0);
        assert!(dir.join("Cookies").exists() && data.exists());
        assert!(!root.path().join(PENDING).exists());
    }
}

//! Refreshes the workspace explorer when files or Git metadata change in the shown folders.
use crate::{explorer_runtime, AppState};
use notify::{RecursiveMode, Watcher};
use std::{
    path::{Path, PathBuf},
    sync::{mpsc, Mutex},
    time::Duration,
};
use tauri::{AppHandle, Emitter};

const DEBOUNCE: Duration = Duration::from_millis(400);

struct Active {
    /// Set by the explorer that asked for this watch; a late request from an older view cannot stop it.
    owner: String,
    session: String,
    roots: Vec<PathBuf>,
    _watcher: notify::RecommendedWatcher,
}

/// Only the explorer of the discussion on screen is watched.
static ACTIVE: Mutex<Option<Active>> = Mutex::new(None);

/// Working tree changes count; inside `.git` only the files that change status or HEAD do.
pub(crate) fn is_relevant(relative: &Path) -> bool {
    let path = relative.to_string_lossy().replace('\\', "/");
    let lower = path.to_lowercase();
    let git = if lower.starts_with(".git/") || lower == ".git" {
        Some(0)
    } else {
        lower.find("/.git/").map(|index| index + 1)
    };
    let Some(start) = git else {
        return true;
    };
    let inside = lower[start..].strip_prefix(".git").unwrap_or("");
    let inside = inside.strip_prefix('/').unwrap_or(inside);
    matches!(
        inside,
        "index" | "head" | "packed-refs" | "config" | "config.worktree" | "info/exclude"
    ) || inside.starts_with("refs/")
}

/// Watches `roots` recursively and calls `changed` at most once per debounce window.
pub(crate) fn start(
    roots: &[PathBuf],
    changed: impl Fn() + Send + 'static,
) -> Result<notify::RecommendedWatcher, String> {
    let (sender, receiver) = mpsc::channel::<()>();
    let watched = roots.to_vec();
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        let Ok(event) = event else {
            // Overflow or error: refresh to be safe.
            let _ = sender.send(());
            return;
        };
        if matches!(event.kind, notify::EventKind::Access(_)) {
            return;
        }
        let relevant = event.paths.is_empty()
            || event.paths.iter().any(|path| {
                watched
                    .iter()
                    .find_map(|root| path.strip_prefix(root).ok())
                    .is_some_and(is_relevant)
            });
        if relevant {
            let _ = sender.send(());
        }
    })
    .map_err(|error| format!("Could not watch the workspace: {error}"))?;
    for root in roots {
        watcher
            .watch(root, RecursiveMode::Recursive)
            .map_err(|error| format!("Could not watch {}: {error}", root.display()))?;
    }
    // Ends when the watcher, and with it the sender, is dropped.
    std::thread::spawn(move || {
        while receiver.recv().is_ok() {
            loop {
                match receiver.recv_timeout(DEBOUNCE) {
                    Ok(()) => continue,
                    Err(mpsc::RecvTimeoutError::Timeout) => break,
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                }
            }
            changed();
        }
    });
    Ok(watcher)
}

#[tauri::command]
pub(crate) async fn watch_explorer(
    app: AppHandle,
    engine: AppState<'_>,
    id: String,
    owner: String,
) -> Result<(), String> {
    let engine = engine.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let session = engine.store.get_session(&id)?;
        let roots = explorer_runtime::media_roots(&engine, &session)?
            .into_iter()
            .map(|root| PathBuf::from(explorer_runtime::display(Path::new(&root))))
            .take(16)
            .collect::<Vec<_>>();
        let mut active = ACTIVE.lock().map_err(|_| "Explorer watcher unavailable.")?;
        if let Some(watch) = active
            .as_mut()
            .filter(|watch| watch.session == id && watch.roots == roots)
        {
            watch.owner = owner;
            return Ok(());
        }
        *active = None;
        if roots.is_empty() {
            return Ok(());
        }
        let session = id.clone();
        let watcher = start(&roots, move || {
            let _ = app.emit(
                "explorer-changed",
                serde_json::json!({ "sessionId": session }),
            );
        })?;
        *active = Some(Active {
            owner,
            session: id,
            roots,
            _watcher: watcher,
        });
        Ok(())
    })
    .await
    .map_err(|error| error.to_string())?
}

/// Stops the watch only for the view that owns it, so a late cleanup from an older view
/// cannot stop the watch a newer view started. Without an owner, any watch stops.
#[tauri::command]
pub(crate) fn unwatch_explorer(owner: Option<String>) -> Result<(), String> {
    let mut active = ACTIVE.lock().map_err(|_| "Explorer watcher unavailable.")?;
    if owns(active.as_ref().map(|watch| watch.owner.as_str()), owner.as_deref()) {
        *active = None;
    }
    Ok(())
}

fn owns(current: Option<&str>, requester: Option<&str>) -> bool {
    requester.is_none() || current == requester
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_owning_view_stops_the_watch() {
        assert!(owns(Some("new"), Some("new")));
        assert!(!owns(Some("new"), Some("old")));
        assert!(owns(Some("new"), None));
    }

    #[test]
    fn git_internals_count_only_for_status_and_head() {
        for path in [
            "src/main.rs",
            "README.md",
            ".git/index",
            ".git/HEAD",
            ".git/refs/heads/main",
            ".git/packed-refs",
            r"nested\.git\index",
            "nested/.git/info/exclude",
            ".gitignore",
            ".github/workflows/ci.yml",
        ] {
            assert!(is_relevant(Path::new(path)), "{path}");
        }
        for path in [
            ".git/objects/ab/cdef",
            ".git/index.lock",
            ".git/logs/HEAD",
            "nested/.git/objects/pack/pack-1.pack",
            ".git/FETCH_HEAD",
        ] {
            assert!(!is_relevant(Path::new(path)), "{path}");
        }
    }

    #[test]
    fn watcher_reports_changes_once_per_burst_and_stops_when_dropped() {
        let folder = tempfile::tempdir().unwrap();
        let root = std::path::absolute(folder.path()).unwrap();
        let (sender, receiver) = mpsc::channel();
        let watcher = start(&[root.clone()], move || {
            let _ = sender.send(());
        })
        .unwrap();
        std::thread::sleep(Duration::from_millis(100));
        for index in 0..5 {
            std::fs::write(root.join(format!("file{index}.txt")), "x").unwrap();
        }
        receiver
            .recv_timeout(Duration::from_secs(5))
            .expect("a change notification");
        // The burst is coalesced into one notification.
        assert!(receiver.recv_timeout(DEBOUNCE * 3).is_err());
        drop(watcher);
        std::fs::write(root.join("after.txt"), "x").unwrap();
        assert!(matches!(
            receiver.recv_timeout(Duration::from_secs(1)),
            Err(mpsc::RecvTimeoutError::Disconnected | mpsc::RecvTimeoutError::Timeout)
        ));
    }
}

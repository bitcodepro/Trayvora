use crate::{
    codex_desktop, current_settings, edit_session, lock, providers, storage::Session, workspace,
    workspace_git, AppState, Engine, Settings,
};
use serde::Serialize;
use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct DesktopLookup {
    thread: String,
    executable: Option<String>,
}

type CachedStatus = tokio::sync::Mutex<Option<(Instant, Arc<workspace_git::GitStatus>)>>;

#[derive(Default)]
pub(crate) struct ExplorerCache {
    desktop: Mutex<HashMap<DesktopLookup, Option<PathBuf>>>,
    status: Mutex<HashMap<PathBuf, Arc<CachedStatus>>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Root {
    id: String,
    path: String,
    label: String,
    source: &'static str,
}

#[derive(Default, Serialize)]
pub(crate) struct RootList {
    roots: Vec<Root>,
    warnings: Vec<String>,
}

#[derive(Serialize)]
pub(crate) struct Listing {
    entries: Vec<workspace::FileEntry>,
    warnings: Vec<String>,
    truncated: bool,
}

fn desktop_lookup(session: &Session, settings: &Settings) -> Option<DesktopLookup> {
    if session.effective_workspace().is_some() {
        return None;
    }
    let thread = session.provider_sessions.get("codex-desktop")?;
    Some(DesktopLookup {
        thread: thread.clone(),
        executable: settings.codex_path.clone(),
    })
}

pub(crate) fn display(path: &Path) -> String {
    let text = path.to_string_lossy();
    if let Some(unc) = text.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else {
        text.strip_prefix(r"\\?\").unwrap_or(&text).to_owned()
    }
}

fn canonical(path: &Path) -> Result<PathBuf, String> {
    if !path.is_absolute() {
        return Err("Choose an absolute workspace folder.".into());
    }
    // Saved roots may use the verbatim form of a local drive path.
    workspace::local_folder(Path::new(&display(path)))?;
    let directory = std::fs::canonicalize(path)
        .map_err(|error| format!("Workspace is unavailable: {error}"))?;
    if !directory.is_dir() {
        return Err("Choose an existing workspace folder.".into());
    }
    Ok(directory)
}

fn identity(path: &Path) -> Result<String, String> {
    path.to_str()
        .map(str::to_owned)
        .ok_or_else(|| "This workspace path cannot be displayed.".into())
}

/// The identity of an existing local folder, as saved in a discussion's Explorer folders.
pub(crate) fn folder_id(path: &Path) -> Result<String, String> {
    workspace::local_folder(path)?;
    identity(&canonical(path)?)
}

fn add_root(list: &mut RootList, path: &Path, source: &'static str) {
    let result = canonical(path).and_then(|path| {
        let id = identity(&path)?;
        let label = path
            .file_name()
            .and_then(|name| name.to_str())
            .map(str::to_owned)
            .unwrap_or_else(|| display(&path));
        Ok(Root {
            id,
            path: display(&path),
            label,
            source,
        })
    });
    match result {
        Ok(root) if !list.roots.iter().any(|entry| entry.id == root.id) => list.roots.push(root),
        Ok(_) => {}
        Err(error) => list.warnings.push(format!("{}: {error}", display(path))),
    }
}

fn roots(engine: &Engine, session: &Session, settings: &Settings) -> Result<RootList, String> {
    let mut list = RootList::default();
    if let Some(path) = session.effective_workspace() {
        add_root(&mut list, Path::new(path), "workspace");
    } else {
        if let Some(key) = desktop_lookup(session, settings) {
            if let Some(Some(path)) = lock(&engine.explorer.desktop)?.get(&key).cloned() {
                add_root(&mut list, &path, "codex");
            }
        }
        if let Some(claude) = &session.claude_binding {
            add_root(&mut list, &claude.workspace, "claude");
        }
        // Classic's global Explorer folders appear in every discussion without its own workspace.
        for path in crate::shared_explorer::load(&engine.data_root) {
            add_root(&mut list, Path::new(&path), "additional");
        }
    }
    for path in &session.explorer_folders {
        add_root(&mut list, Path::new(path), "additional");
    }
    Ok(list)
}

pub(crate) fn media_roots(engine: &Engine, session: &Session) -> Result<Vec<String>, String> {
    let settings = current_settings(engine)?;
    Ok(roots(engine, session, &settings)?
        .roots
        .into_iter()
        .map(|root| root.id)
        .collect())
}

#[tauri::command]
pub(crate) async fn explorer_roots(
    engine: AppState<'_>,
    id: String,
    refresh: Option<bool>,
) -> Result<RootList, String> {
    let session = engine.store.get_session(&id)?;
    let settings = current_settings(&engine)?;
    let mut warning = None;
    if let Some(key) = desktop_lookup(&session, &settings) {
        let cached = lock(&engine.explorer.desktop)?.contains_key(&key);
        if !cached || refresh == Some(true) {
            let result = match providers::native_codex(key.executable.as_deref()) {
                Ok(executable) => {
                    codex_desktop::thread_workspace(&executable, None, &key.thread).await
                }
                Err(error) => Err(error),
            };
            let current = engine.store.get_session(&id)?;
            let current_settings = current_settings(&engine)?;
            if desktop_lookup(&current, &current_settings).as_ref() != Some(&key) {
                return Err("The linked Codex chat changed. Reload the workspace.".into());
            }
            let mut desktop = lock(&engine.explorer.desktop)?;
            match result {
                Ok(path) => {
                    if desktop.len() >= 128 {
                        desktop.clear();
                    }
                    desktop.insert(key, path);
                }
                Err(error) => {
                    desktop.remove(&key);
                    warning = Some(format!(
                        "Could not open the linked Codex workspace: {error}"
                    ));
                }
            }
        }
    }
    let engine = engine.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let session = engine.store.get_session(&id)?;
        let settings = current_settings(&engine)?;
        let mut result = roots(&engine, &session, &settings)?;
        result.warnings.extend(warning);
        Ok(result)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub(crate) async fn add_explorer_folder(
    engine: AppState<'_>,
    id: String,
    path: PathBuf,
) -> Result<Session, String> {
    let engine = engine.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        workspace::local_folder(&path)?;
        let path = identity(&canonical(&path)?)?;
        edit_session(&engine, &id, |session| {
            if session.explorer_folders.len() >= 16 && !session.explorer_folders.contains(&path) {
                return Err("You can add up to 16 Explorer folders to a discussion.".into());
            }
            if !session.explorer_folders.contains(&path) {
                session.explorer_folders.push(path);
            }
            Ok(())
        })
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub(crate) fn remove_explorer_folder(
    engine: AppState<'_>,
    id: String,
    root_id: String,
) -> Result<Session, String> {
    let session = engine.store.get_session(&id)?;
    if !session.explorer_folders.contains(&root_id)
        && crate::shared_explorer::remove(&engine.data_root, &root_id)?
    {
        return Ok(session);
    }
    edit_session(&engine, &id, |session| {
        let size = session.explorer_folders.len();
        session.explorer_folders.retain(|path| path != &root_id);
        if size == session.explorer_folders.len() {
            return Err("This added folder is no longer in the discussion.".into());
        }
        Ok(())
    })
}

pub(crate) async fn resolve(
    engine: &Arc<Engine>,
    id: String,
    root_id: String,
) -> Result<PathBuf, String> {
    let engine = engine.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let session = engine.store.get_session(&id)?;
        let settings = current_settings(&engine)?;
        let list = roots(&engine, &session, &settings)?;
        list.roots
            .into_iter()
            .find(|root| root.id == root_id)
            .map(|root| PathBuf::from(root.id))
            .ok_or_else(|| "This workspace is no longer attached to the discussion.".into())
    })
    .await
    .map_err(|error| error.to_string())?
}

async fn git_status(
    engine: &Engine,
    path: &Path,
    refresh: bool,
) -> Result<Arc<workspace_git::GitStatus>, String> {
    let cached = {
        let mut status = lock(&engine.explorer.status)?;
        if status.len() >= 128 && !status.contains_key(path) {
            status.retain(|_, entry| Arc::strong_count(entry) > 1);
        }
        status.entry(path.to_owned()).or_default().clone()
    };
    let mut record = cached.lock().await;
    if let Some((at, result)) = &*record {
        let limit = Duration::from_secs(if refresh { 1 } else { 3 });
        if at.elapsed() < limit {
            return Ok(result.clone());
        }
    }
    let result = Arc::new(workspace_git::status(path).await?);
    *record = Some((Instant::now(), result.clone()));
    Ok(result)
}

#[tauri::command]
pub(crate) async fn explorer_files(
    engine: AppState<'_>,
    id: String,
    root_id: String,
    relative: String,
    only_changes: bool,
    refresh: Option<bool>,
) -> Result<Listing, String> {
    let root = resolve(engine.inner(), id, root_id).await?;
    let relative = workspace::relative_key(&relative)?;
    let status = git_status(&engine, &root, refresh.unwrap_or_default()).await;
    let mut warnings = vec![];
    let mut truncated = false;
    let changes = match status {
        Ok(status) => {
            warnings.extend(status.warnings.iter().cloned());
            truncated = status.truncated;
            Some(status)
        }
        Err(error) => {
            warnings.push(error);
            None
        }
    };
    let child_changes = changes.as_ref().map_or_else(BTreeMap::new, |status| {
        changed_children(&relative, &status.changes)
    });
    let mut entries = if only_changes {
        child_changes.into_values().collect()
    } else {
        let dir = relative.clone();
        let files = tauri::async_runtime::spawn_blocking(move || {
            workspace::list_files(&root.to_string_lossy(), &dir)
        })
        .await
        .map_err(|error| error.to_string())??;
        let mut entries = files
            .into_iter()
            .map(|mut entry| {
                entry.status = child_changes
                    .get(&entry.path)
                    .and_then(|change| change.status.clone());
                entry
            })
            .collect::<Vec<_>>();
        for (path, entry) in child_changes {
            if !entries.iter().any(|file| file.path == path) {
                entries.push(entry);
            }
        }
        entries
    };
    entries.sort_by(|a, b| {
        b.directory
            .cmp(&a.directory)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(Listing {
        entries,
        warnings,
        truncated,
    })
}

fn changed_children(
    directory: &str,
    changes: &[workspace_git::GitChange],
) -> BTreeMap<String, workspace::FileEntry> {
    let prefix = if directory.is_empty() {
        String::new()
    } else {
        format!("{directory}/")
    };
    let mut children = BTreeMap::new();
    for change in changes {
        let Some(remainder) = change
            .path
            .strip_prefix(&prefix)
            .filter(|path| !path.is_empty())
        else {
            continue;
        };
        let (name, directory) = remainder
            .split_once('/')
            .map_or((remainder, false), |(name, _)| (name, true));
        let path = format!("{prefix}{name}");
        children
            .entry(path.clone())
            .or_insert_with(|| workspace::FileEntry {
                name: name.to_owned(),
                path,
                directory,
                size: 0,
                status: Some(if directory {
                    "M".to_owned()
                } else {
                    change.status.trim().to_owned()
                }),
            });
    }
    children
}

#[tauri::command]
pub(crate) async fn explorer_read_file(
    engine: AppState<'_>,
    id: String,
    root_id: String,
    relative: String,
) -> Result<String, String> {
    let root = resolve(engine.inner(), id, root_id).await?;
    tauri::async_runtime::spawn_blocking(move || {
        workspace::read_file(&root.to_string_lossy(), &relative)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub(crate) async fn explorer_read_diff(
    engine: AppState<'_>,
    id: String,
    root_id: String,
    relative: String,
) -> Result<String, String> {
    let root = resolve(engine.inner(), id, root_id).await?;
    workspace_git::read_diff(&root, &relative).await
}

#[tauri::command]
pub(crate) async fn explorer_adjacent_change(
    engine: AppState<'_>,
    id: String,
    root_id: String,
    relative: String,
    direction: String,
) -> Result<Option<String>, String> {
    let root = resolve(engine.inner(), id, root_id).await?;
    let relative = workspace::relative_key(&relative)?;
    let status = git_status(&engine, &root, false).await?;
    let choice = match direction.as_str() {
        "previous" => status
            .changes
            .iter()
            .rev()
            .find(|change| change.path < relative),
        "next" => status.changes.iter().find(|change| change.path > relative),
        _ => return Err("Choose the previous or next change.".into()),
    };
    Ok(choice.map(|change| change.path.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn changed_children_include_deleted_files_and_only_direct_branches() {
        let changes = [
            workspace_git::GitChange {
                path: "other/ignore".into(),
                status: " M".into(),
                repository: ".".into(),
            },
            workspace_git::GitChange {
                path: "src/sub/new.rs".into(),
                status: "??".into(),
                repository: "src/sub".into(),
            },
            workspace_git::GitChange {
                path: "src/old.rs".into(),
                status: " D".into(),
                repository: ".".into(),
            },
        ];
        let children = changed_children("src", &changes);
        assert_eq!(children.len(), 2);
        assert!(children["src/sub"].directory);
        assert_eq!(children["src/old.rs"].status.as_deref(), Some("D"));
        assert!(!children["src/old.rs"].directory);
    }
}

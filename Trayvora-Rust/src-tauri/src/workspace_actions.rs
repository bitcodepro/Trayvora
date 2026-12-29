//! Explicit local actions for a discussion's workspace folder: File Explorer, Git HEAD and Git init.
use crate::{explorer_runtime, workspace, workspace_git, AppState};
use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
};

async fn folder(engine: &AppState<'_>, id: String, root_id: String) -> Result<PathBuf, String> {
    let root = explorer_runtime::resolve(engine.inner(), id, root_id).await?;
    workspace::local_folder(Path::new(&explorer_runtime::display(&root)))
}

async fn git_text(directory: &Path, args: &[&str]) -> Option<String> {
    let args = args.iter().map(OsStr::new).collect::<Vec<_>>();
    let output = workspace_git::git(directory, &args, 2048).await.ok()?;
    let text = String::from_utf8_lossy(&output).trim().to_owned();
    (!text.is_empty()).then_some(text)
}

fn same_folder(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase(),
        _ => false,
    }
}

/// Reads the branch and commit of the repository whose root is `directory` without changing it.
pub(crate) async fn read_git_head(directory: &Path) -> Result<String, String> {
    let directory = workspace::local_folder(directory)?;
    let root = git_text(&directory, &["rev-parse", "--show-toplevel"])
        .await
        .ok_or("This folder is not a Git repository.")?;
    let root =
        workspace::local_folder(Path::new(&root)).map_err(|_| "Select the repository root.")?;
    if !same_folder(&root, &directory) {
        return Err("Select the repository root.".into());
    }
    let branch = git_text(&directory, &["symbolic-ref", "--quiet", "--short", "HEAD"]).await;
    let head = git_text(&directory, &["rev-parse", "--verify", "--quiet", "HEAD"]).await;
    Ok(format!(
        "Branch: {}\nCommit: {}",
        branch.as_deref().unwrap_or("(detached HEAD)"),
        head.as_deref().unwrap_or("(no commit yet)")
    ))
}

/// Creates a Git repository only in an empty local folder.
pub(crate) async fn initialize_empty_repository(directory: &Path) -> Result<(), String> {
    let directory = workspace::local_folder(directory)?;
    if std::fs::read_dir(&directory)
        .map_err(|error| format!("Could not read the folder: {error}"))?
        .next()
        .is_some()
    {
        return Err("Choose an empty folder for the new repository.".into());
    }
    let args = ["init", "--quiet", "--template="].map(OsStr::new);
    workspace_git::git(&directory, &args, 4096)
        .await
        .map_err(|_| "Git could not initialize the empty folder.")?;
    Ok(())
}

#[tauri::command]
pub(crate) async fn open_workspace_folder(
    engine: AppState<'_>,
    id: String,
    root_id: String,
) -> Result<(), String> {
    let directory = folder(&engine, id, root_id).await?;
    #[cfg(windows)]
    {
        let windows = std::env::var_os("SystemRoot")
            .or_else(|| std::env::var_os("windir"))
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .ok_or("Windows folder is unavailable.")?;
        std::process::Command::new(windows.join("explorer.exe"))
            .arg(&directory)
            .spawn()
            .map(drop)
            .map_err(|_| "Could not open the folder in File Explorer.".into())
    }
    #[cfg(not(windows))]
    {
        let _ = directory;
        Err("File Explorer is available on Windows only.".into())
    }
}

#[tauri::command]
pub(crate) async fn workspace_git_head(
    engine: AppState<'_>,
    id: String,
    root_id: String,
) -> Result<String, String> {
    read_git_head(&folder(&engine, id, root_id).await?).await
}

#[tauri::command]
pub(crate) async fn initialize_workspace_git(
    engine: AppState<'_>,
    id: String,
    root_id: String,
) -> Result<String, String> {
    let directory = folder(&engine, id, root_id).await?;
    initialize_empty_repository(&directory).await?;
    read_git_head(&directory).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn initializes_only_an_empty_folder() {
        let folder = tempfile::tempdir().unwrap();
        initialize_empty_repository(folder.path()).await.unwrap();
        let head = read_git_head(folder.path()).await.unwrap();
        assert!(head.contains("no commit yet"), "{head}");
        assert!(head.starts_with("Branch: "), "{head}");
        assert!(initialize_empty_repository(folder.path()).await.is_err());
        // A nested folder is not the repository root.
        let nested = folder.path().join("nested");
        std::fs::create_dir(&nested).unwrap();
        assert_eq!(
            read_git_head(&nested).await.unwrap_err(),
            "Select the repository root."
        );
    }

    #[tokio::test]
    async fn non_empty_folder_and_plain_folder_are_left_unchanged() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join("note.txt"), "keep").unwrap();
        assert_eq!(
            initialize_empty_repository(folder.path())
                .await
                .unwrap_err(),
            "Choose an empty folder for the new repository."
        );
        assert!(!folder.path().join(".git").exists());
        assert!(read_git_head(Path::new(r"\\server\share")).await.is_err());
    }
}

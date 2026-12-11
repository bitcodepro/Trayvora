use serde::Serialize;
use std::{fs, path::PathBuf};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileEntry {
    pub name: String,
    pub path: String,
    pub directory: bool,
    pub size: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
}

/// A local folder on a drive, with no symbolic link or junction in the path or any parent.
/// Network shares and device paths (`\\server\share`, `\\?\C:\`) are rejected.
pub fn local_folder(path: &std::path::Path) -> Result<PathBuf, String> {
    let text = path.to_string_lossy();
    if text.starts_with(r"\\") || text.starts_with("//") || !path.is_absolute() {
        return Err("Choose a local project folder on a drive.".into());
    }
    #[cfg(windows)]
    if !matches!(
        path.components().next(),
        Some(std::path::Component::Prefix(prefix))
            if matches!(prefix.kind(), std::path::Prefix::Disk(_))
    ) {
        return Err("Choose a local project folder on a drive.".into());
    }
    let full =
        std::path::absolute(path).map_err(|_| "Choose a local project folder on a drive.")?;
    for entry in full.ancestors() {
        let metadata = fs::symlink_metadata(entry)
            .map_err(|_| "Choose an existing folder without symbolic links or junctions.")?;
        #[cfg(windows)]
        let reparse = {
            use std::os::windows::fs::MetadataExt;
            metadata.file_attributes() & 0x400 != 0
        };
        #[cfg(not(windows))]
        let reparse = false;
        if reparse || metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err("Choose an existing folder without symbolic links or junctions.".into());
        }
    }
    Ok(full)
}

pub fn relative_key(relative: &str) -> Result<String, String> {
    if relative.is_empty() {
        return Ok(String::new());
    }
    let relative = relative.replace('\\', "/");
    if relative
        .split('/')
        .any(|part| part.is_empty() || part == "." || part == ".." || part.contains([':', '\0']))
    {
        return Err("Use a path relative to the selected workspace.".into());
    }
    Ok(relative)
}

fn resolve(root: &str, relative: &str) -> Result<(PathBuf, PathBuf), String> {
    let base = fs::canonicalize(root).map_err(|e| e.to_string())?;
    let target = fs::canonicalize(base.join(relative_key(relative)?)).map_err(|e| e.to_string())?;
    if !target.starts_with(&base) {
        return Err("Path is outside the selected workspace".into());
    }
    Ok((base, target))
}
pub fn list_files(root: &str, relative: &str) -> Result<Vec<FileEntry>, String> {
    let (base, target) = resolve(root, relative)?;
    let mut entries = Vec::new();
    for entry in fs::read_dir(target).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let metadata = fs::symlink_metadata(entry.path()).map_err(|e| e.to_string())?;
        let name = entry.file_name().to_string_lossy().into_owned();
        #[cfg(windows)]
        let reparse = {
            use std::os::windows::fs::MetadataExt;
            metadata.file_attributes() & 0x400 != 0
        };
        #[cfg(not(windows))]
        let reparse = false;
        if name.eq_ignore_ascii_case(".git") || reparse || metadata.file_type().is_symlink() {
            continue;
        }
        if entries.len() >= 10_000 {
            return Err("This folder exceeds the 10,000 entries display limit.".into());
        }
        entries.push(FileEntry {
            name,
            path: entry
                .path()
                .strip_prefix(&base)
                .map_err(|e| e.to_string())?
                .to_string_lossy()
                .replace('\\', "/"),
            directory: metadata.is_dir(),
            size: metadata.len(),
            status: None,
        });
    }
    entries.sort_by(|a, b| {
        b.directory
            .cmp(&a.directory)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(entries)
}
/// The existing file at `relative` inside `root`, after resolving links.
pub fn resolve_file(root: &str, relative: &str) -> Result<PathBuf, String> {
    let (_, target) = resolve(root, relative)?;
    if !fs::metadata(&target).map_err(|e| e.to_string())?.is_file() {
        return Err("Choose a file to preview.".into());
    }
    Ok(target)
}
pub fn read_file(root: &str, relative: &str) -> Result<String, String> {
    let (_, target) = resolve(root, relative)?;
    if fs::metadata(&target).map_err(|e| e.to_string())?.len() > 2 * 1024 * 1024 {
        return Err("File exceeds the 2 MB preview limit".into());
    }
    fs::read_to_string(target).map_err(|e| format!("Cannot preview this file as text: {e}"))
}
#[cfg(test)]
mod boundary_tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn accepts_existing_workspace_and_normalizes_its_path() {
        let folder = tempfile::tempdir().unwrap();
        let expected = std::path::absolute(folder.path()).unwrap();
        assert_eq!(local_folder(&folder.path().join(".")).unwrap(), expected);
        fs::create_dir(folder.path().join("child")).unwrap();
        assert_eq!(
            local_folder(&folder.path().join("child").join("..")).unwrap(),
            expected
        );
    }

    #[test]
    fn rejects_paths_outside_local_drive() {
        let folder = tempfile::tempdir().unwrap();
        let missing = folder.path().join("missing-project");
        let file = folder.path().join("file.txt");
        fs::write(&file, "x").unwrap();
        for path in [
            r"relative\project",
            r"\\server\project",
            r"\\?\E:\project",
            r"\\?\UNC\server\project",
            r"\\.\C:\project",
            missing.to_str().unwrap(),
            file.to_str().unwrap(),
        ] {
            assert!(local_folder(Path::new(path)).is_err(), "{path}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn rejects_junctions_and_folders_below_them() {
        let folder = tempfile::tempdir().unwrap();
        let target = folder.path().join("target");
        fs::create_dir_all(target.join("inner")).unwrap();
        let link = folder.path().join("link");
        let created = std::process::Command::new("cmd")
            .args(["/d", "/c", "mklink", "/J"])
            .arg(&link)
            .arg(&target)
            .output();
        if !created.is_ok_and(|output| output.status.success()) || !link.exists() {
            eprintln!("Skipping junction test: mklink /J is not permitted here.");
            return;
        }
        assert!(local_folder(&target).is_ok());
        assert!(local_folder(&link).is_err());
        assert!(local_folder(&link.join("inner")).is_err());
        // Removing the junction leaves the target intact.
        fs::remove_dir(&link).unwrap();
        assert!(target.join("inner").is_dir());
    }
}

#[cfg(test)]
mod diff_tests {
    use super::*;
    use crate::workspace_git::read_diff;
    use std::process::Command;

    #[tokio::test]
    async fn rejects_paths_outside_workspace() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        assert!(read_diff(root, "../outside.txt").await.is_err());
        assert!(read_diff(root, folder.path().to_str().unwrap())
            .await
            .is_err());
        assert!(read_diff(root, "").await.is_err());
    }

    #[tokio::test]
    async fn compares_literal_filename_and_tracked_deletion() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let git = |args: &[&str]| {
            let output = Command::new("git")
                .arg("-C")
                .arg(folder.path())
                .args(args)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        };
        git(&["init"]);
        git(&["config", "user.name", "Synthetic fixture"]);
        git(&["config", "user.email", "fixture@example.invalid"]);
        fs::write(folder.path().join("brackets[1].txt"), "Before\n").unwrap();
        fs::write(folder.path().join("brackets1.txt"), "Untouched\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-m", "Synthetic fixture"]);
        fs::write(folder.path().join("brackets[1].txt"), "After\n").unwrap();
        fs::write(folder.path().join("brackets1.txt"), "Other change\n").unwrap();
        let diff = read_diff(root, "brackets[1].txt").await.unwrap();
        assert!(diff.contains("-Before"));
        assert!(diff.contains("+After"));
        assert!(!diff.contains("Other change"));
        fs::remove_file(folder.path().join("brackets[1].txt")).unwrap();
        let deleted = read_diff(root, "brackets[1].txt").await.unwrap();
        assert!(deleted.contains("deleted file mode"));
        assert!(deleted.contains("-Before"));
    }
}

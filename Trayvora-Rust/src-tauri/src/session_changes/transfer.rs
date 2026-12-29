//! Commit a reviewed worktree image without a window between validation and writing.
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Seek, Write},
    path::Path,
};

const CHANGED: &str = "The original file changed or is in use. Refresh and review again.";

#[cfg(windows)]
fn regular_file(file: &File) -> bool {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION},
    };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: file owns the borrowed handle throughout this synchronous call.
    let result = unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) };
    result.is_ok() && info.nNumberOfLinks == 1 && info.dwFileAttributes & 0x410 == 0
}

#[cfg(unix)]
fn regular_file(file: &File) -> bool {
    use std::os::unix::fs::MetadataExt;
    file.metadata().is_ok_and(|m| m.is_file() && m.nlink() == 1)
}

fn write_image(file: &mut File, bytes: &[u8]) -> std::io::Result<()> {
    file.rewind()?;
    file.write_all(bytes)?;
    file.set_len(bytes.len() as u64)?;
    file.sync_all()
}

pub(super) fn commit(
    root: &Path,
    relative: &str,
    before: Option<&str>,
    after: &str,
) -> Result<(), String> {
    if super::read(root, relative)?.as_deref() != before {
        return Err(CHANGED.into());
    }
    let (_, path) = super::workspace_git::selected(root, relative)?;
    let parent = path.parent().ok_or(CHANGED)?;
    if before.is_none() {
        fs::create_dir_all(parent).map_err(|_| CHANGED)?;
    }
    if parent.canonicalize().map_err(|_| CHANGED)? != parent {
        return Err(CHANGED.into());
    }
    let Some(before) = before else {
        // Even if an editor creates this path during the write, never replace it.
        let mut staged = tempfile::NamedTempFile::new_in(parent).map_err(|_| CHANGED)?;
        write_image(staged.as_file_mut(), after.as_bytes())
            .map_err(|_| "Cannot save the new file.")?;
        staged.persist_noclobber(path).map_err(|_| CHANGED)?;
        return Ok(());
    };

    let mut options = OpenOptions::new();
    options.read(true).write(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Deny concurrent writers and rename/delete until verification and
        // commit (including any recovery) are complete. Never follow a link.
        options.share_mode(0).custom_flags(0x0020_0000);
    }
    let mut file = options.open(&path).map_err(|_| CHANGED)?;
    #[cfg(unix)]
    file.try_lock().map_err(|_| CHANGED)?;
    if !regular_file(&file) || path.canonicalize().map_err(|_| CHANGED)? != path {
        return Err(CHANGED.into());
    }
    let mut actual = Vec::new();
    Read::by_ref(&mut file)
        .take(before.len() as u64 + 1)
        .read_to_end(&mut actual)
        .map_err(|_| CHANGED)?;
    if actual != before.as_bytes() {
        return Err(CHANGED.into());
    }
    if write_image(&mut file, after.as_bytes()).is_err() {
        write_image(&mut file, &actual).map_err(|_| {
            "Transfer failed and the original could not be restored. Check the file against HEAD."
        })?;
        return Err("Transfer failed. The original content was restored.".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_file_never_replaces_an_existing_file_or_updates_a_hard_link() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        commit(&root, "src/file.rs", None, "original").unwrap();
        assert!(commit(&root, "src/file.rs", None, "other").is_err());
        let file = root.join("src/file.rs");
        fs::hard_link(&file, root.join("alias.rs")).unwrap();
        assert!(commit(&root, "src/file.rs", Some("original"), "new").is_err());
        assert_eq!(fs::read_to_string(file).unwrap(), "original");
    }
}

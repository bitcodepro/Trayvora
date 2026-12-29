//! Read, compare and write through one handle. Keep it open through any rollback.
use std::{
    fs::{File, OpenOptions},
    io::{self, Seek, Write},
    path::Path,
};

pub(crate) fn open(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Deny access, rename and deletion until commit. Open reparse points
        // themselves so the handle check below can reject them.
        options.share_mode(0).custom_flags(0x0020_0000);
    }
    let file = options.open(path)?;
    #[cfg(unix)]
    file.try_lock().map_err(io::Error::from)?;
    if !regular_file(&file) {
        return Err(io::Error::other("Expected a regular file without links."));
    }
    Ok(file)
}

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

pub(crate) fn write_image(file: &mut File, bytes: &[u8]) -> std::io::Result<()> {
    file.rewind()?;
    file.write_all(bytes)?;
    file.set_len(bytes.len() as u64)?;
    file.sync_all()
}

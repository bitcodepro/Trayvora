//! Explorer folders shared by every discussion without its own working folder: Classic's global
//! `settings\explorer-roots.json`. Classic showed these added folders in each discussion whose
//! workspace was not chosen explicitly and hid them in one with a chosen workspace; removing one
//! removed it everywhere. The list is kept as `explorer-roots.json` in the Trayvora data folder.
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::Mutex,
};

const FILE: &str = "explorer-roots.json";
const LIMIT: u64 = 64_000;
/// Classic's limit for added folders.
pub(crate) const MAX: usize = 12;
static GATE: Mutex<()> = Mutex::new(());

fn file(root: &Path) -> PathBuf {
    root.join(FILE)
}

/// The shared folders; a missing or unreadable list is empty.
pub(crate) fn load(root: &Path) -> Vec<String> {
    let mut bytes = Vec::new();
    let read = fs::File::open(file(root)).and_then(|file| {
        file.take(LIMIT + 1).read_to_end(&mut bytes)?;
        Ok(())
    });
    if read.is_err() || bytes.len() as u64 > LIMIT {
        return Vec::new();
    }
    let mut paths: Vec<String> = serde_json::from_slice(&bytes).unwrap_or_default();
    paths.retain(|path| Path::new(path).is_absolute());
    paths.dedup();
    paths.truncate(MAX);
    paths
}

fn save(root: &Path, paths: &[String]) -> Result<(), String> {
    let path = file(root);
    if paths.is_empty() {
        return match fs::remove_file(&path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.to_string()),
            _ => Ok(()),
        };
    }
    let bytes = serde_json::to_vec(paths).map_err(|error| error.to_string())?;
    let temporary = root.join(format!("{FILE}.{}.tmp", uuid::Uuid::new_v4().simple()));
    let result = fs::write(&temporary, bytes)
        .and_then(|_| crate::storage::retry(|| fs::rename(&temporary, &path)))
        .map_err(|error| error.to_string());
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

/// Removes a shared folder from every discussion. False when it is not shared.
pub(crate) fn remove(root: &Path, id: &str) -> Result<bool, String> {
    let _gate = GATE
        .lock()
        .map_err(|_| "Explorer folders are unavailable.")?;
    let mut paths = load(root);
    let size = paths.len();
    paths.retain(|path| path != id);
    if paths.len() == size {
        return Ok(false);
    }
    save(root, &paths)?;
    Ok(true)
}

/// Adds Classic's global folders (absolute local paths) to the shared list. Folders that are
/// missing, on network shares or reached through links are skipped with a warning.
pub(crate) fn import(root: &Path, legacy: &[String]) -> Result<Vec<String>, String> {
    let _gate = GATE
        .lock()
        .map_err(|_| "Explorer folders are unavailable.")?;
    let mut paths = load(root);
    let mut warnings = Vec::new();
    let mut full = false;
    for path in legacy {
        let shown = crate::explorer_runtime::display(Path::new(path.trim()));
        let candidate = Path::new(&shown);
        let id = if shown.starts_with(r"\\") {
            Err("network shares are not supported".to_owned())
        } else {
            crate::explorer_runtime::folder_id(candidate)
        };
        match id {
            Ok(id) if paths.contains(&id) => {}
            Ok(_) if paths.len() >= MAX => full = true,
            Ok(id) => paths.push(id),
            Err(_) => warnings.push(format!(
                "explorer-roots.json: {} is not an existing local folder and was skipped.",
                path.trim()
            )),
        }
    }
    if full {
        warnings.push(format!(
            "explorer-roots.json: only the first {MAX} shared Explorer folders were kept."
        ));
    }
    save(root, &paths)?;
    Ok(warnings)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_classic_folders_once_and_removes_them_everywhere() {
        let data = tempfile::tempdir().unwrap();
        let work = tempfile::tempdir().unwrap();
        let first = work.path().join("first");
        let second = work.path().join("second");
        fs::create_dir_all(&first).unwrap();
        fs::create_dir_all(&second).unwrap();
        let legacy = vec![
            first.to_string_lossy().into_owned(),
            second.to_string_lossy().into_owned(),
            work.path().join("missing").to_string_lossy().into_owned(),
            r"\\server\share".to_owned(),
        ];
        let warnings = import(data.path(), &legacy).unwrap();
        assert_eq!(warnings.len(), 2);
        assert!(warnings
            .iter()
            .all(|warning| warning.contains("was skipped")));
        let shared = load(data.path());
        assert_eq!(shared.len(), 2);
        // Importing again adds nothing.
        import(data.path(), &legacy).unwrap();
        assert_eq!(load(data.path()), shared);
        assert!(remove(data.path(), &shared[0]).unwrap());
        assert!(!remove(data.path(), &shared[0]).unwrap());
        assert_eq!(load(data.path()), vec![shared[1].clone()]);
        assert!(remove(data.path(), &shared[1]).unwrap());
        assert!(!file(data.path()).exists());
    }

    #[test]
    fn keeps_at_most_the_classic_limit() {
        let data = tempfile::tempdir().unwrap();
        let work = tempfile::tempdir().unwrap();
        let legacy: Vec<String> = (0..MAX + 2)
            .map(|index| {
                let path = work.path().join(format!("folder-{index}"));
                fs::create_dir_all(&path).unwrap();
                path.to_string_lossy().into_owned()
            })
            .collect();
        let warnings = import(data.path(), &legacy).unwrap();
        assert_eq!(load(data.path()).len(), MAX);
        assert!(warnings[0].contains("only the first"));
    }
}

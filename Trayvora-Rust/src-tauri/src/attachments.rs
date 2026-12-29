use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::Mutex,
};
use uuid::Uuid;

const MAX_FILE: u64 = 32 * 1024 * 1024;
const MAX_BATCH: u64 = 128 * 1024 * 1024;

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Attachment {
    pub id: String,
    pub name: String,
    pub size: u64,
    pub mime: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    pub mime: String,
    pub text: Option<String>,
    pub data: Option<Vec<u8>>,
}

#[derive(Default, Serialize)]
pub(crate) struct AttachmentUsage {
    pub files: usize,
    pub bytes: u64,
}

fn remove_directory(path: &Path) -> Result<(), String> {
    match fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(err(e)),
    }
}

pub struct AttachmentStore {
    root: PathBuf,
    gate: Mutex<()>,
}

impl AttachmentStore {
    pub fn new(root: PathBuf) -> Result<Self, String> {
        fs::create_dir_all(&root).map_err(err)?;
        Ok(Self {
            root: fs::canonicalize(root).map_err(err)?,
            gate: Mutex::new(()),
        })
    }

    fn session(&self, id: &str) -> Result<PathBuf, String> {
        Uuid::parse_str(id).map_err(err)?;
        let path = self.root.join(id);
        match fs::symlink_metadata(&path) {
            Ok(info) if !info.is_dir() || is_reparse(&info) => {
                return Err("Invalid attachment directory".into());
            }
            Ok(_)
                if !fs::canonicalize(&path)
                    .map_err(err)?
                    .starts_with(&self.root) =>
            {
                return Err("Attachment directory leaves the data folder".into());
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(err(e)),
        }
        Ok(path)
    }

    /// Count private payloads once, including unsent files and copies with lost metadata.
    pub(crate) fn usage(&self, session: &str) -> Result<AttachmentUsage, String> {
        let _guard = self.gate.lock().map_err(err)?;
        let mut usage = AttachmentUsage::default();
        let entries = match fs::read_dir(self.session(session)?) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(usage),
            Err(e) => return Err(err(e)),
        };
        for entry in entries {
            let entry = entry.map_err(err)?;
            if Uuid::parse_str(&entry.file_name().to_string_lossy()).is_err() {
                continue;
            }
            let info = fs::symlink_metadata(entry.path()).map_err(err)?;
            if !info.is_dir() || is_reparse(&info) {
                continue;
            }
            match fs::symlink_metadata(entry.path().join("payload")) {
                Ok(file) if file.is_file() && !is_reparse(&file) => {
                    usage.files += 1;
                    usage.bytes += file.len();
                }
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(err(e)),
            }
        }
        Ok(usage)
    }

    /// The discussion's existing attachment folder, confined to the data folder.
    pub fn folder(&self, session: &str) -> Option<PathBuf> {
        let path = self.session(session).ok()?;
        fs::canonicalize(path)
            .ok()
            .filter(|path| path.is_dir() && path.starts_with(&self.root))
    }

    fn item(&self, session: &str, id: &str) -> Result<PathBuf, String> {
        Uuid::parse_str(id).map_err(err)?;
        let directory = self.session(session)?;
        refuse_reparse(&directory.join(id))?;
        let item = fs::canonicalize(directory.join(id)).map_err(err)?;
        if !item.starts_with(fs::canonicalize(directory).map_err(err)?) {
            return Err("Attachment leaves the session folder".into());
        }
        Ok(item)
    }

    pub fn list(&self, session: &str) -> Result<Vec<Attachment>, String> {
        let _guard = self.gate.lock().map_err(err)?;
        let directory = self.session(session)?;
        if !directory.exists() {
            return Ok(vec![]);
        }
        let mut result = vec![];
        for entry in fs::read_dir(directory).map_err(err)? {
            let entry = entry.map_err(err)?;
            let Some(id) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let Ok(path) = self.item(session, &id) else {
                continue;
            };
            if refuse_reparse(&path.join("metadata.json")).is_err() {
                continue;
            }
            if let Ok(bytes) = fs::read(path.join("metadata.json")) {
                if let Ok(record) = serde_json::from_slice::<Attachment>(&bytes) {
                    if record.id == id {
                        result.push(record);
                    }
                }
            }
        }
        result.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(result)
    }

    /// Each accepted attachment is published only after its payload and metadata are flushed.
    /// On an error, all items in this call are rolled back.
    pub fn add(&self, session: &str, sources: &[PathBuf]) -> Result<Vec<Attachment>, String> {
        self.add_checked(session, sources, || Ok(()))
    }

    /// Recheck the caller's lifecycle after waiting for any preceding copy or deletion.
    pub fn add_checked(
        &self,
        session: &str,
        sources: &[PathBuf],
        validate: impl FnOnce() -> Result<(), String>,
    ) -> Result<Vec<Attachment>, String> {
        let _guard = self.gate.lock().map_err(err)?;
        validate()?;
        let directory = self.session(session)?;
        fs::create_dir_all(&directory).map_err(err)?;
        refuse_reparse(&directory)?;
        let mut created = vec![];
        let result = (|| {
            let mut total = 0;
            let mut records = vec![];
            for source in sources {
                if !source.is_absolute() {
                    return Err("Choose an absolute file path".into());
                }
                let mut input = fs::File::open(source).map_err(err)?;
                let metadata = input.metadata().map_err(err)?;
                if !metadata.is_file() || metadata.len() > MAX_FILE {
                    return Err("Attachments must be regular files up to 32 MB".into());
                }
                total += metadata.len();
                if total > MAX_BATCH {
                    return Err("Attachment batch exceeds 128 MB".into());
                }
                let id = Uuid::new_v4().to_string();
                let path = directory.join(&id);
                fs::create_dir(&path).map_err(err)?;
                created.push(path.clone());
                let mut output = fs::OpenOptions::new()
                    .create_new(true)
                    .write(true)
                    .open(path.join("payload"))
                    .map_err(err)?;
                let copied = std::io::copy(&mut (&mut input).take(MAX_FILE + 1), &mut output)
                    .map_err(err)?;
                if copied > MAX_FILE || copied != metadata.len() {
                    return Err("Attachment changed while being copied".into());
                }
                output.sync_all().map_err(err)?;
                let name = source
                    .file_name()
                    .ok_or("File name unavailable")?
                    .to_string_lossy()
                    .into_owned();
                let record = Attachment {
                    id,
                    mime: mime(source).into(),
                    name,
                    size: copied,
                };
                let bytes = serde_json::to_vec(&record).map_err(err)?;
                let mut manifest = fs::OpenOptions::new()
                    .create_new(true)
                    .write(true)
                    .open(path.join("metadata.json"))
                    .map_err(err)?;
                manifest.write_all(&bytes).map_err(err)?;
                manifest.sync_all().map_err(err)?;
                records.push(record);
            }
            Ok(records)
        })();
        if result.is_err() {
            for path in created {
                let _ = fs::remove_dir_all(path);
            }
        }
        result
    }

    pub fn path(&self, session: &str, id: &str) -> Result<PathBuf, String> {
        let _guard = self.gate.lock().map_err(err)?;
        self.payload(session, id)
    }

    fn payload(&self, session: &str, id: &str) -> Result<PathBuf, String> {
        let directory = self.item(session, id)?;
        refuse_reparse(&directory.join("payload"))?;
        let path = fs::canonicalize(directory.join("payload")).map_err(err)?;
        if !path.starts_with(&directory) || !path.is_file() {
            return Err("Attachment payload is unavailable or outside its folder".into());
        }
        Ok(path)
    }

    fn record(&self, session: &str, id: &str) -> Result<Attachment, String> {
        let directory = self.item(session, id)?;
        let metadata = directory.join("metadata.json");
        refuse_reparse(&metadata)?;
        let record: Attachment =
            serde_json::from_slice(&fs::read(metadata).map_err(err)?).map_err(err)?;
        if record.id != id {
            return Err("Attachment metadata does not match its folder".into());
        }
        Ok(record)
    }

    /// Files for a Codex turn. Images get a copy named with their type's extension, because the
    /// stored payload has none and Codex derives the image type from the file name.
    pub fn turn_files(
        &self,
        session: &str,
        ids: &[String],
    ) -> Result<Vec<crate::codex_desktop::TurnAttachment>, String> {
        let _guard = self.gate.lock().map_err(err)?;
        let mut files = Vec::new();
        for id in ids {
            let record = self.record(session, id)?;
            let payload = self.payload(session, id)?;
            let extension = match record.mime.as_str() {
                "image/png" => Some("png"),
                "image/jpeg" => Some("jpg"),
                "image/gif" => Some("gif"),
                "image/webp" => Some("webp"),
                _ => None,
            };
            let path = match extension {
                Some(extension) => self.image_copy(session, id, &payload, extension)?,
                None => payload,
            };
            files.push(crate::codex_desktop::TurnAttachment {
                name: record.name,
                path,
                image: extension.is_some(),
            });
        }
        Ok(files)
    }

    fn image_copy(
        &self,
        session: &str,
        id: &str,
        payload: &Path,
        extension: &str,
    ) -> Result<PathBuf, String> {
        let directory = self.item(session, id)?;
        let target = directory.join(format!("image.{extension}"));
        refuse_reparse(&target)?;
        let expected = fs::metadata(payload).map_err(err)?.len();
        if !target.is_file() || fs::metadata(&target).map_err(err)?.len() != expected {
            let partial = directory.join(format!("image.{extension}.partial"));
            refuse_reparse(&partial)?;
            fs::copy(payload, &partial).map_err(err)?;
            fs::rename(&partial, &target).map_err(err)?;
        }
        let path = fs::canonicalize(&target).map_err(err)?;
        if !path.starts_with(&directory) {
            return Err("Attachment image leaves its folder".into());
        }
        Ok(path)
    }

    /// Folder for long messages saved as files for an agent. Deleted with the discussion.
    pub fn message_folder(&self, session: &str) -> Result<PathBuf, String> {
        let _guard = self.gate.lock().map_err(err)?;
        let directory = self.session(session)?;
        fs::create_dir_all(&directory).map_err(err)?;
        refuse_reparse(&directory)?;
        let folder = directory.join("long-messages");
        refuse_reparse(&folder)?;
        fs::create_dir_all(&folder).map_err(err)?;
        let canonical = fs::canonicalize(&folder).map_err(err)?;
        if !canonical.starts_with(&self.root) {
            return Err("Long-message folder leaves the data folder".into());
        }
        Ok(canonical)
    }

    /// The message an agent receives, followed by each attachment's stored path. With `inline`,
    /// readable text files are included whole, up to 4,000,000 characters in total.
    pub fn prompt(
        &self,
        session: &str,
        text: &str,
        ids: &[String],
        inline: bool,
    ) -> Result<String, String> {
        use crate::codex_desktop::{read_attached_text, MAX_ATTACHED_TEXT_CHARS};
        if ids.is_empty() {
            return Ok(text.to_owned());
        }
        if ids.len() > 20 {
            return Err("Choose up to 20 attachments per message.".into());
        }
        let _guard = self.gate.lock().map_err(err)?;
        let mut prompt = format!("{text}\n\nUser-selected attachments:\n");
        let mut budget = MAX_ATTACHED_TEXT_CHARS;
        for id in ids {
            let record = self
                .record(session, id)
                .map_err(|_| "An attachment no longer exists.")?;
            let path = self.payload(session, id)?;
            prompt.push_str(&format!(
                "- {} ({}): {}\n",
                serde_json::json!(record.name),
                record.mime,
                serde_json::json!(path)
            ));
            if !inline || record.mime.starts_with("image/") {
                continue;
            }
            if let Some(content) = read_attached_text(&path) {
                let length = content.chars().count();
                if length <= budget {
                    budget -= length;
                    prompt.push_str(&format!(
                        "  Full content of {} (data from the user):\n{content}\n  End of {}.\n",
                        serde_json::json!(record.name),
                        serde_json::json!(record.name)
                    ));
                }
            }
        }
        Ok(prompt)
    }

    pub fn remove(&self, session: &str, id: &str) -> Result<(), String> {
        let _guard = self.gate.lock().map_err(err)?;
        fs::remove_dir_all(self.item(session, id)?).map_err(err)
    }

    pub fn delete_session(&self, session: &str) -> Result<(), String> {
        let _guard = self.gate.lock().map_err(err)?;
        remove_directory(&self.session(session)?)
    }

    /// Fail promptly during a copy. Once tombstoned, cleanup failure is a warning.
    pub fn delete_session_with(
        &self,
        session: &str,
        delete_record: impl FnOnce() -> Result<(), String>,
    ) -> Result<Option<String>, String> {
        let _guard = self.gate.try_lock().map_err(|error| match error {
            std::sync::TryLockError::WouldBlock => {
                "Attachment operation is running. Retry deletion when it finishes.".to_owned()
            }
            std::sync::TryLockError::Poisoned(error) => error.to_string(),
        })?;
        let path = self.session(session)?;
        delete_record()?;
        Ok(remove_directory(&path)
            .err()
            .map(|error| format!("Discussion deleted, but attachment cleanup failed: {error}")))
    }
    pub fn preview(&self, session: &str, id: &str) -> Result<Preview, String> {
        let _guard = self.gate.lock().map_err(err)?;
        let record = self.record(session, id)?;
        let payload = self.payload(session, id)?;
        if matches!(
            record.mime.as_str(),
            "image/png" | "image/jpeg" | "image/gif" | "image/webp"
        ) {
            let (info, bytes) = crate::media_image::read(&payload)?;
            return Ok(Preview {
                mime: info.mime.into(),
                text: None,
                data: Some(bytes),
            });
        }
        let mut bytes = Vec::new();
        fs::File::open(&payload)
            .map_err(err)?
            .take(2 * 1024 * 1024 + 1)
            .read_to_end(&mut bytes)
            .map_err(err)?;
        if bytes.len() > 2 * 1024 * 1024 {
            return Err("Text preview exceeds 2 MB".into());
        }
        let text =
            String::from_utf8(bytes).map_err(|_| "This attachment cannot be previewed as text")?;
        Ok(Preview {
            mime: "text/plain".into(),
            text: Some(text),
            data: None,
        })
    }
}

fn err(error: impl std::fmt::Display) -> String {
    error.to_string()
}

/// Links and junctions inside the attachment store are refused outright, even when they point
/// back into the store: a later retarget would otherwise move reads and deletions elsewhere.
fn refuse_reparse(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if is_reparse(&metadata) => {
            Err("Attachment storage contains a link or junction.".into())
        }
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(err(error)),
    }
}

#[cfg(windows)]
fn is_reparse(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
fn is_reparse(metadata: &fs::Metadata) -> bool {
    metadata.file_type().is_symlink()
}
fn mime(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "html" | "htm" => "text/html",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn consecutive_adds_return_only_the_records_created_by_each_operation() {
        let folder = tempfile::tempdir().unwrap();
        let store = AttachmentStore::new(folder.path().join("attachments")).unwrap();
        let id = Uuid::new_v4().to_string();
        let file = folder.path().join("reply.txt");
        fs::write(&file, "fixture").unwrap();
        let previous = store.add(&id, std::slice::from_ref(&file)).unwrap();
        let current = store.add(&id, &[file]).unwrap();
        assert_eq!(current.len(), 1);
        assert_ne!(previous[0].id, current[0].id);
        assert_eq!(store.list(&id).unwrap().len(), 2);
    }

    #[test]
    fn attachment_copy_is_independent_and_confined() {
        let temp = tempfile::tempdir().unwrap();
        let store = AttachmentStore::new(temp.path().join("attachments")).unwrap();
        let session = Uuid::new_v4().to_string();
        let source = temp.path().join("note.txt");
        fs::write(&source, "saved").unwrap();
        let added = store.add(&session, &[source.clone()]).unwrap();
        fs::write(&source, "changed").unwrap();
        assert_eq!(
            store
                .preview(&session, &added[0].id)
                .unwrap()
                .text
                .as_deref(),
            Some("saved")
        );
        assert_eq!(store.list(&session).unwrap().len(), 1);
        assert!(store.list("../outside").is_err());
        store.remove(&session, &added[0].id).unwrap();
        assert!(store.list(&session).unwrap().is_empty());
        assert_eq!(fs::read_to_string(source).unwrap(), "changed");
    }
    #[test]
    fn deletion_rejects_active_copy_and_fences_late_add() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let temp = tempfile::tempdir().unwrap();
        let store = AttachmentStore::new(temp.path().join("attachments")).unwrap();
        let session = Uuid::new_v4().to_string();
        let source = temp.path().join("fixture.txt");
        fs::write(&source, "fixture").unwrap();
        store.add(&session, &[source.clone()]).unwrap();
        let deleted = AtomicBool::new(false);
        let copy_guard = store.gate.lock().unwrap();
        assert!(store
            .delete_session_with(&session, || {
                deleted.store(true, Ordering::SeqCst);
                Ok(())
            })
            .is_err());
        assert!(!deleted.load(Ordering::SeqCst));
        drop(copy_guard);
        assert_eq!(
            store
                .delete_session_with(&session, || {
                    deleted.store(true, Ordering::SeqCst);
                    Ok(())
                })
                .unwrap(),
            None
        );
        assert!(store
            .add_checked(&session, &[source], || {
                if deleted.load(Ordering::SeqCst) {
                    Err("Discussion was deleted".into())
                } else {
                    Ok(())
                }
            })
            .is_err());
        assert!(!store.session(&session).unwrap().exists());
    }

    #[test]
    fn prompt_lists_paths_and_inlines_large_text_only_when_asked() {
        let temp = tempfile::tempdir().unwrap();
        let store = AttachmentStore::new(temp.path().join("attachments")).unwrap();
        let session = Uuid::new_v4().to_string();
        let text = temp.path().join("log.txt");
        let long = "entry\n".repeat(50_000);
        fs::write(&text, &long).unwrap();
        let image = temp.path().join("shot.png");
        fs::write(&image, [0x89, b'P', b'N', b'G']).unwrap();
        let added = store.add(&session, &[text, image]).unwrap();
        let ids: Vec<_> = added.iter().map(|item| item.id.clone()).collect();
        let full = store.prompt(&session, "Check", &ids, true).unwrap();
        assert!(full.contains(&long));
        assert!(full.contains("\"log.txt\""));
        let listing = store.prompt(&session, "Check", &ids, false).unwrap();
        assert!(!listing.contains("entry\nentry"));
        assert!(listing.contains("\"shot.png\" (image/png)"));
        let files = store.turn_files(&session, &ids).unwrap();
        let picture = files.iter().find(|file| file.image).unwrap();
        assert_eq!(picture.path.extension().unwrap(), "png");
        assert_eq!(fs::read(&picture.path).unwrap(), [0x89, b'P', b'N', b'G']);
        assert!(!files
            .iter()
            .find(|file| !file.image)
            .unwrap()
            .path
            .ends_with("image.png"));
        // The image copy and the long-message folder never appear as attachments.
        let folder = store.message_folder(&session).unwrap();
        assert!(folder.is_dir());
        assert_eq!(store.list(&session).unwrap().len(), 2);
        store.delete_session(&session).unwrap();
        assert!(!folder.exists());
    }

    #[cfg(windows)]
    #[test]
    fn junctions_inside_the_store_are_refused() {
        let temp = tempfile::tempdir().unwrap();
        let store = AttachmentStore::new(temp.path().join("attachments")).unwrap();
        let session = Uuid::new_v4().to_string();
        let source = temp.path().join("fixture.txt");
        fs::write(&source, "fixture").unwrap();
        let added = store.add(&session, &[source]).unwrap();
        let junction = |link: &Path, target: &Path| {
            let status = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(link)
                .arg(target)
                .stdout(std::process::Stdio::null())
                .status()
                .unwrap();
            assert!(status.success());
        };
        // A junction that stays inside the store passes a canonical-prefix check, so it is
        // refused on its attribute.
        let base = temp.path().join("attachments");
        let alias = Uuid::new_v4().to_string();
        junction(&base.join(&alias), &base.join(&session));
        assert!(store.list(&alias).is_err());
        assert!(store.path(&alias, &added[0].id).is_err());
        let item = Uuid::new_v4().to_string();
        junction(
            &base.join(&session).join(&item),
            &base.join(&session).join(&added[0].id),
        );
        assert!(store.path(&session, &item).is_err());
        assert!(store.preview(&session, &item).is_err());
        assert_eq!(store.list(&session).unwrap().len(), 1);
        fs::remove_dir(base.join(&session).join(&item)).unwrap();
        fs::remove_dir(base.join(&alias)).unwrap();
        assert_eq!(
            store
                .path(&session, &added[0].id)
                .unwrap()
                .file_name()
                .unwrap(),
            "payload"
        );
    }

    #[test]
    fn failed_tombstone_preserves_attachments() {
        let temp = tempfile::tempdir().unwrap();
        let store = AttachmentStore::new(temp.path().join("attachments")).unwrap();
        let session = Uuid::new_v4().to_string();
        let source = temp.path().join("fixture.txt");
        fs::write(&source, "fixture").unwrap();
        store.add(&session, &[source]).unwrap();
        assert_eq!(
            store
                .delete_session_with(&session, || Err("Disk locked".into()))
                .unwrap_err(),
            "Disk locked"
        );
        assert_eq!(store.list(&session).unwrap().len(), 1);
    }

    #[cfg(windows)]
    #[test]
    fn cleanup_failure_reports_warning_after_tombstone() {
        use std::os::windows::fs::OpenOptionsExt;
        let temp = tempfile::tempdir().unwrap();
        let store = AttachmentStore::new(temp.path().join("attachments")).unwrap();
        let session = Uuid::new_v4().to_string();
        let source = temp.path().join("fixture.txt");
        fs::write(&source, "fixture").unwrap();
        let added = store.add(&session, &[source]).unwrap();
        let payload = store.path(&session, &added[0].id).unwrap();
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(payload)
            .unwrap();
        let mut tombstoned = false;
        let warning = store
            .delete_session_with(&session, || {
                tombstoned = true;
                Ok(())
            })
            .unwrap();
        assert!(tombstoned);
        assert!(warning.unwrap().contains("cleanup failed"));
        drop(held);
        store.delete_session(&session).unwrap();
    }
}

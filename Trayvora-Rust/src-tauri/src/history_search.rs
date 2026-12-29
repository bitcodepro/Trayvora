//! Derived, in-memory index. JSON remains authoritative. Never leave an extra
//! searchable history on disk after deletion or after a crash.
use super::{Session, Store};
use crate::discussion_folders::RowIndex;
use rusqlite::{params, Connection};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::Path,
    time::SystemTime,
};
use uuid::Uuid;

type Stamp = [Option<(SystemTime, u64)>; 4];

fn inventory(directory: &Path) -> Result<HashMap<String, Stamp>, String> {
    let mut files: HashMap<String, Stamp> = HashMap::new();
    let mut deleted = HashSet::new();
    for item in fs::read_dir(directory).map_err(|e| e.to_string())? {
        let item = item.map_err(|e| e.to_string())?;
        let path = item.path();
        let Some(id) = path
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| Uuid::parse_str(s).is_ok())
        else {
            continue;
        };
        let index = match path.extension().and_then(|s| s.to_str()) {
            Some("deleted") => {
                deleted.insert(id.to_owned());
                continue;
            }
            Some("json") => 0,
            Some("recovery") => 1,
            Some("backup") => 2,
            Some("stream") => 3,
            _ => continue,
        };
        let meta = match item.metadata() {
            Ok(meta) => meta,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.to_string()),
        };
        let modified = meta.modified().map_err(|e| e.to_string())?;
        files.entry(id.to_owned()).or_default()[index] = Some((modified, meta.len()));
    }
    for key in deleted {
        files.remove(&key);
    }
    Ok(files)
}

pub(super) struct Index {
    db: Connection,
    rows: HashMap<String, (Stamp, i64)>,
}

fn content(chat: &Session) -> String {
    let mut body = chat.title.to_lowercase();
    for m in &chat.messages {
        body.push('\u{1f}');
        body.push_str(&m.content.to_lowercase());
    }
    body.replace('\0', "\u{1f}")
}

impl Index {
    fn open() -> rusqlite::Result<Self> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(
            "PRAGMA temp_store=MEMORY;
            CREATE VIRTUAL TABLE chats USING fts5(id UNINDEXED,title UNINDEXED,
              updated UNINDEXED,body, tokenize='trigram case_sensitive 1',detail=none);",
        )?;
        Ok(Self {
            db,
            rows: HashMap::new(),
        })
    }

    fn refresh(&mut self, store: &Store) -> Result<(), String> {
        let files = inventory(&store.root.join("sessions"))?;
        let txn = self.db.transaction().map_err(|e| e.to_string())?;
        for (id, (stamp, rowid)) in &self.rows {
            if files.get(id) != Some(stamp) {
                txn.execute("DELETE FROM chats WHERE rowid=?1", [rowid])
                    .map_err(|e| e.to_string())?;
            }
        }
        self.rows
            .retain(|id, (stamp, _)| files.get(id) == Some(stamp));
        for (id, stamp) in files {
            if self.rows.contains_key(&id) {
                continue;
            }
            // Take the store lock for just this file, never for the full index build.
            let path = store.session_path(&id)?;
            // Indexing should not clone and retain dozens of recently decoded
            // conversations in the exclusive-lock fallback cache.
            let result = {
                let mut state = store.gate.lock().map_err(|e| e.to_string())?;
                super::read_session(&path, &mut state)
            };
            let Ok(chat) = result else {
                continue;
            };
            txn.execute(
                "INSERT INTO chats(id,title,updated,body) VALUES(?1,?2,?3,?4)",
                params![id, chat.title, chat.updated_at as i64, content(&chat)],
            )
            .map_err(|e| e.to_string())?;
            self.rows.insert(id, (stamp, txn.last_insert_rowid()));
        }
        txn.commit().map_err(|e| e.to_string())
    }

    fn find(&self, query: &str) -> rusqlite::Result<Vec<RowIndex>> {
        let row = |r: &rusqlite::Row<'_>| {
            Ok(RowIndex {
                id: r.get(0)?,
                title: r.get(1)?,
                updated_at: r.get::<_, i64>(2)? as u64,
            })
        };
        let prefix: String = query.chars().take(3).collect();
        if prefix.chars().count() < 3 {
            let mut stmt = self
                .db
                .prepare("SELECT id,title,updated FROM chats WHERE instr(body,?1)>0")?;
            return stmt.query_map([query], row)?.collect();
        }
        // detail=none keeps the index compact. MATCH restricts candidates to
        // a literal trigram and instr verifies the complete Rust-lowercased substring.
        let literal = format!("\"{}\"", prefix.replace('"', "\"\""));
        let mut stmt = self.db.prepare(
            "SELECT id,title,updated FROM chats WHERE chats MATCH ?1 AND instr(body,?2)>0",
        )?;
        let rows = stmt.query_map(params![literal, query], row)?;
        rows.collect()
    }
}

impl Store {
    pub(crate) fn search_rows(&self, query: &str) -> Result<Vec<RowIndex>, String> {
        if query.contains(['\u{1f}', '\0']) {
            return Err("Use exact search".into());
        }
        let mut cache = self.search.lock().map_err(|e| e.to_string())?;
        if cache.is_none() {
            *cache = Some(Index::open().map_err(|e| e.to_string())?);
        }
        let index = cache.as_mut().unwrap();
        if let Err(error) = index.refresh(self) {
            *cache = None;
            return Err(error);
        }
        index.find(query).map_err(|e| e.to_string())
    }
}

// Per-discussion derived metadata. The authoritative record stays in the
// existing JSON/recovery files. A missing, stale or unreadable sidecar is
// rebuilt from just that discussion. No message bodies are needed for the
// sidebar, and opening the application need not populate the search index.
#[derive(serde::Serialize, serde::Deserialize)]
pub(super) struct Sidebar {
    stamp: Stamp,
    interrupted: bool,
    row: Session,
}

fn metadata(chat: &Session, stamp: Stamp) -> Sidebar {
    use crate::queue::Status;
    let interrupted = chat.messages.iter().any(|m| m.status == "running")
        || chat.queue.iter().any(|q| {
            q.status == Status::Running
                || (!chat.queue_paused && matches!(q.status, Status::Queued | Status::Unconfirmed))
        });
    let messages = chat
        .messages
        .iter()
        .filter(|m| {
            m.decision
                .as_ref()
                .is_some_and(|d| d.resolution_post_id.is_none())
        })
        .map(|message| {
            let mut summary = message.clone();
            summary.content = String::new();
            summary.activity = Vec::new();
            summary.activity_details = Vec::new();
            summary
        })
        .collect();
    let queue = chat
        .queue
        .iter()
        .filter(|q| {
            matches!(q.status, Status::NotSent | Status::Unconfirmed) || q.pending_handoff.is_some()
        })
        .map(|entry| {
            let mut summary = entry.clone();
            summary.text = String::new();
            summary.typed = None;
            summary.last_review = None;
            if let Some(handoff) = &mut summary.pending_handoff {
                handoff.task = String::new();
                handoff.answer = String::new();
                handoff.patch = None;
                handoff.brief = None;
            }
            summary
        })
        .collect();
    Sidebar {
        stamp,
        interrupted,
        row: Session {
            id: chat.id.clone(),
            title: chat.title.clone(),
            workspace: chat.workspace.clone(),
            inherited_workspace: chat.inherited_workspace.clone(),
            workspace_from_folder: false,
            explorer_folders: chat.explorer_folders.clone(),
            messages,
            updated_at: chat.updated_at,
            provider_sessions: chat.provider_sessions.clone(),
            route_bindings: chat.route_bindings.clone(),
            desktop_draft: chat.desktop_draft,
            claude_binding: chat.claude_binding.clone(),
            claude_run_profile: chat.claude_run_profile.clone(),
            codex_model: chat.codex_model.clone(),
            codex_effort: chat.codex_effort.clone(),
            claude_model: chat.claude_model.clone(),
            claude_effort: chat.claude_effort.clone(),
            claude_permission_mode: chat.claude_permission_mode.clone(),
            shared_brief: None,
            queue,
            queue_paused: chat.queue_paused,
            draft: None,
            revision: chat.revision,
            parent_room: chat.parent_room.clone(),
            aside_agent: chat.aside_agent.clone(),
            last_visit: None,
            legacy_import_token: None,
            missing_legacy_attachments: chat.missing_legacy_attachments.clone(),
            review_marks: Default::default(),
        },
    }
}

fn read_sidebar(path: &Path, id: &str, stamp: Stamp) -> Option<Sidebar> {
    let bytes = fs::read(path.with_extension("sidebar")).ok()?;
    let meta: Sidebar = serde_json::from_slice(&bytes).ok()?;
    (meta.stamp == stamp && meta.row.id == id).then_some(meta)
}

fn cache_sidebar(path: &Path, meta: &Sidebar) {
    // Best effort only. The durable snapshot has already been synced; avoid
    // adding a second fsync, backup rotation or retry delay for a disposable cache.
    use std::io::Write;
    let Some(dir) = path.parent() else { return };
    let Ok(bytes) = serde_json::to_vec(meta) else {
        return;
    };
    if let Ok(mut file) = tempfile::NamedTempFile::new_in(dir) {
        if file.write_all(&bytes).is_ok() {
            let _ = file.persist(path.with_extension("sidebar"));
        }
    }
}

fn file_stamp(path: &Path) -> Stamp {
    ["json", "recovery", "backup", "stream"].map(|ext| {
        let meta = fs::metadata(path.with_extension(ext)).ok()?;
        Some((meta.modified().ok()?, meta.len()))
    })
}

pub(super) fn checkpoint_snapshot(
    path: &Path,
    id: &str,
    state: &mut super::Observed,
) -> Option<std::sync::Arc<Session>> {
    let cached = state.snapshots.get(id)?;
    let meta = state.sidebar.get(id)?;
    if path.with_extension("deleted").try_exists().ok()?
        || cached.revision != meta.row.revision
        || meta.stamp != file_stamp(path)
    {
        return None;
    }
    state.snapshots.remove(id)
}

pub(super) fn saved(path: &Path, session: &Session, state: &mut super::Observed, checkpoint: bool) {
    let stamp = file_stamp(path);
    let meta = metadata(session, stamp);
    if !checkpoint {
        cache_sidebar(path, &meta);
    }
    state.sidebar.insert(session.id.clone(), meta);
}

impl Store {
    fn sidebar_rows(&self, recovery_only: bool) -> Result<Vec<Session>, String> {
        let files = inventory(&self.root.join("sessions"))?;
        self.gate
            .lock()
            .map_err(|e| e.to_string())?
            .sidebar
            .retain(|id, _| files.contains_key(id));
        let mut rows = Vec::new();
        for (id, stamp) in files {
            let path = self.session_path(&id)?;
            // Never hold the writer lock while walking all discussions. On the
            // first upgrade, only one pre-index discussion is decoded at a time.
            let mut state = self.gate.lock().map_err(|e| e.to_string())?;
            let mut loaded = None;
            if !state
                .sidebar
                .get(&id)
                .is_some_and(|item| item.stamp == stamp)
            {
                if path.with_extension("deleted").exists() {
                    continue;
                }
                let meta = if let Some(item) = read_sidebar(&path, &id, stamp) {
                    item
                } else {
                    let chat = match super::read_session(&path, &mut state) {
                        Ok(chat) => chat,
                        Err(error) => {
                            if !path.with_extension("deleted").exists() {
                                state.warnings.insert(
                                    id.clone(),
                                    format!("Discussion {id} could not be opened. {error}"),
                                );
                            }
                            continue;
                        }
                    };
                    let item = metadata(&chat, stamp);
                    loaded = Some(chat);
                    if file_stamp(&path) == stamp {
                        cache_sidebar(&path, &item);
                    }
                    item
                };
                state.snapshots.remove(&id);
                state.sidebar.insert(id.clone(), meta);
            }
            let meta = &state.sidebar[&id];
            let mut row = if recovery_only {
                if !meta.interrupted {
                    continue;
                }
                match loaded
                    .map(Ok)
                    .unwrap_or_else(|| super::read_session(&path, &mut state))
                {
                    Ok(chat) => chat,
                    Err(error) => {
                        state.warnings.insert(
                            id.clone(),
                            format!("Discussion {id} could not be opened. {error}"),
                        );
                        continue;
                    }
                }
            } else {
                meta.row.clone()
            };
            row.hydrate(&*self.layout.lock().map_err(|e| e.to_string())?)?;
            rows.push(row);
        }
        rows.sort_by(|a, b| {
            b.updated_at
                .cmp(&a.updated_at)
                .then_with(|| a.id.cmp(&b.id))
        });
        Ok(rows)
    }

    pub(crate) fn discussion_index(&self) -> Result<Vec<Session>, String> {
        self.sidebar_rows(false)
    }
    pub(crate) fn sessions_to_recover(&self) -> Result<Vec<Session>, String> {
        self.sidebar_rows(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_sidebar_and_startup_never_decode_indexed_idle_history() {
        use std::time::Instant;
        const CHATS: usize = 128;
        const MESSAGES: usize = 400;
        let tmp = tempfile::tempdir().unwrap();
        let writer = Store::new(tmp.path().to_owned()).unwrap();
        let mut bytes = 0u64;
        for index in 0..CHATS {
            let chat = writer
                .create_session_configured(format!("Discussion {index}"), None, |s| {
                    s.messages = (0..MESSAGES)
                        .map(|n| {
                            crate::message(
                                "assistant",
                                "codex",
                                format!("Synthetic message {n} {}", "x".repeat(160)),
                                "complete",
                            )
                        })
                        .collect();
                })
                .unwrap();
            bytes += fs::metadata(writer.session_path(&chat.id).unwrap())
                .unwrap()
                .len();
        }
        drop(writer);
        let store = Store::new(tmp.path().to_owned()).unwrap();
        let start = Instant::now();
        assert!(store.sessions_to_recover().unwrap().is_empty());
        let cold = start.elapsed();
        let start = Instant::now();
        let rows = store.discussion_index().unwrap();
        let warm = start.elapsed();
        assert_eq!(rows.len(), CHATS);
        assert!(rows.iter().all(|row| row.messages.is_empty()));
        assert_eq!(store.gate.lock().unwrap().history_reads, 0);
        assert!(store.search.lock().unwrap().is_none());
        let response_bytes = serde_json::to_vec(&rows).unwrap().len() as u64;
        eprintln!("{} chats, {} messages: {bytes} B history, {response_bytes} B sidebar; cold recovery scan {cold:?}, warm sidebar {warm:?}, 0 full record reads",rows.len(),CHATS*MESSAGES);
        assert!(response_bytes * 50 < bytes);
        let id = &rows[0].id;
        assert_eq!(store.get_session(id).unwrap().messages.len(), MESSAGES);
        assert_eq!(store.gate.lock().unwrap().history_reads, 1);
    }

    #[test]
    fn invalid_metadata_is_rebuilt_individually_and_removed_on_delete() {
        let tmp = tempfile::tempdir().unwrap();
        let writer = Store::new(tmp.path().to_owned()).unwrap();
        let mut a = writer.create_session("Original".into(), None).unwrap();
        let b = writer.create_session("Unchanged".into(), None).unwrap();
        let path = writer.session_path(&a.id).unwrap();
        let sidebar = path.with_extension("sidebar");
        fs::write(&sidebar, "{").unwrap();
        let store = Store::new(tmp.path().to_owned()).unwrap();
        assert_eq!(store.discussion_index().unwrap().len(), 2);
        assert_eq!(store.gate.lock().unwrap().history_reads, 1);
        // Simulate a legacy process editing only the authoritative record.
        a.title = "Changed by another process".into();
        a.messages.push(crate::message(
            "assistant",
            "codex",
            "partial".into(),
            "running",
        ));
        super::super::write_json(&path, &a).unwrap();
        let updated = store.discussion_index().unwrap();
        assert_eq!(
            updated.iter().find(|s| s.id == a.id).unwrap().title,
            a.title
        );
        assert_eq!(store.gate.lock().unwrap().history_reads, 2);
        assert_eq!(store.discussion_index().unwrap().len(), 2);
        assert_eq!(store.gate.lock().unwrap().history_reads, 2);
        let reopened = Store::new(tmp.path().to_owned()).unwrap();
        let active = reopened.sessions_to_recover().unwrap();
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].messages[0].content, "partial");
        assert_eq!(reopened.gate.lock().unwrap().history_reads, 1);
        store.delete_session(&a.id).unwrap();
        assert!(!sidebar.exists());
        assert_eq!(reopened.discussion_index().unwrap()[0].id, b.id);
    }

    #[test]
    fn checkpoints_preserve_pre_stream_backup_and_final_write_resumes_rotation() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::new(tmp.path().to_owned()).unwrap();
        let id = store.create_session("Working".into(), None).unwrap().id;
        let path = store.session_path(&id).unwrap();
        let backup = path.with_extension("backup");
        store
            .update_session(&id, |s| {
                s.messages.push(crate::message(
                    "assistant",
                    "claude",
                    String::new(),
                    "running",
                ));
                Ok(())
            })
            .unwrap();
        let initial = fs::read(&backup).unwrap();
        let meta = fs::read(path.with_extension("sidebar")).unwrap();
        let baseline = fs::read(&path).unwrap();
        let message_id = store.get_session(&id).unwrap().messages[0].id.clone();
        for _ in 0..4 {
            store
                .checkpoint_session(&id, &message_id, |s| {
                    s.messages[0].content.push('a');
                    Ok(())
                })
                .unwrap();
            assert_eq!(fs::read(&backup).unwrap(), initial);
            assert_eq!(fs::read(&path).unwrap(), baseline);
            assert_eq!(fs::read(path.with_extension("sidebar")).unwrap(), meta);
        }
        let reopened = Store::new(tmp.path().to_owned()).unwrap();
        assert_eq!(
            reopened.sessions_to_recover().unwrap()[0].messages[0].content,
            "aaaa"
        );
        let latest = fs::read(&path).unwrap();
        store
            .update_session_preserving_reply(&id, |s| {
                s.messages[0].status = "complete".into();
                Ok(())
            })
            .unwrap();
        assert_eq!(fs::read(&backup).unwrap(), latest);
        assert!(!path.with_extension("stream").exists());
        assert!(reopened.sessions_to_recover().unwrap().is_empty());
    }

    #[test]
    fn previous_workspace_marker_follows_moves_and_explicit_permissions_survive() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::new(tmp.path().to_owned()).unwrap();
        let chat = store
            .create_session("Legacy".into(), Some("previous".into()))
            .unwrap();
        let mut record = serde_json::to_value(&chat).unwrap();
        record["workspaceFromFolder"] = true.into();
        record["claudePermissionMode"] = "acceptEdits".into();
        super::super::write_json(&store.session_path(&chat.id).unwrap(), &record).unwrap();
        let mut layout = store.initial_layout().unwrap();
        let folder = layout.add("Project", None).unwrap();
        layout.set_workspace(&folder, Some("next".into())).unwrap();
        layout.assign(&chat.id, Some(folder)).unwrap();
        store.commit_layout(&Default::default(), &layout).unwrap();
        let loaded = store.get_session(&chat.id).unwrap();
        assert_eq!(loaded.workspace, None);
        assert_eq!(loaded.effective_workspace(), Some("next"));
        assert_eq!(
            loaded.claude_permission_mode.as_deref(),
            Some("acceptEdits")
        );
        store.save_session(&loaded).unwrap();
        let reopened = Store::new(tmp.path().to_owned()).unwrap();
        assert_eq!(
            reopened.discussion_index().unwrap()[0].effective_workspace(),
            Some("next")
        );
    }

    #[test]
    fn interleaved_progress_and_corrections_survive_compaction() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::new(tmp.path().to_owned()).unwrap();
        let initial = store
            .create_session_configured("Pair".into(), None, |s| {
                for agent in ["codex", "claude"] {
                    s.messages
                        .push(crate::message("assistant", agent, String::new(), "running"));
                }
            })
            .unwrap();
        let id = &initial.id;
        let a = &initial.messages[0].id;
        let b = &initial.messages[1].id;
        let journal = store.session_path(id).unwrap().with_extension("stream");
        let (reader, ()) = store
            .checkpoint_session(id, a, |s| {
                s.messages[0].content = "first".into();
                Ok(())
            })
            .unwrap();
        store
            .checkpoint_session(id, b, |s| {
                s.messages[1].content = "second".into();
                Ok(())
            })
            .unwrap();
        assert!(reader.messages[1].content.is_empty());
        let pending = fs::read(&journal).unwrap();
        store
            .update_session_preserving_reply(id, |s| {
                assert_eq!(s.messages[0].content, "first");
                assert_eq!(s.messages[1].content, "second");
                s.messages.insert(
                    1,
                    crate::message("user", "claude", "correction".into(), "unconfirmed"),
                );
                Ok(())
            })
            .unwrap();
        assert!(!journal.exists());
        // Simulate a restart between snapshot commit and journal cleanup.
        fs::write(&journal, pending).unwrap();
        store
            .checkpoint_session(id, b, |s| {
                s.messages[2].content = "replacement".into();
                Ok(())
            })
            .unwrap();
        store
            .checkpoint_session(id, a, |s| {
                s.messages[0].content.push_str(" suffix");
                Ok(())
            })
            .unwrap();
        let reopened = Store::new(tmp.path().to_owned()).unwrap();
        let restored = reopened.get_session(id).unwrap();
        assert_eq!(restored.revision, 5);
        assert_eq!(restored.messages[0].content, "first suffix");
        assert_eq!(restored.messages[1].content, "correction");
        assert_eq!(restored.messages[2].content, "replacement");
        assert!(reopened.history_warnings().unwrap().is_empty());
    }

    #[test]
    fn large_stream_appends_only_reply_deltas_and_restores_after_torn_tail() {
        use std::{io::Write, time::Instant};
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::new(tmp.path().to_owned()).unwrap();
        let id = store
            .create_session_configured("Large".into(), None, |s| {
                for n in 0..10_000 {
                    s.messages.push(crate::message(
                        "assistant",
                        "codex",
                        format!("Message {n} {}", "z".repeat(1024)),
                        "complete",
                    ));
                }
                s.messages.push(crate::message(
                    "assistant",
                    "claude",
                    String::new(),
                    "running",
                ));
            })
            .unwrap()
            .id;
        let path = store.session_path(&id).unwrap();
        let reply_id = store
            .get_session(&id)
            .unwrap()
            .messages
            .last()
            .unwrap()
            .id
            .clone();
        let reads = store.gate.lock().unwrap().history_reads;
        let text = "あ".repeat(500);
        let before = fs::metadata(&path).unwrap();
        let start = Instant::now();
        for _ in 0..12 {
            store
                .checkpoint_session(&id, &reply_id, |session| {
                    session.messages.last_mut().unwrap().content.push_str(&text);
                    session
                        .provider_sessions
                        .insert("claude".into(), "thread-id".into());
                    session
                        .route_bindings
                        .insert("claude".into(), "binding".into());
                    Ok(())
                })
                .unwrap();
        }
        let elapsed = start.elapsed();
        let journal = path.with_extension("stream");
        let appended = fs::metadata(&journal).unwrap().len();
        eprintln!("10,001 messages, {} B history, 12 checkpoints: {appended} B journal in {elapsed:?}, 0 full reads, 0 snapshot rewrites",before.len());
        assert_eq!(store.gate.lock().unwrap().history_reads, reads);
        assert_eq!(
            fs::metadata(&path).unwrap().modified().unwrap(),
            before.modified().unwrap()
        );
        assert!(!path.with_extension("backup").exists());
        assert!(appended < 60_000);
        fs::OpenOptions::new()
            .append(true)
            .open(&journal)
            .unwrap()
            .write_all(b"\n{\"revision\":")
            .unwrap();
        let reopened = Store::new(tmp.path().to_owned()).unwrap();
        let restored = reopened.get_session(&id).unwrap();
        assert_eq!(restored.messages.last().unwrap().content, text.repeat(12));
        assert_eq!(restored.provider_sessions["claude"], "thread-id");
        assert_eq!(restored.route_bindings["claude"], "binding");
        assert_eq!(restored.revision, 12);
        assert!(!reopened.history_warnings().unwrap().is_empty());
        reopened.delete_session(&id).unwrap();
        assert!(!journal.exists());
        assert!(store
            .checkpoint_session(&id, &reply_id, |_| Ok(()))
            .is_err());
        assert!(!journal.exists());
    }

    #[test]
    fn fts_supports_literal_partial_search_and_refreshes_stale_rows() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::new(tmp.path().to_owned()).unwrap();
        let chat = store
            .create_session("Проверка \"abc\" * ?? café".into(), None)
            .unwrap();
        for q in ["п", "ка", "ровер", "\"abc\"", " * ", "??", "afé"] {
            let hits = store.search_rows(q).unwrap();
            assert_eq!(hits.len(), 1, "{q}");
            assert_eq!(hits[0].id, chat.id);
        }
        store
            .update_session(&chat.id, |s| {
                s.title = "Updated".into();
                s.messages.push(crate::message(
                    "assistant",
                    "codex",
                    "Reply only".into(),
                    "complete",
                ));
                Ok(())
            })
            .unwrap();
        assert!(store.search_rows("abc").unwrap().is_empty());
        assert_eq!(store.search_rows("reply").unwrap().len(), 1);
        assert!(store.search_rows("updatedreply").unwrap().is_empty());
        store.delete_session(&chat.id).unwrap();
        assert!(store.search_rows("reply").unwrap().is_empty());
    }
}

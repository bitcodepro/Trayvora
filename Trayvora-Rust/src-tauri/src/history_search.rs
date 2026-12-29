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

type Stamp = [Option<(SystemTime, u64)>; 3];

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
            _ => continue,
        };
        let meta = item.metadata().map_err(|e| e.to_string())?;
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
            let Ok(chat) = store.get_session(&id) else {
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

#[cfg(test)]
mod tests {
    use super::*;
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

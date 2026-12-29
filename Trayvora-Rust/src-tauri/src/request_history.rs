//! Request history (C# `RequestHistory` + `HistoryWindow`): every request with its saved answer, tool
//! activity and final status, per chat (a discussion here, or an imported Classic chat).
//!
//! The SQLite schema is the Classic one (`history\history.db`, versions 1–3) plus a `message_id`
//! column (version 4) and ID-only deletion markers (version 5). One process owns
//! the folder through an exclusive `history.lock`; requests it left running are recovered as
//! `Unknown` by the next owner.
use crate::{AppState, Engine};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

const VERSION: i64 = 5;
const KEEP_PER_CHAT: i64 = 200;
const CLASSIC_LIMIT: u64 = 1024 * 1024 * 1024;
const ABANDONED: &str = "Trayvora closed before recording the final status.";
const CLASSIC_ABANDONED: &str = "Trayvora Classic closed before recording the final status.";
/// Imported Classic chats keep their own IDs and get this title prefix.
pub(crate) const CLASSIC_PREFIX: &str = "Classic · ";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Status {
    Running,
    Completed,
    Interrupted,
    Cancelled,
    Failed,
    Unknown,
}

impl Status {
    fn as_str(self) -> &'static str {
        match self {
            Status::Running => "Running",
            Status::Completed => "Completed",
            Status::Interrupted => "Interrupted",
            Status::Cancelled => "Cancelled",
            Status::Failed => "Failed",
            Status::Unknown => "Unknown",
        }
    }
    fn parse(value: &str) -> Self {
        match value {
            "Running" => Status::Running,
            "Completed" => Status::Completed,
            "Interrupted" => Status::Interrupted,
            "Cancelled" => Status::Cancelled,
            "Failed" => Status::Failed,
            _ => Status::Unknown,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub id: String,
    pub started: i64,
    pub status: Status,
    pub preview: String,
    pub chat_id: Option<String>,
    pub chat_title: Option<String>,
    pub message_id: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Details {
    pub summary: Summary,
    pub finished: Option<i64>,
    pub prompt: String,
    pub answer: String,
    pub detail: Option<String>,
    pub tool_summary: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Conversation {
    pub id: String,
    pub title: String,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Imported {
    pub requests: usize,
    pub chats: usize,
}

struct Open {
    connection: Connection,
    _lease: fs::File,
}

#[derive(Default)]
struct State {
    open: Option<Open>,
    // Keep failed purges ahead of subsequent reads, even when acquiring the
    // history lease failed. Durable session tombstones repopulate this on boot.
    pending: BTreeSet<String>,
}

pub struct RequestHistory {
    directory: PathBuf,
    state: Mutex<State>,
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|time| time.as_millis() as i64)
        .unwrap_or_default()
}

fn text(error: rusqlite::Error) -> String {
    error.to_string()
}

/// An exclusive handle: a second owner of the folder fails until the first one exits.
fn exclusive(path: &Path, create: bool) -> std::io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.read(true).write(create).create(create);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(0);
    }
    options.open(path)
}

/// Brings any Classic or Rust history database to the current schema and recovers requests that
/// were still running when the previous owner exited.
fn migrate(connection: &mut Connection, abandoned: &str) -> rusqlite::Result<()> {
    let transaction = connection.transaction()?;
    let version: i64 = transaction.query_row("PRAGMA user_version;", [], |row| row.get(0))?;
    if version > VERSION {
        return Err(rusqlite::Error::InvalidQuery);
    }
    if version < 1 {
        transaction.execute_batch(
            "CREATE TABLE requests (
                id TEXT NOT NULL PRIMARY KEY,
                started_ms INTEGER NOT NULL,
                finished_ms INTEGER,
                status TEXT NOT NULL,
                prompt TEXT NOT NULL,
                answer TEXT NOT NULL,
                detail TEXT
            );
            CREATE INDEX requests_recency ON requests (started_ms DESC);
            PRAGMA user_version = 1;",
        )?;
    }
    if version < 2 {
        transaction.execute_batch(
            "ALTER TABLE requests ADD COLUMN tool_summary TEXT NOT NULL DEFAULT '';
            PRAGMA user_version = 2;",
        )?;
    }
    if version < 3 {
        transaction.execute_batch(
            "CREATE TABLE chats (
                id TEXT NOT NULL PRIMARY KEY,
                title TEXT NOT NULL,
                active INTEGER NOT NULL DEFAULT 0
            );
            ALTER TABLE requests ADD COLUMN chat_id TEXT;
            ALTER TABLE requests ADD COLUMN local_git INTEGER NOT NULL DEFAULT 0;
            CREATE INDEX requests_chat ON requests (chat_id, started_ms DESC);
            PRAGMA user_version = 3;",
        )?;
        // Classic shows the requests of its first chat under this name.
        if version >= 1 {
            transaction.execute(
                "INSERT INTO chats (id, title, active)
                 VALUES ('00000000-0000-0000-0000-000000000000', 'Existing Codex chat', 1);",
                [],
            )?;
        }
    }
    if version < 4 {
        transaction.execute_batch(
            "ALTER TABLE requests ADD COLUMN message_id TEXT;
            PRAGMA user_version = 4;",
        )?;
    }
    if version < 5 {
        transaction.execute_batch(
            "CREATE TABLE deleted_classic_requests (id TEXT NOT NULL PRIMARY KEY) WITHOUT ROWID;
             CREATE TABLE deleted_discussions (id TEXT NOT NULL PRIMARY KEY) WITHOUT ROWID;
             PRAGMA user_version = 5;",
        )?;
    }
    transaction.execute(
        "UPDATE requests SET status = 'Unknown', finished_ms = ?1, detail = ?2
         WHERE status = 'Running';",
        params![now(), abandoned],
    )?;
    transaction.commit()
}

fn read_summary(row: &rusqlite::Row<'_>) -> rusqlite::Result<Summary> {
    let preview: String = row.get(3)?;
    Ok(Summary {
        id: row.get(0)?,
        started: row.get(1)?,
        status: Status::parse(&row.get::<_, String>(2)?),
        preview: preview.replace("\r\n", " ").replace(['\r', '\n'], " "),
        chat_id: row.get(4)?,
        chat_title: row.get(5)?,
        message_id: row.get(6)?,
    })
}

const COLUMNS: &str =
    "requests.id, started_ms, status, substr(prompt, 1, 96), chat_id, chats.title, message_id";
const FROM: &str = "FROM requests LEFT JOIN chats ON chats.id = requests.chat_id
    WHERE NOT EXISTS (SELECT 1 FROM temp.pending_purge WHERE id = requests.chat_id)";

// Publish the mask separately from the main transaction. If the database
// rejects a DELETE, History can still serve other chats without exposing
// pending rows. On restart, .deleted files rebuild this temporary table.
fn mask_pending(connection: &mut Connection, pending: &BTreeSet<String>) -> rusqlite::Result<()> {
    let tx = connection.transaction()?;
    {
        let mut mark = tx.prepare(
            "INSERT OR IGNORE INTO temp.pending_purge (id)
             SELECT ?1 WHERE NOT EXISTS (SELECT 1 FROM main.deleted_discussions WHERE id = ?1)",
        )?;
        for id in pending {
            mark.execute([id])?;
        }
    }
    tx.commit()
}

impl RequestHistory {
    pub fn new(directory: impl Into<PathBuf>) -> Self {
        Self {
            directory: directory.into(),
            state: Mutex::new(State::default()),
        }
    }

    /// Only callers with committed session tombstones can schedule a purge.
    /// The complete batch is retried as one transaction after a lock or I/O failure.
    pub(crate) fn purge_discussions(&self, ids: &[String]) -> Result<(), String> {
        if ids.is_empty() {
            return Ok(());
        }
        self.state
            .lock()
            .map_err(|_| "Request history is unavailable.")?
            .pending
            .extend(ids.iter().cloned());
        self.with(|db| {
            let tx = db.transaction()?;
            // Includes prompts, answers, tool summaries and unfinished requests.
            tx.execute_batch(
                "DELETE FROM main.requests WHERE chat_id IN (SELECT id FROM temp.pending_purge);
                 DELETE FROM main.chats WHERE id IN (SELECT id FROM temp.pending_purge);
                 INSERT OR IGNORE INTO main.deleted_discussions SELECT id FROM temp.pending_purge;
                 DELETE FROM temp.pending_purge;",
            )?;
            tx.commit()
        })
    }

    fn with<T>(
        &self,
        action: impl FnOnce(&mut Connection) -> rusqlite::Result<T>,
    ) -> Result<T, String> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| "Request history is unavailable.".to_owned())?;
        if state.open.is_none() {
            fs::create_dir_all(&self.directory).map_err(|error| error.to_string())?;
            let lease = exclusive(&self.directory.join("history.lock"), true).map_err(|error| {
                format!("Request history is in use by another Trayvora: {error}")
            })?;
            let mut connection =
                Connection::open(self.directory.join("history.db")).map_err(text)?;
            connection
                .busy_timeout(Duration::from_secs(3))
                .map_err(text)?;
            migrate(&mut connection, ABANDONED).map_err(|error| match error {
                rusqlite::Error::InvalidQuery => {
                    "The request history was created by a newer Trayvora version.".to_owned()
                }
                error => error.to_string(),
            })?;
            connection.execute_batch(
                "CREATE TEMP TABLE pending_purge (id TEXT NOT NULL PRIMARY KEY) WITHOUT ROWID;
                 CREATE TEMP VIEW removed_discussions AS
                    SELECT id FROM main.deleted_discussions UNION ALL SELECT id FROM temp.pending_purge;",
            ).map_err(text)?;
            state.open = Some(Open {
                connection,
                _lease: lease,
            });
        }
        let State { open, pending } = &mut *state;
        let open = open.as_mut().expect("opened above");
        if !pending.is_empty() {
            mask_pending(&mut open.connection, pending).map_err(text)?;
            pending.clear();
        }
        action(&mut open.connection).map_err(text)
    }

    /// Chats, newest first, and the one selected last.
    pub fn conversations(&self) -> Result<(Vec<Conversation>, Option<String>), String> {
        self.with(|connection| {
            let mut statement = connection.prepare(
                "SELECT id, title, active FROM chats
                    WHERE id NOT IN (SELECT id FROM temp.pending_purge) ORDER BY rowid DESC;",
            )?;
            let mut chats = Vec::new();
            let mut active = None;
            let rows = statement.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, bool>(2)?,
                ))
            })?;
            for row in rows {
                let (id, title, selected) = row?;
                if selected {
                    active = Some(id.clone());
                }
                chats.push(Conversation { id, title });
            }
            Ok((chats, active))
        })
    }

    pub fn add_conversation(&self, id: &str, title: &str) -> Result<(), String> {
        self.with(|connection| {
            connection.execute(
                "INSERT OR IGNORE INTO chats (id, title)
                 SELECT ?1, ?2 WHERE NOT EXISTS (SELECT 1 FROM temp.removed_discussions WHERE id = ?1);",
                params![id, title],
            )?;
            Ok(())
        })
    }

    /// Adds a discussion as a chat or follows its new title.
    pub fn name_conversation(&self, id: &str, title: &str) -> Result<(), String> {
        self.with(|connection| {
            connection.execute(
                "INSERT INTO chats (id, title)
                 SELECT ?1, ?2 WHERE NOT EXISTS (SELECT 1 FROM temp.removed_discussions WHERE id = ?1)
                 ON CONFLICT(id) DO UPDATE SET title = excluded.title WHERE title <> excluded.title;",
                params![id, title],
            )?;
            Ok(())
        })
    }

    pub fn select_conversation(&self, id: &str) -> Result<(), String> {
        let changed = self.with(|connection| {
            connection.execute(
                "UPDATE chats SET active = (id = ?1) WHERE EXISTS (SELECT 1 FROM chats WHERE id = ?1)
                 AND NOT EXISTS (SELECT 1 FROM temp.pending_purge WHERE id = ?1);",
                params![id],
            )
        })?;
        if changed == 0 {
            return Err("Chat not found.".into());
        }
        Ok(())
    }

    pub fn start(&self, prompt: &str, chat: Option<&str>) -> Result<String, String> {
        self.start_message(prompt, chat, None)
    }

    pub fn start_message(
        &self,
        prompt: &str,
        chat: Option<&str>,
        message: Option<&str>,
    ) -> Result<String, String> {
        let id = Uuid::new_v4().to_string();
        // The local_git column stays for databases and Classic imports that have it; new requests
        // never use the removed direct Git route.
        self.with(|connection| {
            connection.execute(
                "INSERT INTO requests (id, started_ms, status, prompt, answer, chat_id, message_id)
                 SELECT ?1, ?2, 'Running', ?3, '', ?4, ?5
                 WHERE NOT EXISTS (SELECT 1 FROM temp.removed_discussions WHERE id = ?4);",
                params![id, now(), prompt, chat, message],
            )
        })
        .and_then(|count| {
            if count == 0 {
                Err("Discussion was deleted.".to_owned())
            } else {
                Ok(())
            }
        })?;
        Ok(id)
    }

    /// Records the final status once; later calls for the same request change nothing.
    /// Keeps the newest 200 finished requests of the request's chat.
    pub fn finish(
        &self,
        id: &str,
        status: Status,
        answer: &str,
        detail: Option<&str>,
        tool_summary: &str,
    ) -> Result<(), String> {
        if status == Status::Running {
            return Err("A final status is required.".into());
        }
        self.with(|connection| {
            let transaction = connection.transaction()?;
            let changed = transaction.execute(
                "UPDATE requests SET status = ?1, answer = ?2, detail = ?3, tool_summary = ?4, finished_ms = ?5
                 WHERE id = ?6 AND status = 'Running';",
                params![status.as_str(), answer, detail, tool_summary, now(), id],
            )?;
            if changed == 0 {
                return transaction.commit();
            }
            transaction.execute(
                "DELETE FROM requests WHERE status <> 'Running' AND rowid IN
                  (SELECT old.rowid FROM requests AS old
                   WHERE old.status <> 'Running' AND old.chat_id IS
                     (SELECT chat_id FROM requests WHERE id = ?1)
                   ORDER BY old.started_ms DESC, old.rowid DESC LIMIT -1 OFFSET ?2);",
                params![id, KEEP_PER_CHAT],
            )?;
            transaction.commit()
        })
    }

    /// The newest 200 requests of one chat, or of all chats.
    #[cfg(test)]
    pub fn recent(&self, chat: Option<&str>) -> Result<Vec<Summary>, String> {
        self.recent_filtered(chat, false)
    }

    fn recent_filtered(
        &self,
        chat: Option<&str>,
        errors_only: bool,
    ) -> Result<Vec<Summary>, String> {
        self.with(|connection| {
            let mut statement = connection.prepare(&format!(
                "SELECT {COLUMNS} {FROM} AND (?1 IS NULL OR chat_id = ?1)
                 AND (NOT ?2 OR status NOT IN ('Running', 'Completed', 'Interrupted', 'Cancelled'))
                 ORDER BY started_ms DESC, requests.rowid DESC LIMIT 200;"
            ))?;
            let rows = statement.query_map(params![chat, errors_only], read_summary)?;
            let summaries = rows.collect();
            summaries
        })
    }

    pub fn find(&self, id: &str) -> Result<Option<Details>, String> {
        self.with(|connection| {
            connection
                .query_row(
                    &format!(
                        "SELECT {COLUMNS}, finished_ms, prompt, answer, detail, tool_summary
                         {FROM} AND requests.id = ?1;"
                    ),
                    params![id],
                    |row| {
                        Ok(Details {
                            summary: read_summary(row)?,
                            finished: row.get(7)?,
                            prompt: row.get(8)?,
                            answer: row.get(9)?,
                            detail: row.get(10)?,
                            tool_summary: row.get(11)?,
                        })
                    },
                )
                .optional()
        })
    }

    /// Deletes a finished request. A running request stays until it finishes.
    pub fn delete(&self, id: &str) -> Result<(), String> {
        self.with(|connection| {
            let tx = connection.transaction()?;
            // Classic requests have no discussion message ID, including pre-v4 imports.
            // Record only explicit deletions, never running or automatically pruned entries.
            tx.execute(
                "INSERT OR IGNORE INTO deleted_classic_requests (id)
                 SELECT id FROM requests WHERE id = ?1 AND status <> 'Running' AND message_id IS NULL;",
                params![id],
            )?;
            tx.execute(
                "DELETE FROM requests WHERE id = ?1 AND status <> 'Running';",
                params![id],
            )?;
            tx.commit()
        })
    }

    /// Copies the requests and chats of a Classic `history` folder. Requests already here are kept;
    /// importing again adds only what is new. Classic chats are listed with the `Classic · ` prefix.
    pub fn import_classic(&self, classic: &Path) -> Result<Imported, String> {
        let source = classic.join("history.db");
        let metadata = fs::symlink_metadata(&source)
            .map_err(|_| "history: the Classic request history database was not found.")?;
        if crate::legacy_catalog::reparse(&metadata)
            || !metadata.is_file()
            || metadata.len() > CLASSIC_LIMIT
        {
            return Err("history: history.db is not a plain database file up to 1 GB.".into());
        }
        // Classic holds history.lock exclusively while it runs; hold it while copying.
        let lock = classic.join("history.lock");
        let _classic_lease = match exclusive(&lock, false) {
            Ok(file) => Some(file),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(_) => return Err(
                "history: close Trayvora Classic, then import again to copy its request history."
                    .into(),
            ),
        };
        fs::create_dir_all(&self.directory).map_err(|error| error.to_string())?;
        let scratch = tempfile::Builder::new()
            .prefix("classic-import-")
            .tempdir_in(&self.directory)
            .map_err(|error| error.to_string())?;
        let copy = scratch.path().join("history.db");
        fs::copy(&source, &copy).map_err(|error| error.to_string())?;
        // A journal left by an interrupted Classic write is rolled back in the copy.
        for suffix in ["-journal", "-wal", "-shm"] {
            let extra = classic.join(format!("history.db{suffix}"));
            if fs::symlink_metadata(&extra).is_ok_and(|meta| meta.is_file()) {
                fs::copy(&extra, scratch.path().join(format!("history.db{suffix}")))
                    .map_err(|error| error.to_string())?;
            }
        }
        {
            let mut classic = Connection::open(&copy).map_err(text)?;
            let version: i64 = classic
                .query_row("PRAGMA user_version;", [], |row| row.get(0))
                .map_err(|_| "history: history.db is not a readable SQLite database.")?;
            if !(1..=3).contains(&version) {
                return Err(if version == 0 {
                    "history: the Classic request history is empty.".into()
                } else {
                    "history: history.db was created by a newer Trayvora Classic.".into()
                });
            }
            migrate(&mut classic, CLASSIC_ABANDONED).map_err(text)?;
        }
        let path = copy
            .to_str()
            .ok_or("history: the import folder path cannot be used.")?
            .to_owned();
        let result = self.with(|connection| {
            connection.execute("ATTACH DATABASE ?1 AS classic;", params![path])?;
            let result = (|| {
                let transaction = connection.transaction()?;
                let chats = transaction.execute(
                    "INSERT OR IGNORE INTO main.chats (id, title, active)
                     SELECT id, ?1 || title, 0 FROM classic.chats AS c
                     WHERE NOT EXISTS (SELECT 1 FROM temp.removed_discussions WHERE id = c.id);",
                    params![CLASSIC_PREFIX],
                )?;
                let requests = transaction.execute(
                    "INSERT OR IGNORE INTO main.requests
                       (id, started_ms, finished_ms, status, prompt, answer, detail, tool_summary, chat_id, local_git, message_id)
                     SELECT id, started_ms, finished_ms, status, prompt, answer, detail, tool_summary, chat_id, local_git, NULL
                     FROM classic.requests AS r
                     WHERE NOT EXISTS (SELECT 1 FROM main.deleted_classic_requests WHERE id = r.id)
                       AND NOT EXISTS (SELECT 1 FROM temp.removed_discussions WHERE id = r.chat_id);",
                    [],
                )?;
                transaction.commit()?;
                Ok(Imported { requests, chats })
            })();
            connection.execute("DETACH DATABASE classic;", [])?;
            result
        });
        drop(scratch);
        result
    }
}

static OPEN: Mutex<BTreeMap<PathBuf, Arc<RequestHistory>>> = Mutex::new(BTreeMap::new());

/// The history of a Trayvora data folder, kept open for the life of the process.
pub(crate) fn shared(data_root: &Path) -> Result<Arc<RequestHistory>, String> {
    let mut open = OPEN
        .lock()
        .map_err(|_| "Request history is unavailable.".to_owned())?;
    Ok(open
        .entry(data_root.to_owned())
        .or_insert_with(|| Arc::new(RequestHistory::new(data_root.join("history"))))
        .clone())
}

/// Closes a data folder's history so its files can be removed.
#[cfg(test)]
pub(crate) fn close(data_root: &Path) {
    if let Ok(mut open) = OPEN.lock() {
        open.remove(data_root);
    }
}

/// Where Classic keeps its request history: `<app>\history`, beside `settings`.
pub(crate) fn classic_folder(settings: &Path) -> Option<PathBuf> {
    [
        Some(settings.join("history")),
        settings.parent().map(|parent| parent.join("history")),
    ]
    .into_iter()
    .flatten()
    .find(|folder| folder.join("history.db").is_file())
}

fn agent_name(agent: &str) -> &str {
    match agent {
        "codex" => "Codex",
        "claude" => "Claude",
        other => other,
    }
}

/// The answer, detail and tool activity recorded for a finished discussion request.
pub(crate) fn outcome(
    replies: &[&crate::storage::Message],
    status: crate::queue::Status,
) -> (Status, String, Option<String>, String) {
    use crate::queue::Status as Queue;
    let several = replies.len() > 1;
    let label = |reply: &crate::storage::Message| {
        if several {
            format!("{}: ", agent_name(&reply.agent))
        } else {
            String::new()
        }
    };
    let answer = replies
        .iter()
        .filter(|reply| !reply.content.trim().is_empty())
        .map(|reply| {
            if several {
                format!("{}:\n{}", agent_name(&reply.agent), reply.content)
            } else {
                reply.content.clone()
            }
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    let tools = replies
        .iter()
        .flat_map(|reply| {
            reply
                .activity_details
                .iter()
                .map(move |step| format!("{}{} · {}", label(reply), step.label, step.status))
        })
        .collect::<Vec<_>>()
        .join("\n");
    let mut details: Vec<String> = replies
        .iter()
        .filter_map(|reply| {
            reply.error.as_deref().map(|error| {
                format!(
                    "{}{}",
                    label(reply),
                    crate::agent_activity::sanitize(error, 400)
                )
            })
        })
        .collect();
    let status = match status {
        Queue::Complete => Status::Completed,
        Queue::Cancelled => Status::Cancelled,
        Queue::Failed => Status::Failed,
        Queue::NotSent => {
            details.insert(0, "Not sent.".into());
            Status::Failed
        }
        Queue::Unconfirmed => {
            details.insert(0, "Delivery unconfirmed. Check the agent chat.".into());
            Status::Unknown
        }
        Queue::Queued | Queue::Running => Status::Unknown,
    };
    let detail = (!details.is_empty()).then(|| details.join(" "));
    (status, answer, detail, tools)
}

/// Starts the history entry of a queued discussion request. Failures never block the delivery.
pub(crate) fn begin(engine: &Engine, session_id: &str, entry_id: &str) -> Option<String> {
    let result = (|| {
        let session = engine.store.get_session(session_id)?;
        let post_id = session
            .queue
            .iter()
            .find(|entry| entry.id == entry_id)
            .map(|entry| entry.post_id.clone())
            .ok_or("The request is no longer queued.")?;
        let post = session
            .messages
            .iter()
            .find(|message| message.id == post_id)
            .ok_or("The request message is missing.")?;
        let history = shared(&engine.data_root)?;
        history.name_conversation(&session.id, &session.title)?;
        history.start_message(&post.content, Some(&session.id), Some(&post.id))
    })();
    result
        .map_err(|error| {
            crate::error_log::write(
                &engine.data_root,
                "Request history",
                Some(&format!("discussion {session_id}")),
                &error,
            )
        })
        .ok()
}

/// Records the final status, answer and tool steps of a request started with [`begin`].
pub(crate) fn complete(
    engine: &Engine,
    request: Option<String>,
    session_id: &str,
    entry_id: &str,
    status: crate::queue::Status,
) {
    let Some(request) = request else { return };
    let result = (|| {
        let history = shared(&engine.data_root)?;
        let session = engine.store.get_session(session_id);
        let replies: Vec<_> = session
            .as_ref()
            .map(|session| {
                session
                    .messages
                    .iter()
                    .filter(|message| {
                        message.role == "assistant"
                            && message.delivery_id.as_deref() == Some(entry_id)
                    })
                    .collect()
            })
            .unwrap_or_default();
        let (status, answer, detail, tools) = outcome(&replies, status);
        history.finish(&request, status, &answer, detail.as_deref(), &tools)
    })();
    if let Err(error) = result {
        crate::error_log::write(
            &engine.data_root,
            "Request history",
            Some(&format!("discussion {session_id}")),
            &error,
        );
    }
}

#[derive(Serialize)]
pub(crate) struct Chats {
    chats: Vec<Conversation>,
    active: Option<String>,
}

async fn blocking<T: Send + 'static>(
    engine: AppState<'_>,
    action: impl FnOnce(Arc<RequestHistory>) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let root = engine.data_root.clone();
    tauri::async_runtime::spawn_blocking(move || action(shared(&root)?))
        .await
        .map_err(|error| error.to_string())?
}

#[tauri::command]
pub(crate) async fn history_chats(engine: AppState<'_>) -> Result<Chats, String> {
    blocking(engine, |history| {
        let (chats, active) = history.conversations()?;
        Ok(Chats { chats, active })
    })
    .await
}

#[tauri::command]
pub(crate) async fn history_select_chat(engine: AppState<'_>, id: String) -> Result<(), String> {
    blocking(engine, move |history| history.select_conversation(&id)).await
}

#[tauri::command]
pub(crate) async fn history_requests(
    engine: AppState<'_>,
    chat_id: Option<String>,
    errors_only: bool,
) -> Result<Vec<Summary>, String> {
    blocking(engine, move |history| {
        history.recent_filtered(chat_id.as_deref(), errors_only)
    })
    .await
}

#[tauri::command]
pub(crate) async fn history_request(
    engine: AppState<'_>,
    id: String,
) -> Result<Option<Details>, String> {
    blocking(engine, move |history| history.find(&id)).await
}

#[tauri::command]
pub(crate) async fn history_delete(engine: AppState<'_>, id: String) -> Result<(), String> {
    blocking(engine, move |history| history.delete(&id)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder() -> tempfile::TempDir {
        tempfile::Builder::new()
            .prefix("trayvora-history-")
            .tempdir()
            .unwrap()
    }

    #[test]
    fn reopens_the_saved_prompt_answer_and_final_status() {
        for status in [
            Status::Completed,
            Status::Failed,
            Status::Interrupted,
            Status::Cancelled,
            Status::Unknown,
        ] {
            let folder = folder();
            let id;
            {
                let history = RequestHistory::new(folder.path());
                id = history.start("Питання\nрядок", None).unwrap();
                assert_eq!(history.recent(None).unwrap()[0].status, Status::Running);
                history
                    .finish(
                        &id,
                        status,
                        "Часткова або повна відповідь",
                        Some("Summary"),
                        "Command execution · Completed",
                    )
                    .unwrap();
                history
                    .finish(&id, Status::Completed, "Duplicate completion", None, "")
                    .unwrap();
                assert!(history.finish(&id, Status::Running, "", None, "").is_err());
            }
            let reopened = RequestHistory::new(folder.path());
            let recent = reopened.recent(None).unwrap();
            assert_eq!(recent.len(), 1);
            assert_eq!(recent[0].id, id);
            assert_eq!(recent[0].status, status);
            assert_eq!(recent[0].preview, "Питання рядок");
            let entry = reopened.find(&id).unwrap().unwrap();
            assert_eq!(entry.prompt, "Питання\nрядок");
            assert_eq!(entry.answer, "Часткова або повна відповідь");
            assert_eq!(entry.detail.as_deref(), Some("Summary"));
            assert_eq!(entry.tool_summary, "Command execution · Completed");
            assert!(entry.finished.is_some());
            reopened.delete(&id).unwrap();
            assert!(reopened.recent(None).unwrap().is_empty());
        }
    }

    #[test]
    fn migrates_version_one_without_losing_existing_answers() {
        let folder = folder();
        let id = Uuid::new_v4().to_string();
        {
            let connection = Connection::open(folder.path().join("history.db")).unwrap();
            connection
                .execute_batch(
                    "CREATE TABLE requests (id TEXT NOT NULL PRIMARY KEY, started_ms INTEGER NOT NULL,
                      finished_ms INTEGER, status TEXT NOT NULL, prompt TEXT NOT NULL, answer TEXT NOT NULL, detail TEXT);
                    PRAGMA user_version = 1;",
                )
                .unwrap();
            connection
                .execute(
                    "INSERT INTO requests VALUES (?1, 0, 1, 'Completed', 'old prompt', 'old answer', NULL);",
                    params![id],
                )
                .unwrap();
        }
        let migrated = RequestHistory::new(folder.path());
        let entry = migrated.find(&id).unwrap().unwrap();
        assert_eq!(entry.answer, "old answer");
        assert!(entry.tool_summary.is_empty());
        let (chats, active) = migrated.conversations().unwrap();
        assert_eq!(chats[0].title, "Existing Codex chat");
        assert_eq!(
            active.as_deref(),
            Some("00000000-0000-0000-0000-000000000000")
        );
    }

    #[test]
    fn reopens_the_selected_chat_and_keeps_requests_in_their_own_chat() {
        let folder = folder();
        let chat = Uuid::new_v4().to_string();
        let first = Uuid::nil().to_string();
        {
            let history = RequestHistory::new(folder.path());
            history.add_conversation(&first, "Chat 1").unwrap();
            history.add_conversation(&chat, "Chat 2").unwrap();
            history.select_conversation(&chat).unwrap();
            assert!(history.select_conversation("missing").is_err());
            let request = history.start("Which branch?", Some(&chat)).unwrap();
            history
                .finish(&request, Status::Completed, "topic-branch", None, "")
                .unwrap();
            history.start("What does it do?", Some(&chat)).unwrap();
            history
                .start("Private to the first chat", Some(&first))
                .unwrap();
        }
        let reopened = RequestHistory::new(folder.path());
        let (chats, active) = reopened.conversations().unwrap();
        assert_eq!(active.as_deref(), Some(chat.as_str()));
        assert_eq!(chats.len(), 2);
        assert_eq!(reopened.recent(Some(&chat)).unwrap().len(), 2);
        assert_eq!(reopened.recent(Some(&first)).unwrap().len(), 1);
        let all = reopened.recent(None).unwrap();
        assert_eq!(all.len(), 3);
        assert!(all
            .iter()
            .any(|row| row.chat_title.as_deref() == Some("Chat 2")));
    }

    #[test]
    fn recovers_abandoned_request_only_after_the_previous_owner_exits() {
        let folder = folder();
        let id;
        {
            let first = RequestHistory::new(folder.path());
            id = first.start("Pending", None).unwrap();
            #[cfg(windows)]
            {
                let second = RequestHistory::new(folder.path());
                assert!(second.recent(None).is_err());
            }
            assert_eq!(first.recent(None).unwrap()[0].status, Status::Running);
            first.delete(&id).unwrap();
            assert!(first.find(&id).unwrap().is_some());
        }
        let reopened = RequestHistory::new(folder.path());
        let recent = reopened.recent(None).unwrap();
        assert_eq!(recent.len(), 1);
        assert_eq!(recent[0].status, Status::Unknown);
        let entry = reopened.find(&id).unwrap().unwrap();
        assert!(entry.finished.is_some());
        assert_eq!(entry.detail.as_deref(), Some(ABANDONED));
    }

    #[test]
    fn keeps_the_newest_two_hundred_finished_requests_per_chat() {
        let folder = folder();
        let history = RequestHistory::new(folder.path());
        for index in 0..205 {
            let id = history.start(&format!("q{index}"), Some("a")).unwrap();
            history
                .finish(&id, Status::Completed, "", None, "")
                .unwrap();
        }
        let other = history.start("other", Some("b")).unwrap();
        history
            .finish(&other, Status::Completed, "", None, "")
            .unwrap();
        assert_eq!(history.recent(Some("a")).unwrap().len(), 200);
        assert_eq!(history.recent(Some("b")).unwrap().len(), 1);
    }

    /// A Classic `history` folder at schema version 3 with one running and one finished request.
    fn classic_folder_v3(root: &Path) -> (String, String, String) {
        let chat = Uuid::new_v4().to_string();
        let done = Uuid::new_v4().to_string();
        let running = Uuid::new_v4().to_string();
        let connection = Connection::open(root.join("history.db")).unwrap();
        connection
            .execute_batch(
                "CREATE TABLE requests (id TEXT NOT NULL PRIMARY KEY, started_ms INTEGER NOT NULL,
                   finished_ms INTEGER, status TEXT NOT NULL, prompt TEXT NOT NULL, answer TEXT NOT NULL, detail TEXT,
                   tool_summary TEXT NOT NULL DEFAULT '', chat_id TEXT, local_git INTEGER NOT NULL DEFAULT 0);
                 CREATE TABLE chats (id TEXT NOT NULL PRIMARY KEY, title TEXT NOT NULL, active INTEGER NOT NULL DEFAULT 0);
                 PRAGMA user_version = 3;",
            )
            .unwrap();
        connection
            .execute("INSERT INTO chats VALUES (?1, 'Chat 2', 1);", params![chat])
            .unwrap();
        connection
            .execute(
                "INSERT INTO requests VALUES (?1, 10, 20, 'Completed', 'Which branch?', 'main', NULL, 'Local Git · branch and HEAD · Completed', ?2, 1);",
                params![done, chat],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO requests VALUES (?1, 30, NULL, 'Running', 'Still going', '', NULL, '', ?2, 0);",
                params![running, chat],
            )
            .unwrap();
        (chat, done, running)
    }

    #[test]
    fn deleted_classic_requests_stay_deleted_after_migration_restart_and_reimport() {
        let classic = folder();
        let data = folder();
        let (chat, deleted, retained) = classic_folder_v3(classic.path());
        {
            let history = RequestHistory::new(data.path());
            history.import_classic(classic.path()).unwrap();
            // Simulate an existing v4 installation with previously imported records.
            history
                .with(|db| {
                    db.execute_batch(
                        "DROP TABLE deleted_classic_requests; DROP TABLE deleted_discussions;
                 PRAGMA user_version = 4;",
                    )
                })
                .unwrap();
        }
        {
            let history = RequestHistory::new(data.path());
            history.delete(&deleted).unwrap();
            assert!(history.find(&deleted).unwrap().is_none());
            assert!(history.find(&retained).unwrap().is_some());
        }
        let source = Connection::open(classic.path().join("history.db")).unwrap();
        source
            .execute(
                "INSERT INTO requests (id,started_ms,status,prompt,answer,chat_id)
             VALUES ('new',100,'Completed','New prompt','New answer',?1);",
                [&chat],
            )
            .unwrap();
        drop(source);
        let reopened = RequestHistory::new(data.path());
        assert_eq!(reopened.import_classic(classic.path()).unwrap().requests, 1);
        assert_eq!(reopened.import_classic(classic.path()).unwrap().requests, 0);
        assert!(reopened.find(&deleted).unwrap().is_none());
        assert!(reopened.find(&retained).unwrap().is_some());
        assert_eq!(reopened.find("new").unwrap().unwrap().answer, "New answer");
        reopened
            .purge_discussions(std::slice::from_ref(&chat))
            .unwrap();
        assert_eq!(
            reopened.import_classic(classic.path()).unwrap(),
            Imported::default()
        );
        assert!(reopened.conversations().unwrap().0.is_empty());
        assert!(reopened.recent(None).unwrap().is_empty());
    }

    #[test]
    fn errors_are_selected_before_the_limit_globally_and_within_a_chat() {
        let folder = folder();
        let history = RequestHistory::new(folder.path());
        // Classic imports can exceed the per-chat retention limit.
        history
            .with(|db| {
                db.execute_batch(
                    "INSERT INTO requests (id,started_ms,status,prompt,answer,chat_id) VALUES
                ('failed',1,'Failed','q','','a'), ('unknown',2,'Unknown','q','','b'),
                ('cancelled',3,'Cancelled','q','','a'), ('running',4,'Running','q','','a'),
                ('interrupted',5,'Interrupted','q','','a');
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<210)
             INSERT INTO requests (id,started_ms,status,prompt,answer,chat_id)
             SELECT 'ok-'||i,10+i,'Completed','q','a','a' FROM n;",
                )
            })
            .unwrap();
        let latest = history.recent_filtered(None, false).unwrap();
        assert_eq!(latest.len(), 200);
        assert!(latest.iter().all(|s| s.status == Status::Completed));
        let errors = history.recent_filtered(None, true).unwrap();
        assert_eq!(
            errors.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            ["unknown", "failed"]
        );
        let a = history.recent_filtered(Some("a"), true).unwrap();
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].id, "failed");
    }

    #[test]
    fn imports_the_classic_database_once_with_its_chats_and_tool_activity() {
        let classic = folder();
        let data = folder();
        let (chat, done, running) = classic_folder_v3(classic.path());
        let history = RequestHistory::new(data.path().join("history"));
        let own = history.start("Rust request", Some("rust-chat")).unwrap();
        let imported = history.import_classic(classic.path()).unwrap();
        assert_eq!(
            imported,
            Imported {
                requests: 2,
                chats: 1
            }
        );
        let rows = history.recent(Some(&chat)).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].chat_title.as_deref(), Some("Classic · Chat 2"));
        let entry = history.find(&done).unwrap().unwrap();
        assert_eq!(entry.answer, "main");
        assert_eq!(
            entry.tool_summary,
            "Local Git · branch and HEAD · Completed"
        );
        let abandoned = history.find(&running).unwrap().unwrap();
        assert_eq!(abandoned.summary.status, Status::Unknown);
        assert_eq!(abandoned.detail.as_deref(), Some(CLASSIC_ABANDONED));
        assert_eq!(
            history.find(&own).unwrap().unwrap().summary.status,
            Status::Running
        );
        // The Classic database is left as it was, and a second import adds nothing.
        let source = Connection::open(classic.path().join("history.db")).unwrap();
        let version: i64 = source
            .query_row("PRAGMA user_version;", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, 3);
        drop(source);
        assert_eq!(
            history.import_classic(classic.path()).unwrap(),
            Imported::default()
        );
        // No scratch copy is left behind.
        let leftovers = fs::read_dir(data.path().join("history"))
            .unwrap()
            .filter(|entry| {
                entry
                    .as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with("classic-import-")
            })
            .count();
        assert_eq!(leftovers, 0);
    }

    #[test]
    fn imports_a_version_one_classic_database_and_refuses_while_classic_runs() {
        let classic = folder();
        let data = folder();
        let id = Uuid::new_v4().to_string();
        {
            let connection = Connection::open(classic.path().join("history.db")).unwrap();
            connection
                .execute_batch(
                    "CREATE TABLE requests (id TEXT NOT NULL PRIMARY KEY, started_ms INTEGER NOT NULL,
                      finished_ms INTEGER, status TEXT NOT NULL, prompt TEXT NOT NULL, answer TEXT NOT NULL, detail TEXT);
                    PRAGMA user_version = 1;",
                )
                .unwrap();
            connection
                .execute(
                    "INSERT INTO requests VALUES (?1, 0, 1, 'Failed', 'old prompt', 'old answer', 'Could not connect to Codex.');",
                    params![id],
                )
                .unwrap();
        }
        let history = RequestHistory::new(data.path());
        #[cfg(windows)]
        {
            let _running = exclusive(&classic.path().join("history.lock"), true).unwrap();
            assert!(history
                .import_classic(classic.path())
                .unwrap_err()
                .contains("close Trayvora Classic"));
        }
        let imported = history.import_classic(classic.path()).unwrap();
        assert_eq!(imported.requests, 1);
        let entry = history.find(&id).unwrap().unwrap();
        assert_eq!(entry.summary.status, Status::Failed);
        assert_eq!(entry.detail.as_deref(), Some("Could not connect to Codex."));
        assert!(entry.summary.chat_id.is_none());
    }

    #[test]
    fn discussion_outcome_keeps_each_agent_answer_and_tool_steps() {
        let reply = |agent: &str, content: &str, error: Option<&str>| {
            serde_json::from_value::<crate::storage::Message>(serde_json::json!({
                "id": Uuid::new_v4().to_string(), "role": "assistant", "agent": agent,
                "content": content, "status": "complete", "createdAt": 1, "error": error,
                "activityDetails": [{"id":"1","kind":"command","label":"cargo test","status":"completed",
                  "command":null,"output":null,"error":null,"exitCode":0,"summary":null}]
            }))
            .unwrap()
        };
        let codex = reply("codex", "Done.", None);
        let claude = reply("claude", "", Some("Claude stopped."));
        let (status, answer, detail, tools) =
            outcome(&[&codex, &claude], crate::queue::Status::Failed);
        assert_eq!(status, Status::Failed);
        assert_eq!(answer, "Codex:\nDone.");
        assert_eq!(detail.as_deref(), Some("Claude: Claude stopped."));
        assert_eq!(
            tools,
            "Codex: cargo test · completed\nClaude: cargo test · completed"
        );
        let (status, answer, detail, tools) = outcome(&[&codex], crate::queue::Status::Unconfirmed);
        assert_eq!(status, Status::Unknown);
        assert_eq!(answer, "Done.");
        assert!(detail.unwrap().starts_with("Delivery unconfirmed"));
        assert_eq!(tools, "cargo test · completed");
    }
}

//! Append-only progress between authoritative session snapshots. A normal
//! save, final reply, correction or stop commits the merged snapshot first.
//! Replaying an already committed record is harmless even if cleanup failed.
use super::{Message, Session};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
};

#[derive(Serialize, Deserialize)]
struct Progress {
    session_id: String,
    revision: u64,
    updated_at: u64,
    provider_sessions: BTreeMap<String, String>,
    route_bindings: BTreeMap<String, String>,
    claude_run_profile: Option<PathBuf>,
    // When the previous text is still a prefix, only store the new suffix.
    prefix: usize,
    reply: Message,
}

pub(super) fn append(
    path: &Path,
    session: &Session,
    message_id: &str,
    previous: &str,
) -> Result<(), String> {
    let mut reply = session
        .messages
        .iter()
        .find(|m| m.id == message_id)
        .ok_or("The streaming reply no longer exists.")?
        .clone();
    let prefix = if let Some(suffix) = reply.content.strip_prefix(previous) {
        reply.content = suffix.to_owned();
        previous.len()
    } else {
        0
    };
    let record = Progress {
        session_id: session.id.clone(),
        revision: session.revision,
        updated_at: session.updated_at,
        provider_sessions: session.provider_sessions.clone(),
        route_bindings: session.route_bindings.clone(),
        claude_run_profile: session.claude_run_profile.clone(),
        prefix,
        reply,
    };
    // A leading separator isolates any torn final line from the next append.
    let mut bytes = vec![b'\n'];
    serde_json::to_writer(&mut bytes, &record).map_err(|e| e.to_string())?;
    bytes.push(b'\n');
    let mut file = super::retry(|| {
        fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path.with_extension("stream"))
    })
    .map_err(|e| e.to_string())?;
    let start = file.metadata().map_err(|e| e.to_string())?.len();
    if let Err(error) = file.write_all(&bytes).and_then(|_| file.sync_data()) {
        let _ = file.set_len(start);
        return Err(error.to_string());
    }
    Ok(())
}

pub(super) fn replay(
    path: &Path,
    session: &mut Session,
    observed: &mut super::Observed,
) -> Result<(), String> {
    let file = match super::retry(|| fs::File::open(path.with_extension("stream"))) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("Stream journal unavailable: {e}")),
    };
    let mut damaged = false;
    for line in BufReader::new(file).split(b'\n') {
        let bytes = line.map_err(|e| e.to_string())?;
        if bytes.is_empty() {
            continue;
        }
        let Ok(mut event) = serde_json::from_slice::<Progress>(&bytes) else {
            damaged = true;
            continue;
        };
        if event.revision <= session.revision {
            continue;
        }
        if event.session_id != session.id || session.revision.checked_add(1) != Some(event.revision)
        {
            damaged = true;
            continue;
        }
        let Some(current) = session.messages.iter_mut().find(|m| m.id == event.reply.id) else {
            damaged = true;
            continue;
        };
        if event.prefix > 0 {
            if current.content.len() != event.prefix {
                damaged = true;
                continue;
            }
            current.content.push_str(&event.reply.content);
            event.reply.content = std::mem::take(&mut current.content);
        }
        *current = event.reply;
        session.revision = event.revision;
        session.updated_at = event.updated_at;
        session.provider_sessions = event.provider_sessions;
        session.route_bindings = event.route_bindings;
        session.claude_run_profile = event.claude_run_profile;
    }
    if damaged {
        observed.warnings.entry(session.id.clone()).or_insert_with(||format!("Discussion {} has incomplete streaming data. Check the last reply before sending again.",session.id));
    }
    Ok(())
}

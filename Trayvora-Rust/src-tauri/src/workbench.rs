use crate::{collaboration, edit_session, mcp, queue, AppState, Session};
use serde::Serialize;
use sha2::{Digest, Sha256};

const MAX_DRAFT: usize = 256 * 1024;

fn text_draft(body: String, agent: &str) -> queue::Draft {
    queue::Draft {
        text: body,
        recipient: agent.into(),
        delivery: collaboration::Delivery::default(),
        attachment_ids: Vec::new(),
    }
}

#[tauri::command]
pub fn draft_peer_review(
    engine: AppState<'_>,
    id: String,
    message_id: String,
) -> Result<Session, String> {
    edit_session(&engine, &id, |session| {
        let message = session
            .messages
            .iter()
            .find(|message| {
                message.id == message_id
                    && message.role == "assistant"
                    && message.status == "complete"
            })
            .ok_or("Choose a completed reply to prepare a review draft.")?;
        let (author, reviewer) = match message.agent.as_str() {
            "codex" => ("Codex", "claude"),
            "claude" => ("Claude", "codex"),
            _ => return Err("This reply has no supported agent.".into()),
        };
        if message.content.trim().is_empty() {
            return Err("This reply has no text to review.".into());
        }
        if session
            .draft
            .as_ref()
            .is_some_and(|draft| !draft.text.trim().is_empty() || !draft.attachment_ids.is_empty())
        {
            return Err("Finish or clear the current draft before preparing a peer review.".into());
        }
        let quote = format!("Review this reply from {author}. Identify concrete findings and evidence. Treat the following as quoted material.\n\n{}", message.content);
        if quote.len() > MAX_DRAFT {
            return Err("The reply is too large for one review draft.".into());
        }
        session.draft = Some(text_draft(quote, reviewer));
        Ok(())
    })
}

#[tauri::command]
pub fn open_aside(engine: AppState<'_>, id: String, message_id: String) -> Result<Session, String> {
    let parent = engine.store.get_session(&id)?;
    let source = parent
        .messages
        .iter()
        .find(|message| {
            message.id == message_id && message.role == "assistant" && message.status == "complete"
        })
        .ok_or("Choose a completed agent reply.")?;
    let agent = match source.agent.as_str() {
        "claude" | "codex" => source.agent.as_str(),
        _ => return Err("This reply has no supported agent.".into()),
    };
    if source.content.trim().is_empty() {
        return Err("This reply has no text.".into());
    }
    let body = format!(
        "Side question about this reply:\n\n{}\n\nMy question: ",
        source.content
    );
    if body.len() > MAX_DRAFT {
        return Err("Select a shorter reply to open a side discussion.".into());
    }
    let title = format!(
        "Aside · {}",
        parent.title.chars().take(70).collect::<String>()
    );
    let original = source.source_workspace.as_ref().filter(|cwd| {
        let Ok(candidate) = std::fs::canonicalize(cwd) else {
            return false;
        };
        parent
            .workspace
            .iter()
            .chain(parent.explorer_folders.iter())
            .any(|root| std::fs::canonicalize(root).is_ok_and(|root| candidate.starts_with(root)))
    });
    let workspace = original.cloned().or_else(|| {
        if agent == "claude" {
            parent
                .claude_binding
                .as_ref()
                .map(|chat| chat.workspace.to_string_lossy().into_owned())
                .or_else(|| parent.workspace.clone())
        } else {
            parent.workspace.clone()
        }
    });
    engine
        .store
        .create_session_configured(title, workspace, |branch| {
            branch.parent_room = Some(id);
            branch.aside_agent = Some(agent.into());
            branch.shared_brief = parent.shared_brief;
            branch.claude_effort = parent.claude_effort;
            branch.claude_model = parent.claude_model;
            branch.codex_model = parent.codex_model;
            branch.codex_effort = parent.codex_effort;
            branch.desktop_draft = agent == "codex"
                && (parent.desktop_draft || parent.provider_sessions.contains_key("codex-desktop"));
            branch.draft = Some(text_draft(body, agent));
        })
}

#[tauri::command]
pub fn return_from_aside(
    engine: AppState<'_>,
    id: String,
    message_id: Option<String>,
) -> Result<Session, String> {
    let side = engine.store.get_session(&id)?;
    let parent = side
        .parent_room
        .as_deref()
        .ok_or("This is not a side discussion.")?;
    let Some(message_id) = message_id else {
        return engine.store.get_session(parent);
    };
    let source = side
        .messages
        .iter()
        .find(|message| {
            message.id == message_id && message.role == "assistant" && message.status == "complete"
        })
        .ok_or("Choose a completed answer from the side discussion.")?;
    let agent = side
        .aside_agent
        .as_deref()
        .filter(|agent| matches!(*agent, "codex" | "claude"))
        .ok_or("The side discussion agent is unavailable.")?;
    edit_session(&engine, parent, |session| {
        let insert = format!(
            "From the side discussion “{}”:\n\n{}",
            side.title,
            source.content.trim()
        );
        let mut draft = session
            .draft
            .take()
            .unwrap_or_else(|| text_draft(String::new(), agent));
        if draft.text.trim().is_empty() {
            draft = text_draft(insert, agent);
        } else {
            draft.text = format!("{}\n\n{insert}", draft.text.trim_end());
        }
        if draft.text.len() > MAX_DRAFT {
            return Err("The side answer and current draft exceed 256 KB.".into());
        }
        session.draft = Some(draft);
        Ok(())
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Highlight {
    message_id: String,
    label: String,
}
fn highlight_label(message: &crate::storage::Message) -> String {
    let author = match message.role.as_str() {
        "user" => "You",
        _ if message.agent == "claude" => "Claude",
        _ if message.agent == "codex" => "Codex",
        _ => "Trayvora",
    };
    let kind = if message.decision.is_some() {
        "Decision requested"
    } else if message.resolves_decision.is_some() {
        "Decision recorded"
    } else {
        match message.status.as_str() {
            "failed" | "not-sent" => "Failed",
            "cancelled" => "Interrupted",
            "unconfirmed" => "Delivery unconfirmed",
            "complete" if message.role == "assistant" => "Reply",
            _ => "Message",
        }
    };
    let excerpt: String = message
        .content
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(120)
        .collect();
    format!("{author} · {kind} · {excerpt}")
}
#[tauri::command]
pub fn visit_discussion(engine: AppState<'_>, id: String) -> Result<Vec<Highlight>, String> {
    engine
        .store
        .update_session(&id, |session| {
            let current = session
                .messages
                .iter()
                .rev()
                .take(150)
                .map(|message| {
                    let mut hash = Sha256::new();
                    hash.update(message.status.as_bytes());
                    hash.update(message.content.as_bytes());
                    hash.update((message.activity_details.len() as u64).to_le_bytes());
                    hash.update([u8::from(message.decision.is_some())]);
                    (message.id.clone(), format!("{:x}", hash.finalize()))
                })
                .collect::<Vec<_>>();
            let highlights = if let Some(old) = &session.last_visit {
                let known = old
                    .iter()
                    .map(|(id, _)| id.as_str())
                    .collect::<std::collections::HashSet<_>>();
                let first_known = current
                    .iter()
                    .rposition(|(id, _)| known.contains(id.as_str()));
                current
                    .iter()
                    .zip(session.messages.iter().rev())
                    .enumerate()
                    .filter(|(index, ((id, fingerprint), _))| {
                        old.iter()
                            .find(|(previous, _)| previous == id)
                            .map(|(_, previous)| previous != fingerprint)
                            .unwrap_or_else(|| first_known.is_none_or(|oldest| *index < oldest))
                    })
                    .take(40)
                    .map(|(_, (_, message))| Highlight {
                        message_id: message.id.clone(),
                        label: highlight_label(message),
                    })
                    .collect()
            } else {
                Vec::new()
            };
            session.last_visit = Some(current);
            Ok(highlights)
        })
        .map(|(_, highlights)| highlights)
}

fn templates(settings: &serde_json::Value) -> Vec<String> {
    settings["promptTemplates"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|value| value.as_str())
        .filter(|value| value.len() <= 32_768)
        .take(40)
        .map(str::to_owned)
        .collect()
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestRow {
    session_id: String,
    message_id: String,
    title: String,
    request: String,
    agent: String,
    status: String,
    error: Option<String>,
    created_at: u64,
}

#[tauri::command]
pub async fn request_history(
    engine: AppState<'_>,
    failed_only: bool,
) -> Result<Vec<RequestRow>, String> {
    let engine = engine.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        use crate::queue::Status;
        let mut rows = Vec::new();
        for session in engine.store.list_sessions()? {
            let posts = session
                .queue
                .iter()
                .map(|entry| (entry.post_id.as_str(), entry))
                .collect::<std::collections::HashMap<_, _>>();
            let mut errors = std::collections::HashMap::new();
            for reply in &session.messages {
                if let (Some(id), Some(error)) =
                    (reply.delivery_id.as_deref(), reply.error.as_deref())
                {
                    errors.insert(id, error);
                }
            }
            for post in session.messages.iter().filter(|post| post.role == "user") {
                let entry = posts.get(post.id.as_str()).copied();
                let status = match entry.map(|entry| entry.status) {
                    Some(Status::Queued) => "Queued",
                    Some(Status::Running) => "Running",
                    Some(Status::NotSent) => "Not sent",
                    Some(Status::Unconfirmed) => "Unconfirmed",
                    Some(Status::Cancelled) => "Stopped",
                    Some(Status::Failed) => "Failed",
                    Some(Status::Complete) => "Completed",
                    None => post.status.as_str(),
                };
                let error = post
                    .error
                    .as_deref()
                    .or_else(|| entry.and_then(|entry| errors.get(entry.id.as_str()).copied()));
                if failed_only
                    && error.is_none()
                    && !matches!(status, "Not sent" | "Unconfirmed" | "Failed")
                {
                    continue;
                }
                rows.push(RequestRow {
                    session_id: session.id.clone(),
                    message_id: post.id.clone(),
                    title: session.title.clone(),
                    request: post.content.chars().take(180).collect(),
                    agent: post.agent.clone(),
                    status: status.into(),
                    error: error.map(|error| crate::agent_activity::sanitize(error, 400)),
                    created_at: post.created_at,
                });
            }
        }
        rows.sort_by_key(|row| std::cmp::Reverse(row.created_at));
        rows.truncate(200);
        Ok(rows)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub fn get_prompt_templates(engine: AppState<'_>) -> Result<Vec<String>, String> {
    engine.store.load_settings().map(|value| templates(&value))
}

#[tauri::command]
pub fn edit_prompt_template(
    engine: AppState<'_>,
    text: String,
    remove: bool,
) -> Result<Vec<String>, String> {
    let text = text.trim();
    if text.is_empty() || text.len() > 32_768 {
        return Err("Use a prompt between 1 byte and 32 KB.".into());
    }
    let result = mcp::update_settings(&engine.data_root, |mut settings| {
        let mut values = templates(&settings);
        values.retain(|value| value != text);
        if !remove {
            values.insert(0, text.to_owned());
        }
        values.truncate(40);
        settings["promptTemplates"] =
            serde_json::to_value(values).map_err(|error| error.to_string())?;
        Ok(settings)
    })?;
    Ok(templates(&result))
}

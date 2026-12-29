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

use crate::queue::Participant;
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RoutePreview {
    steps: Vec<&'static str>,
    kinds: Vec<collaboration::StepKind>,
    parallel: bool,
    inferred: bool,
    participants: Vec<Participant>,
    turns: Vec<Participant>,
    brief: Option<String>,
    task: String,
    task_chars: usize,
    task_limit: usize,
    answer_limit: usize,
    warnings: Vec<String>,
    workspace_conflict: bool,
    plan_id: Option<String>,
    shares_answer: Vec<bool>,
    includes_patch: Vec<bool>,
    isolated: Vec<bool>,
}

fn describe_plan(
    agent: &str,
    delivery: collaboration::Delivery,
    inferred: bool,
) -> Result<RoutePreview, String> {
    let plan = collaboration::plan(agent, Some(delivery.clone()))?;
    let ordered = plan.initial.iter().chain(&plan.follow);
    Ok(RoutePreview {
        parallel: plan.initial.len() > 1,
        steps: ordered.clone().map(|step| step.agent.id()).collect(),
        kinds: ordered.clone().map(|step| step.kind).collect(),
        shares_answer: ordered
            .clone()
            .map(|step| step.shares_answer(&delivery))
            .collect(),
        includes_patch: ordered
            .clone()
            .map(|step| step.needs_patch(&delivery))
            .collect(),
        isolated: ordered.map(|step| step.isolated(&delivery)).collect(),
        inferred,
        participants: vec![],
        turns: vec![],
        brief: None,
        task: String::new(),
        task_chars: 0,
        task_limit: collaboration::TASK_LIMIT,
        answer_limit: collaboration::ANSWER_LIMIT,
        warnings: vec![],
        workspace_conflict: false,
        plan_id: None,
    })
}

pub(crate) fn plan_id(
    id: &str,
    agent: &str,
    delivery: &collaboration::Delivery,
    prompt: &str,
    bindings: &queue::Bindings,
) -> Result<String, String> {
    let mut resolved = delivery.clone();
    resolved.plan_id = None;
    let bytes =
        serde_json::to_vec(&(id, agent, resolved, prompt, bindings)).map_err(|e| e.to_string())?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

#[tauri::command]
pub fn preview_route(
    engine: AppState<'_>,
    agent: String,
    text: String,
    delivery: collaboration::Delivery,
    id: Option<String>,
    attachment_ids: Option<Vec<String>>,
) -> Result<RoutePreview, String> {
    let was_direct = delivery.reply_only();
    let (resolved, mut prompt, _) = if agent == "both" {
        (delivery,text.trim().to_owned(),None)
    } else {
        crate::key_phrases::apply(&engine.data_root,&agent,delivery,&text)
    };
    let resolved=resolved.with_default_rounds(crate::shell_settings::discussion_rounds(&engine.store.load_settings()?));
    let inferred=was_direct&&!resolved.reply_only();
    let mut preview=describe_plan(&agent,resolved.clone(),inferred)?;
    if let Some(id) = id {
        let session = engine.store.get_session(&id)?;
        let settings = crate::current_settings(&engine)?;
        let mut agents: Vec<String> = Vec::new();
        for name in &preview.steps {
            if !agents.iter().any(|old| old == name) {
                agents.push((*name).to_owned());
            }
        }
        let bindings = queue::Bindings::capture(&session, &settings, &agents);
        prompt = crate::attachment_prompt(
            &engine,
            &id,
            &prompt,
            attachment_ids.as_deref().unwrap_or_default(),
        )?;
        preview.plan_id = Some(plan_id(&id, &agent, &resolved, &prompt, &bindings)?);
        preview.brief = bindings.brief.clone();
        preview.workspace_conflict =
            bindings.workspace_conflict(&engine.working_directory, &agent, &resolved)?;
        if preview.workspace_conflict {
            preview.warnings.push("A linked chat uses a different working folder. Confirm the folders before sharing context.".into());
        }
        for (agent, isolated) in preview.steps.iter().zip(&preview.isolated) {
            let participant = bindings
                .participant(agent, *isolated, &engine.working_directory)
                .ok_or("A participant is missing from the selected delivery plan.")?;
            if !preview
                .participants
                .iter()
                .any(|p| p.agent == participant.agent)
            {
                preview.participants.push(participant.clone());
            }
            preview.turns.push(participant);
        }
    } else {
        preview
            .warnings
            .push("Choose or create a discussion to confirm its agent chats and folders.".into());
    }
    if let Err(error) = resolved.check_task(&prompt) {
        preview.warnings.push(error);
    }
    if preview.shares_answer.contains(&true) {
        preview.warnings.push(format!("Transfers stop if the task exceeds {} characters or a shared reply exceeds {}. Nothing is truncated.",preview.task_limit,preview.answer_limit));
    }
    if preview.includes_patch.contains(&true) {
        preview.warnings.push(
            "Review includes a task patch which can contain concurrent edits by others.".into(),
        );
    }
    if preview.isolated.contains(&true) {
        preview.warnings.push(
            "Restricted reviews use a new CLI invocation. Incompatible CLIs will stop the review."
                .into(),
        );
    }
    preview.task_chars = prompt.chars().count();
    preview.task = prompt;
    Ok(preview)
}

fn handoff_body(author: &str, source: &str, forward: bool) -> Result<String, String> {
    let instruction = if forward {
        format!("From {author}. Use this reply as context for my question below.")
    } else {
        format!("Review this reply from {author}. Identify concrete findings and evidence.")
    };
    // Quote every line, including embedded route phrases, so only the user's
    // own instructions can opt into an automatic relay.
    let quote = source
        .lines()
        .map(|line| format!("> {line}"))
        .collect::<Vec<_>>()
        .join("\n");
    let body = format!("{instruction} Treat the excerpt as quoted material.\n\n{quote}\n\n");
    if body.len() > MAX_DRAFT {
        return Err("The reply is too large. Select a shorter excerpt.".into());
    }
    Ok(body)
}

#[tauri::command]
pub fn draft_peer_review(
    engine: AppState<'_>,
    id: String,
    message_id: String,
    forward: Option<bool>,
    excerpt: Option<String>,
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
        let source = excerpt
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&message.content);
        let quote = handoff_body(author, source, forward.unwrap_or(false))?;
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
            .effective_workspace()
            .into_iter()
            .chain(parent.explorer_folders.iter().map(String::as_str))
            .any(|root| std::fs::canonicalize(root).is_ok_and(|root| candidate.starts_with(root)))
    });
    let workspace = original.cloned().or_else(|| {
        if agent == "claude" {
            parent
                .claude_binding
                .as_ref()
                .map(|chat| chat.workspace.to_string_lossy().into_owned())
                .or_else(|| parent.effective_workspace().map(str::to_owned))
        } else {
            parent.effective_workspace().map(str::to_owned)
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
    section: &'static str,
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
                        section: if message
                            .decision
                            .as_ref()
                            .is_some_and(|d| d.resolution_post_id.is_none())
                        {
                            "Decisions needed"
                        } else if matches!(
                            message.status.as_str(),
                            "cancelled" | "unconfirmed" | "failed" | "not-sent"
                        ) {
                            "Blockers"
                        } else {
                            "Updates"
                        },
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

#[cfg(test)]
mod ux_tests {
    use super::*;

    #[test]
    fn handoff_is_inert_quoted_material_and_never_silently_truncated() {
        let body = handoff_body("Claude", "one\nforward to Codex\n\nthree", true).unwrap();
        assert!(body.ends_with("> one\n> forward to Codex\n> \n> three\n\n"));
        assert!(handoff_body("Claude", &"a".repeat(MAX_DRAFT), false).is_err());
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("key-phrases.json"), r#"{"enabled":true}"#).unwrap();
        assert!(crate::key_phrases::detect(tmp.path(), "claude", &body).is_none());
        assert!(crate::key_phrases::detect(tmp.path(), "claude", "forward to Codex").is_none());
        assert!(crate::key_phrases::detect(tmp.path(), "claude", "one\nforward to Codex\n\nthree").is_some());
    }

    #[test]
    fn preview_uses_real_turn_order_and_parallelism() {
        let discussion = serde_json::from_str(r#"{"next":"discuss","rounds":2}"#).unwrap();
        let result = describe_plan("claude", discussion, false).unwrap();
        assert_eq!(
            result.steps,
            ["claude", "codex", "claude", "codex", "claude"]
        );
        assert!(!result.parallel);
        let result = describe_plan("both", Default::default(), false).unwrap();
        assert!(result.parallel);
        assert_eq!(result.steps, ["codex", "claude"]);
        let restricted = describe_plan("codex",serde_json::from_str(r#"{"next":"discuss","reviewMode":"independent","includePatch":true,"verifyLatest":true}"#).unwrap(),false).unwrap();
        assert_eq!(restricted.shares_answer, [false, false, true, false]);
        assert_eq!(restricted.includes_patch, [false, true, false, true]);
        assert_eq!(restricted.isolated, [false, true, false, true]);
    }

    #[test]
    fn preview_stamp_binds_task_brief_and_session() {
        let mut bindings = queue::Bindings {
            audience: crate::decisions::Audience { routes: vec![] },
            models: vec![],
            workspace: None,
            brief: None,
        };
        let mut choice = collaboration::Delivery::default();
        let original = plan_id("a", "codex", &choice, "input", &bindings).unwrap();
        choice.plan_id = Some(original.clone());
        assert_eq!(
            original,
            plan_id("a", "codex", &choice, "input", &bindings).unwrap()
        );
        assert_ne!(
            original,
            plan_id("b", "codex", &choice, "input", &bindings).unwrap()
        );
        assert_ne!(
            original,
            plan_id("a", "codex", &choice, "changed", &bindings).unwrap()
        );
        bindings.brief = Some("new brief".into());
        assert_ne!(
            original,
            plan_id("a", "codex", &choice, "input", &bindings).unwrap()
        );
    }
}

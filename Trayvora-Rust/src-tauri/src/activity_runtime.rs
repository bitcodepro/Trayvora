use crate::{agent_activity, queue, storage, AppState, Session};

#[tauri::command]
pub(crate) fn draft_activity_question(
    engine: AppState<'_>,
    id: String,
    message_id: String,
    step_id: String,
    selection: Option<String>,
) -> Result<Session, String> {
    engine
        .store
        .update_session(&id, |session| {
            let reply = session
                .messages
                .iter()
                .find(|message| message.id == message_id)
                .ok_or("This reply is no longer in the discussion.")?;
            if reply.role != "assistant" || !matches!(reply.agent.as_str(), "codex" | "claude") {
                return Err("Choose an agent's activity step.".into());
            }
            let mut fields: Vec<&str> = vec![];
            let label;
            if let Some(step) = reply
                .activity_details
                .iter()
                .find(|step| step.id == step_id)
            {
                fields.extend(step.command.as_deref());
                fields.extend(step.output.as_deref());
                fields.extend(step.error.as_deref());
                fields.extend(step.summary.as_deref());
                fields.push(&step.label);
                label = step.label.as_str();
            } else if let Some(index) = step_id
                .strip_prefix("legacy-")
                .and_then(|index| index.parse::<usize>().ok())
            {
                let step = reply
                    .activity
                    .get(index)
                    .ok_or("This activity step is no longer available.")?;
                fields.push(step);
                label = step.as_str();
            } else {
                return Err("This activity step is no longer available.".into());
            }
            let normalized = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
            let excerpt = if let Some(text) = selection
                .as_deref()
                .map(str::trim)
                .filter(|text| !text.is_empty())
            {
                if text.len() > 8000 {
                    return Err("Select a shorter activity excerpt (up to 8 KB).".into());
                }
                let requested = normalized(text);
                if requested.is_empty()
                    || !fields
                        .iter()
                        .any(|field| normalized(field).contains(&requested))
                {
                    return Err("Select text within the chosen step's details.".into());
                }
                agent_activity::sanitize(text, 4000)
            } else {
                agent_activity::sanitize(&fields.join("\n"), 4000)
            };
            let mut draft = session.draft.take().unwrap_or(queue::Draft {
                text: String::new(),
                recipient: reply.agent.clone(),
                delivery: Default::default(),
                attachment_ids: vec![],
            });
            if !draft.text.trim().is_empty() {
                draft.text.push_str("\n\n");
            }
            draft.text.push_str(&format!(
                "Can you explain this step and its result?\n\nStep: {}\nReported activity:\n{}",
                agent_activity::sanitize(label, 180),
                excerpt
            ));
            if draft.text.len() > 128 * 1024 {
                return Err("The discussion draft exceeds 128 KB.".into());
            }
            draft.recipient = reply.agent.clone();
            draft.delivery = Default::default();
            session.draft = Some(draft);
            session.updated_at = storage::now();
            Ok(())
        })
        .map(|(session, ())| session)
}

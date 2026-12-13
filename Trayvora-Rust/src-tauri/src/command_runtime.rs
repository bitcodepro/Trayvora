use crate::{
    account_runtime, claude_binding, codex_desktop, current_settings, decision_runtime, lock,
    message,
    provider_commands::{self, Command, Suggestion},
    providers, publish_session, storage, AppState, Session,
};
use serde::Serialize;
use std::path::Path;
use tauri::AppHandle;

#[derive(Serialize)]
pub(crate) struct CommandOutcome {
    action: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    session: Option<Session>,
    #[serde(rename = "mcpReceipt", skip_serializing_if = "Option::is_none")]
    mcp_receipt: Option<String>,
}

#[tauri::command]
pub(crate) fn command_suggestions(agent: String, input: String) -> Vec<Suggestion> {
    provider_commands::suggestions(&agent, &input)
}

#[tauri::command]
pub(crate) async fn run_provider_command(
    app: AppHandle,
    engine: AppState<'_>,
    id: String,
    agent: String,
    input: String,
) -> Result<CommandOutcome, String> {
    let command = provider_commands::parse(&agent, &input)?;
    let session = engine.store.get_session(&id)?;
    match &command {
        Command::Resume => {
            return Ok(CommandOutcome {
                action: "resume",
                text: None,
                session: None,
                mcp_receipt: None,
            });
        }
        Command::Choices(kind) => {
            let selected = match *kind {
                "model" => session.claude_model.as_deref(),
                "effort" => session.claude_effort.as_deref(),
                _ => None,
            };
            return Ok(CommandOutcome {
                action: "choices",
                text: Some(format!(
                    "Current {kind}: {}. Choose a value above.",
                    selected.unwrap_or("CLI default")
                )),
                session: None,
                mcp_receipt: None,
            });
        }
        Command::SetModel(value) | Command::SetEffort(value) => {
            let is_model = matches!(&command, Command::SetModel(_));
            let field = if is_model { "model" } else { "effort" };
            let output = format!(
                "Claude {field} for this discussion: {}.",
                value.as_deref().unwrap_or("CLI default")
            );
            let session = crate::edit_session(&engine, &id, |session| {
                if is_model {
                    session.claude_model = value.clone();
                } else {
                    session.claude_effort = value.clone();
                }
                append_output(session, &agent, input.trim(), &output);
                Ok(())
            })?;
            publish_session(&app, &session);
            return Ok(completed(session));
        }
        _ => {}
    }

    let settings = current_settings(&engine)?;
    let recipients = [agent.clone()];
    let audience = decision_runtime::capture(&session, &settings, &recipients);
    let route = &audience.routes[0];
    let output = match &command {
        Command::Help => provider_commands::help(&agent),
        Command::Status => account_runtime::command_status(&engine, &id, &agent).await?,
        Command::Mcp if agent == "codex" && route.linked && route.thread.is_some() => {
            let executable = providers::native_codex(route.executable.as_deref())?;
            codex_desktop::mcp_status(
                &executable,
                route.profile.as_deref().map(Path::new),
                route
                    .thread
                    .as_deref()
                    .ok_or("No Codex thread is linked.")?,
            )
            .await?
        }
        _ => {
            let profile = if agent == "claude" {
                Some(claude_binding::profile(&session, &settings)?)
            } else {
                route.profile.as_deref().map(std::path::PathBuf::from)
            };
            let workspace = route
                .workspace
                .as_deref()
                .map(Path::new)
                .unwrap_or(&engine.working_directory);
            provider_commands::run(
                &agent,
                &command,
                route.executable.as_deref(),
                workspace,
                profile.as_deref(),
            )
            .await?
        }
    };
    let _settings_guard = lock(&engine.route_settings)?;
    let settings = current_settings(&engine)?;
    let (session, ()) = engine.store.update_session(&id, |session| {
        if decision_runtime::capture(session, &settings, &recipients) != audience {
            return Err(
                "The provider profile, workspace or chat changed. Run the command again.".into(),
            );
        }
        append_output(session, &agent, input.trim(), &output);
        session.updated_at = storage::now();
        Ok(())
    })?;
    drop(_settings_guard);
    let mcp_receipt = if matches!(command, Command::Mcp) {
        crate::terminal_commands::remember_mcp(&engine, &session, &settings, &agent)
            .await
            .ok()
    } else {
        None
    };
    publish_session(&app, &session);
    let mut result = completed(session);
    result.mcp_receipt = mcp_receipt;
    Ok(result)
}

fn append_output(session: &mut Session, agent: &str, input: &str, output: &str) {
    session.messages.push(message(
        "command",
        agent,
        format!("{input}\n\n{output}"),
        "complete",
    ));
}

fn completed(session: Session) -> CommandOutcome {
    CommandOutcome {
        action: "output",
        text: None,
        session: Some(session),
        mcp_receipt: None,
    }
}

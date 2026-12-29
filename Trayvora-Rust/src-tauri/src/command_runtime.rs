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
pub(crate) async fn agent_models(
    engine: AppState<'_>,
    agent: Option<String>,
) -> Result<Vec<serde_json::Value>, String> {
    match agent.as_deref().unwrap_or("codex") {
        "claude" => {
            // Claude accepts the same stable aliases as the /model command.
            return Ok(provider_commands::CLAUDE_MODELS
                .iter()
                .filter(|&&model| model != "auto")
                .map(|model| serde_json::json!({ "model": model }))
                .collect());
        }
        "codex" => {}
        _ => return Err("Choose Codex or Claude.".into()),
    }
    let settings = current_settings(&engine)?;
    let executable = providers::native_codex(settings.codex_path.as_deref())?;
    let models = tokio::time::timeout(std::time::Duration::from_secs(15), async {
        let mut client = codex_desktop::Client::connect(&executable, None).await?;
        client.list_models().await
    })
    .await
    .map_err(|_| "Codex model discovery timed out.")??;
    let data = models["data"]
        .as_array()
        .ok_or("Codex returned an invalid model catalog.")?;
    Ok(data.iter().filter(|item| {
        item["hidden"] != true && item["model"].as_str().is_some_and(|id|
            matches!(provider_commands::parse("codex", &format!("/model {id}")), Ok(Command::SetModel(Some(parsed))) if parsed == id))
    }).map(|item| {
        let efforts: Vec<_> = item["supportedReasoningEfforts"].as_array().into_iter().flatten()
            .filter_map(|level| level["reasoningEffort"].as_str())
            .filter(|level| provider_commands::CODEX_EFFORT.contains(level))
            .collect();
        serde_json::json!({"model": item["model"], "displayName": item["displayName"].as_str(),
            "isDefault": item["isDefault"] == true, "efforts": efforts})
    }).collect())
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
    from_menu: Option<bool>,
    effort: Option<String>,
) -> Result<CommandOutcome, String> {
    let command = provider_commands::parse(&agent, &input)?;
    // Validate both values before changing the session. "auto" explicitly clears effort.
    let paired_effort = match effort {
        Some(level) if from_menu == Some(true) && matches!(command, Command::SetModel(_)) => {
            let Command::SetEffort(value) =
                provider_commands::parse(&agent, &format!("/effort {level}"))?
            else {
                return Err("Choose a reasoning effort.".into());
            };
            Some(value)
        }
        Some(_) => return Err("Only model selections can include reasoning effort.".into()),
        None => None,
    };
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
                "model" => {
                    if agent == "claude" {
                        session.claude_model.as_deref()
                    } else {
                        session.codex_model.as_deref()
                    }
                }
                "effort" => {
                    if agent == "claude" {
                        session.claude_effort.as_deref()
                    } else {
                        session.codex_effort.as_deref()
                    }
                }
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
                "{agent} {field} for this discussion: {}.",
                value.as_deref().unwrap_or("CLI default")
            );
            let session = crate::edit_session(&engine, &id, |session| {
                let (model, effort) = if agent == "codex" {
                    (&mut session.codex_model, &mut session.codex_effort)
                } else {
                    (&mut session.claude_model, &mut session.claude_effort)
                };
                if is_model {
                    if let Some(level) = paired_effort {
                        *effort = level;
                    } else if model != value {
                        *effort = None;
                    }
                    model.clone_from(value);
                } else {
                    effort.clone_from(value);
                }
                if !from_menu.unwrap_or(false) {
                    append_output(session, &agent, input.trim(), &output);
                }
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
        Command::Mcp
            if agent == "codex"
                && codex_desktop::AppRoute::selected(&session)
                    .and_then(|selected| selected.thread())
                    .is_some() =>
        {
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

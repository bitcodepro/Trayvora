use crate::{
    claude_binding, current_settings, decision_runtime, lock,
    terminal_runtime::{TerminalHandle, TerminalInfo, TerminalRoute, TerminalSnapshot},
    AppState, Engine, Session, Settings,
};
use serde::Serialize;
use std::path::{Path, PathBuf};

fn context(
    session: &Session,
    settings: &Settings,
    fallback: &Path,
    agent: &str,
) -> Result<TerminalRoute, String> {
    if agent == "powershell" {
        return powershell_context(session, fallback);
    }
    if !matches!(agent, "codex" | "claude") {
        return Err("Choose Codex, Claude or PowerShell.".into());
    }
    let audience = decision_runtime::capture(session, settings, &[agent.into()]);
    let route = audience
        .routes
        .into_iter()
        .next()
        .ok_or("The selected terminal route is unavailable.")?;
    let workspace = route
        .workspace
        .as_deref()
        .map(Path::new)
        .unwrap_or(fallback)
        .canonicalize()
        .map_err(|error| format!("Could not open the terminal workspace: {error}"))?;
    if !workspace.is_dir() {
        return Err("The terminal workspace is not a directory.".into());
    }
    let profile = if agent == "claude" {
        Some(claude_binding::profile(session, settings)?)
    } else {
        route.profile.map(PathBuf::from)
    };
    if profile.as_ref().is_some_and(|path| !path.is_absolute()) {
        return Err("The selected terminal profile must be an absolute folder.".into());
    }
    Ok(TerminalRoute {
        session_id: session.id.clone(),
        agent: agent.into(),
        workspace,
        profile,
        executable: route.executable,
        thread_id: route.thread,
        binding: route.binding,
        linked: route.linked,
    })
}

/// A plain PowerShell console in the discussion's workspace, without agent profiles.
fn powershell_context(session: &Session, fallback: &Path) -> Result<TerminalRoute, String> {
    let workspace = session
        .workspace
        .as_deref()
        .map(Path::new)
        .or_else(|| claude_binding::workspace(session))
        .unwrap_or(fallback)
        .canonicalize()
        .map_err(|error| format!("Could not open the terminal workspace: {error}"))?;
    if !workspace.is_dir() {
        return Err("The terminal workspace is not a directory.".into());
    }
    Ok(TerminalRoute {
        session_id: session.id.clone(),
        agent: "powershell".into(),
        workspace,
        profile: None,
        executable: None,
        thread_id: None,
        binding: String::new(),
        linked: false,
    })
}

pub(crate) async fn remember_mcp(
    engine: &Engine,
    session: &Session,
    settings: &Settings,
    agent: &str,
) -> Result<String, String> {
    let route = context(session, settings, &engine.working_directory, agent)?;
    engine
        .terminals
        .pin_route(resolve_desktop_workspace(route).await?)
}

async fn resolve_desktop_workspace(mut route: TerminalRoute) -> Result<TerminalRoute, String> {
    if route.agent == "codex" && route.linked {
        if let Some(thread) = route.thread_id.as_deref() {
            let executable = crate::providers::native_codex(route.executable.as_deref())?;
            route.workspace = crate::codex_desktop::thread_workspace(
                &executable,
                route.profile.as_deref(),
                thread,
            )
            .await?
            .ok_or("Codex Desktop did not report a workspace for this chat.")?;
        }
    }
    Ok(route)
}

fn current(engine: &Engine, id: &str, agent: &str) -> Result<TerminalRoute, String> {
    let _route_guard = lock(&engine.route_settings)?;
    let session = engine.store.get_session(id)?;
    let settings = current_settings(engine)?;
    context(&session, &settings, &engine.working_directory, agent)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Console {
    #[serde(flatten)]
    info: TerminalInfo,
    title: &'static str,
    status: &'static str,
}

impl From<TerminalInfo> for Console {
    fn from(info: TerminalInfo) -> Self {
        let title = match info.agent.as_str() {
            "claude" => "Claude Code",
            "powershell" => "PowerShell",
            _ => "Codex",
        };
        Self {
            info,
            title,
            status: "Running",
        }
    }
}

#[tauri::command]
pub(crate) fn list_terminals(engine: AppState<'_>) -> Result<Vec<Console>, String> {
    Ok(engine
        .terminals
        .list()?
        .into_iter()
        .map(Console::from)
        .collect())
}

#[tauri::command]
pub(crate) async fn open_terminal(
    engine: AppState<'_>,
    id: String,
    agent: String,
    receipt: Option<String>,
    cols: u16,
    rows: u16,
) -> Result<Console, String> {
    let base = current(&engine, &id, &agent)?;
    let route = resolve_desktop_workspace(base.clone()).await?;
    if current(&engine, &id, &agent).as_ref() != Ok(&base) {
        return Err("The discussion route changed. Open the console again.".into());
    }
    let token = match receipt {
        Some(receipt) => receipt,
        None => engine.terminals.pin_route(route.clone())?,
    };
    // Launch an independent console. An existing process is only stopped through a
    // separate user action, after the console list shows the newly launched process.
    let info = engine
        .terminals
        .open(&token, &route, None, cols, rows)
        .await?;
    if current(&engine, &id, &agent).as_ref() != Ok(&base) {
        let _ = engine
            .terminals
            .close(&TerminalHandle {
                id: info.id,
                scope: info.scope,
            })
            .await;
        return Err(
            "The discussion route changed. Reopen the console from the current route.".into(),
        );
    }
    Ok(info.into())
}

#[tauri::command]
pub(crate) async fn terminal_snapshot(
    engine: AppState<'_>,
    terminal_id: String,
    scope: String,
    after: u64,
) -> Result<TerminalSnapshot, String> {
    engine
        .terminals
        .snapshot(
            &TerminalHandle {
                id: terminal_id,
                scope,
            },
            after,
        )
        .await
}

#[tauri::command]
pub(crate) async fn terminal_write(
    engine: AppState<'_>,
    terminal_id: String,
    scope: String,
    data: Vec<u8>,
) -> Result<(), String> {
    engine
        .terminals
        .write(
            &TerminalHandle {
                id: terminal_id,
                scope,
            },
            data,
        )
        .await
}

#[tauri::command]
pub(crate) async fn terminal_resize(
    engine: AppState<'_>,
    terminal_id: String,
    scope: String,
    cols: u16,
    rows: u16,
) -> Result<(), String> {
    engine
        .terminals
        .resize(
            &TerminalHandle {
                id: terminal_id,
                scope,
            },
            cols,
            rows,
        )
        .await
}

#[tauri::command]
pub(crate) async fn close_terminal(
    engine: AppState<'_>,
    terminal_id: String,
    scope: String,
) -> Result<(), String> {
    engine
        .terminals
        .close(&TerminalHandle {
            id: terminal_id,
            scope,
        })
        .await
}

use crate::{lock, portable_update as update, AppState, Engine};
use serde::Serialize;
use std::{
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, WebviewWindow};
use tokio::sync::watch;

const VERSION: &str = crate::package_check::VERSION;
const TTL: Duration = Duration::from_secs(300);

#[derive(Default)]
pub(crate) struct Runtime {
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    operation: Option<Operation>,
    available: Option<Available>,
}

struct Operation {
    cancel: watch::Sender<bool>,
    committing: bool,
}

struct Available {
    policy: update::Policy,
    update: update::VerifiedUpdate,
    checked: Instant,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Info {
    state: &'static str,
    version: Option<String>,
    current_version: &'static str,
    size: Option<u64>,
}

fn info(state: &'static str, release: Option<&update::Manifest>) -> Info {
    Info {
        state,
        current_version: VERSION,
        version: release.map(|item| item.version.clone()),
        size: release.map(|item| item.size),
    }
}

fn main_only(window: &WebviewWindow) -> Result<(), String> {
    if window.label() == "main" {
        Ok(())
    } else {
        Err("Check for updates from the main Trayvora window.".into())
    }
}

fn exe() -> Result<PathBuf, String> {
    std::env::current_exe().map_err(|error| error.to_string())
}

fn folder(exe: &Path) -> Result<&Path, String> {
    exe.parent()
        .ok_or("Trayvora has no application directory.".into())
}

fn operation(state: &mut State) -> Result<watch::Receiver<bool>, String> {
    if state.operation.is_some() {
        return Err("An update operation is already running.".into());
    }
    let (cancel, rx) = watch::channel(false);
    state.operation = Some(Operation {
        cancel,
        committing: false,
    });
    Ok(rx)
}

#[tauri::command]
pub(crate) async fn confirm_update_boot(window: WebviewWindow) -> Result<(), String> {
    main_only(&window)?;
    let plan = {
        let mut args = std::env::args_os().skip(1);
        if !args
            .next()
            .is_some_and(|arg| arg == "--portable-update-health")
        {
            return Ok(());
        }
        let plan = args.next().ok_or("Missing update startup plan.")?;
        if args.next().is_some() {
            return Err("Unexpected update startup arguments.".into());
        }
        plan
    };
    static ACKNOWLEDGEMENT: OnceLock<Result<(), String>> = OnceLock::new();
    tauri::async_runtime::spawn_blocking(move || {
        ACKNOWLEDGEMENT
            .get_or_init(|| crate::update_apply::acknowledge_startup(Path::new(&plan)))
            .clone()
    })
    .await
    .map_err(|_| "Could not confirm the updated application startup.")?
}

#[tauri::command]
pub(crate) async fn check_portable_update(
    window: WebviewWindow,
    engine: AppState<'_>,
) -> Result<Info, String> {
    main_only(&window)?;
    let exe = exe()?;
    let policy = update::load_policy(folder(&exe)?, VERSION)?;
    let cancel = {
        let mut state = lock(&engine.updates.state)?;
        state.available = None;
        if policy.is_none() {
            return Ok(info("unconfigured", None));
        }
        operation(&mut state)?
    };
    let policy = policy.expect("policy was checked");
    let result = update::check(&policy, cancel).await;
    let mut state = lock(&engine.updates.state)?;
    state.operation = None;
    match result {
        Ok(update) => {
            let result = info("available", Some(update.manifest()));
            state.available = Some(Available {
                policy,
                update,
                checked: Instant::now(),
            });
            Ok(result)
        }
        Err(message) if message == "No newer Rust portable update is available." => {
            Ok(info("current", None))
        }
        Err(message) => Err(message),
    }
}

fn require_idle(engine: &Engine) -> Result<(), String> {
    {
        let audio = lock(&engine.audio)?;
        if audio.recording.is_some() || audio.stop.is_some() {
            return Err("Finish audio recording or playback before restarting.".into());
        }
    }
    if lock(&engine.question_stop)?.is_some()
        || lock(&engine.jobs)?.values().any(|group| !group.is_empty())
    {
        return Err("Finish or stop active agent tasks before restarting.".into());
    }
    if !engine.terminals.list()?.is_empty() {
        return Err("Close interactive agent terminals before restarting.".into());
    }
    Ok(())
}

fn progress(app: &AppHandle, phase: &str, received: u64, total: u64) {
    let _ = app.emit_to(
        "main",
        "portable-update-progress",
        serde_json::json!({
            "phase": phase, "received": received, "total": total
        }),
    );
}

#[tauri::command]
pub(crate) async fn apply_portable_update(
    app: AppHandle,
    window: WebviewWindow,
    engine: AppState<'_>,
) -> Result<(), String> {
    main_only(&window)?;
    require_idle(&engine)?;
    let exe = exe()?;
    let folder = folder(&exe)?;
    let policy = update::load_policy(folder, VERSION)?
        .ok_or("Configure a trusted Rust update channel first.")?;
    let (update, cancel) = {
        let mut state = lock(&engine.updates.state)?;
        let available = state
            .available
            .as_ref()
            .filter(|found| found.checked.elapsed() <= TTL)
            .ok_or("Check for updates before downloading.")?;
        if available.policy != policy {
            return Err("The update channel changed. Check for updates again.".into());
        }
        (available.update.clone(), operation(&mut state)?)
    };
    let result = async {
        let staging = tempfile::Builder::new()
            .prefix(".trayvora-download-")
            .tempdir_in(folder)
            .map_err(|error| {
                format!("Could not create an update directory beside Trayvora: {error}")
            })?;
        let mut previous = Instant::now() - Duration::from_secs(1);
        progress(&app, "downloading", 0, update.manifest().size);
        let staged = update::stage(&update, &policy, staging.path(), cancel.clone(), |state| {
            if previous.elapsed() >= Duration::from_millis(140) || state.received == state.total {
                progress(&app, "downloading", state.received, state.total);
                previous = Instant::now();
            }
        })
        .await?;
        progress(
            &app,
            "verifying",
            update.manifest().size,
            update.manifest().size,
        );
        let (verified, trust, file) = (update.clone(), policy.clone(), staged.path.clone());
        tauri::async_runtime::spawn_blocking(move || {
            update::verify_staged(&verified, &trust, &file)
        })
        .await
        .map_err(|error| error.to_string())??;
        let fresh =
            update::load_policy(folder, VERSION)?.ok_or("The update channel was removed.")?;
        if fresh != policy {
            return Err("The update channel changed. Check for updates again.".into());
        }
        require_idle(&engine)?;
        {
            let mut state = lock(&engine.updates.state)?;
            if *cancel.borrow() {
                return Err("Update cancelled.".into());
            }
            state
                .operation
                .as_mut()
                .ok_or("The update operation ended.")?
                .committing = true;
        }
        progress(
            &app,
            "restarting",
            update.manifest().size,
            update.manifest().size,
        );
        crate::update_apply::start_worker(&exe, &update, &fresh, &staged.path).await?;
        Ok::<(), String>(())
    }
    .await;
    {
        let mut state = lock(&engine.updates.state)?;
        if result.is_err() {
            state.operation = None;
        }
    }
    result?;
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_millis(140)).await;
        app.exit(0);
    });
    Ok(())
}

#[tauri::command]
pub(crate) fn cancel_portable_update(
    window: WebviewWindow,
    engine: AppState<'_>,
) -> Result<(), String> {
    main_only(&window)?;
    if let Some(operation) = lock(&engine.updates.state)?.operation.as_ref() {
        if operation.committing {
            return Err("Trayvora is already restarting.".into());
        }
        operation.cancel.send_replace(true);
    }
    Ok(())
}

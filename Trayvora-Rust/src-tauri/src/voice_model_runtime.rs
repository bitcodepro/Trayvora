use crate::{lock, whisper_models, AppState};
use serde::Serialize;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
    time::SystemTime,
};
use tauri::{AppHandle, Emitter};
use tokio::sync::watch;

#[derive(Default)]
pub(crate) struct Runtime {
    active: Mutex<Option<watch::Sender<bool>>>,
    checked: Mutex<BTreeMap<String, (u64, SystemTime)>>,
}

pub(crate) fn directory() -> Result<PathBuf, String> {
    std::env::current_exe()
        .map_err(|error| error.to_string())?
        .parent()
        .map(|folder| folder.join("models"))
        .ok_or("Trayvora has no application directory.".into())
}

fn fingerprint(path: &Path) -> Option<(u64, SystemTime)> {
    let metadata = fs::symlink_metadata(path).ok()?;
    Some((metadata.len(), metadata.modified().ok()?))
}

#[derive(Serialize)]
pub(crate) struct Row {
    id: &'static str,
    filename: &'static str,
    bytes: u64,
    state: &'static str,
}

#[tauri::command]
pub(crate) fn list_whisper_models(engine: AppState<'_>) -> Result<Vec<Row>, String> {
    let directory = directory()?;
    let checked = lock(&engine.whisper_downloads.checked)?;
    whisper_models::models()
        .iter()
        .map(|model| {
            let status = whisper_models::status(&directory, model.id)?;
            let verified = status.state == "unverified"
                && checked.get(model.id).is_some_and(|value| {
                    fingerprint(&directory.join(model.filename)).as_ref() == Some(value)
                });
            Ok(Row {
                id: model.id,
                filename: model.filename,
                bytes: model.bytes,
                state: if verified {
                    "verified"
                } else if status.state == "unverified"
                    && whisper_models::needs_replacement(model.id)
                {
                    "invalid"
                } else {
                    status.state
                },
            })
        })
        .collect()
}

async fn run(app: &AppHandle, runtime: &Runtime, id: &str, fetch: bool) -> Result<(), String> {
    let directory = directory()?;
    let receiver = {
        let mut active = lock(&runtime.active)?;
        if active.is_some() {
            return Err("A Whisper model operation is already running.".into());
        }
        let (sender, receiver) = watch::channel(false);
        *active = Some(sender);
        receiver
    };
    let result = if fetch {
        whisper_models::download(&directory, id, receiver, |progress| {
            let _ = app.emit_to("main", "whisper-model-progress", progress);
        })
        .await
    } else {
        whisper_models::verify(&directory, id, receiver).await
    };
    *lock(&runtime.active)? = None;
    let local = result?;
    if let Some(value) = fingerprint(&local) {
        lock(&runtime.checked)?.insert(id.into(), value);
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn download_whisper_model(
    app: AppHandle,
    engine: AppState<'_>,
    id: String,
) -> Result<(), String> {
    run(&app, &engine.whisper_downloads, &id, true).await
}

#[tauri::command]
pub(crate) async fn verify_whisper_model(
    app: AppHandle,
    engine: AppState<'_>,
    id: String,
) -> Result<(), String> {
    run(&app, &engine.whisper_downloads, &id, false).await
}

#[tauri::command]
pub(crate) fn cancel_whisper_model(engine: AppState<'_>) -> Result<(), String> {
    if let Some(sender) = lock(&engine.whisper_downloads.active)?.as_ref() {
        sender.send_replace(true);
    }
    Ok(())
}

use serde::Serialize;
use tauri::{
    AppHandle, Emitter, Manager, PhysicalPosition, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
};

use crate::{lock, voice_routes::Mode, voice_runtime, AppState, Engine};

const LABEL: &str = "floating-voice";

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Indicator {
    phase: &'static str,
    error: Option<String>,
}

impl Default for Indicator {
    fn default() -> Self {
        Self {
            phase: "idle",
            error: None,
        }
    }
}

pub(crate) fn update(app: &AppHandle, engine: &Engine, phase: &'static str, error: Option<&str>) {
    let state = Indicator {
        phase,
        error: error.map(|error| error.chars().take(180).collect()),
    };
    if let Ok(mut current) = lock(&engine.voice_indicator) {
        *current = state.clone();
        let _ = app.emit_to(LABEL, "voice-indicator", state);
    }
}

fn require_widget(window: &WebviewWindow) -> Result<(), String> {
    if window.label() == LABEL {
        Ok(())
    } else {
        Err("This command belongs to the floating voice agent.".into())
    }
}

pub(crate) fn show(app: &AppHandle) -> Result<(), String> {
    if let Some(window) = app.get_webview_window(LABEL) {
        return window.show().map_err(|error| error.to_string());
    }
    let window = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("index.html".into()))
        .data_directory(crate::data_directory()?.join("webview"))
        .initialization_script("window.__TRAYVORA_SURFACE__='floating-voice';")
        .title("Trayvora voice agent")
        .inner_size(98.0, 83.0)
        .resizable(false)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .focused(false)
        .visible(false)
        .build()
        .map_err(|error| error.to_string())?;
    let monitor = app
        .get_webview_window("main")
        .and_then(|main| main.current_monitor().ok().flatten());
    if let Some(monitor) = monitor {
        let area = monitor.work_area();
        let margin = (22.0 * monitor.scale_factor()) as i32;
        let width = (98.0 * monitor.scale_factor()) as i32;
        let x = area.position.x + (area.size.width as i32 - width - margin).max(0);
        let y = area.position.y + margin;
        let _ = window.set_position(PhysicalPosition::new(x, y));
    }
    window.show().map_err(|error| error.to_string())
}

#[tauri::command]
pub(crate) async fn show_floating_voice(
    app: AppHandle,
    window: WebviewWindow,
) -> Result<(), String> {
    if window.label() != "main" {
        return Err("Open the floating voice agent from Trayvora.".into());
    }
    show(&app)
}

#[tauri::command]
pub(crate) fn get_voice_indicator(
    window: WebviewWindow,
    engine: AppState<'_>,
) -> Result<Indicator, String> {
    require_widget(&window)?;
    Ok(lock(&engine.voice_indicator)?.clone())
}

#[tauri::command]
pub(crate) async fn toggle_floating_voice(
    app: AppHandle,
    window: WebviewWindow,
    engine: AppState<'_>,
) -> Result<(), String> {
    require_widget(&window)?;
    voice_runtime::toggle(&app, engine.inner(), Mode::AutoSend).await
}

#[tauri::command]
pub(crate) fn hide_floating_voice(
    window: WebviewWindow,
    engine: AppState<'_>,
) -> Result<(), String> {
    require_widget(&window)?;
    if matches!(
        lock(&engine.voice_indicator)?.phase,
        "recording" | "transcribing"
    ) {
        return Err("Stop the recording before hiding the agent.".into());
    }
    window.hide().map_err(|error| error.to_string())
}

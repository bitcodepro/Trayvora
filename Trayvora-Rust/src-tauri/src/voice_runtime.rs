use crate::{
    begin_recording_for, configured_shortcuts, current_settings, decision_runtime,
    finish_recording_for, lock, openai_questions, queue, queue_runtime, shortcut_event,
    show_workspace,
    voice_routes::{Completion, Mode, Route, Source, StartAction, VoiceRoutes},
    AppState, CaptureSource, Engine, Session, Settings,
};
use serde::Serialize;
use std::{
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tauri::{
    AppHandle, Emitter, Manager, PhysicalPosition, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
};
use tokio::sync::watch;

const REVIEW: &str = "voice-review";
#[derive(Clone)]
struct Target {
    room: String,
    recipient: String,
    voice_mode: bool,
}
#[derive(Default)]
pub(crate) struct Runtime {
    routes: Mutex<VoiceRoutes>,
    target: Mutex<Option<Target>>,
    review: Mutex<Option<String>>,
    external: Mutex<Option<(String, Option<crate::external_dictation::Target>)>>,
    capture_gate: tokio::sync::Mutex<()>,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn require_window(window: &WebviewWindow, label: &str) -> Result<(), String> {
    if window.label() == label {
        Ok(())
    } else {
        Err("This voice action belongs to another window.".into())
    }
}

#[tauri::command]
pub(crate) fn set_voice_target(
    window: WebviewWindow,
    engine: AppState<'_>,
    id: Option<String>,
    recipient: String,
    voice_mode: Option<bool>,
) -> Result<(), String> {
    require_window(&window, "main")?;
    if !matches!(recipient.as_str(), "codex" | "claude" | "both") {
        return Err("Choose a voice recipient.".into());
    }
    if let Some(id) = &id {
        uuid::Uuid::parse_str(id).map_err(|_| "Invalid discussion ID.")?;
    }
    let voice_mode = voice_mode.unwrap_or(false);
    let mut target = lock(&engine.voice_runtime.target)?;
    let mut audio = lock(&engine.audio)?;
    if audio
        .reply_room
        .as_ref()
        .is_some_and(|room| !voice_mode || id.as_ref() != Some(room))
    {
        if let Some(stop) = &audio.stop {
            stop.send_replace(true);
        }
        audio.reply_room = None;
    }
    *target = id.map(|room| Target {
        room,
        recipient,
        voice_mode,
    });
    Ok(())
}

pub(crate) fn start_reply_audio(
    engine: &Engine,
    room: &str,
) -> Result<Option<watch::Receiver<bool>>, String> {
    let target = lock(&engine.voice_runtime.target)?;
    if !target
        .as_ref()
        .is_some_and(|target| target.voice_mode && target.room == room)
    {
        return Ok(None);
    }
    let mut audio = lock(&engine.audio)?;
    crate::power::require_awake()?;
    if audio.recording.is_some() || audio.stop.is_some() {
        return Ok(None);
    }
    let (stop, receiver) = watch::channel(false);
    audio.stop = Some(stop);
    audio.reply_room = Some(room.into());
    Ok(Some(receiver))
}

#[tauri::command]
pub(crate) async fn toggle_discussion_mic(
    window: WebviewWindow,
    app: AppHandle,
    engine: AppState<'_>,
) -> Result<bool, String> {
    require_window(&window, "main")?;
    let mode = if lock(&engine.voice_runtime.target)?
        .as_ref()
        .is_some_and(|target| target.voice_mode)
    {
        Mode::AutoSend
    } else {
        Mode::Dictate
    };
    toggle(&app, &engine, mode).await?;
    Ok(lock(&engine.voice_runtime.routes)?.active_id().is_some())
}

pub(crate) fn route(
    session: &Session,
    settings: &Settings,
    recipient: &str,
) -> Result<Route, String> {
    let agents = if recipient == "both" {
        vec!["codex".into(), "claude".into()]
    } else {
        vec![recipient.into()]
    };
    let audience = decision_runtime::capture(session, settings, &agents);
    let route = Route {
        room: session.id.clone(),
        recipient: recipient.into(),
        generation: serde_json::to_string(&audience).map_err(|error| error.to_string())?,
    };
    route.validate()?;
    Ok(route)
}

async fn capture_route(engine: &Engine, mode: Mode) -> Result<Option<Route>, String> {
    if mode == Mode::AutoSend && current_settings(engine)?.follow_active_ide {
        if let Some(ide) = crate::ide_bridge::active_target().await? {
            return ide_route(engine, ide).map(Some);
        }
    }
    current_route(engine)
}

fn current_route(engine: &Engine) -> Result<Option<Route>, String> {
    let Some(Target {
        room: id,
        recipient,
        ..
    }) = lock(&engine.voice_runtime.target)?.clone()
    else {
        return Ok(None);
    };
    let _settings = lock(&engine.route_settings)?;
    route(
        &engine.store.get_session(&id)?,
        &current_settings(engine)?,
        &recipient,
    )
    .map(Some)
}

fn ide_route(engine: &Engine, ide: crate::ide_bridge::Target) -> Result<Route, String> {
    use crate::ide_bridge::Agent;
    let active = lock(&engine.voice_runtime.target)?
        .as_ref()
        .map(|target| target.room.clone());
    let _guard = lock(&engine.route_settings)?;
    let settings = current_settings(engine)?;
    let (key, recipient) = match ide.agent {
        Agent::Codex => ("codex-desktop", "codex"),
        Agent::Claude => ("claude", "claude"),
    };
    let id = ide.id.to_string();
    let mut matches = engine
        .store
        .list_sessions()?
        .into_iter()
        .filter(|session| {
            session
                .provider_sessions
                .get(key)
                .is_some_and(|value| value.eq_ignore_ascii_case(&id))
        })
        .collect::<Vec<_>>();
    if let Some(session) = matches
        .iter()
        .find(|session| Some(&session.id) == active.as_ref())
    {
        return route(session, &settings, recipient);
    }
    if matches.len() != 1 {
        return Err(
            "Link the exact IDE chat in a single Trayvora discussion before sending voice input."
                .into(),
        );
    }
    route(
        &matches.pop().expect("single matched discussion"),
        &settings,
        recipient,
    )
}

fn deliver(
    app: &AppHandle,
    engine: &Arc<Engine>,
    pinned: &Route,
    text: String,
) -> Result<(), String> {
    let settings_guard = lock(&engine.route_settings)?;
    let settings = current_settings(engine)?;
    let mut entry = queue::Entry::new(pinned.recipient.clone(), text, vec![], Default::default())?;
    entry.voice_route = Some(pinned.clone());
    let entry_id = entry.id.clone();
    let result = queue_runtime::enqueue_checked(app, engine, &pinned.room, entry, |session| {
        if route(session, &settings, &pinned.recipient)? != *pinned {
            return Err("The voice discussion or agent route changed. Record again.".into());
        }
        Ok(())
    });
    drop(settings_guard);
    match result {
        Ok(_) => Ok(()),
        Err(_)
            if engine.store.get_session(&pinned.room).is_ok_and(|s| {
                s.queue.iter().any(|entry| entry.id == entry_id)
                    || s.messages
                        .iter()
                        .any(|message| message.delivery_id.as_deref() == Some(entry_id.as_str()))
            }) =>
        {
            Ok(())
        }
        Err(error) => Err(error),
    }
}

pub(crate) fn is_active(engine: &Engine, id: &str) -> bool {
    lock(&engine.voice_runtime.routes).is_ok_and(|state| state.active_id() == Some(id))
}

pub(crate) fn set_tray_status(app: &AppHandle, status: &str) {
    if let Some(tray) = app.tray_by_id("trayvora") {
        let _ = tray.set_tooltip(Some(status));
    }
}

pub(crate) fn cancel_audio(app: &AppHandle, engine: &Engine) -> Result<(), String> {
    let pending = {
        let mut audio = lock(&engine.audio)?;
        if let Some(stop) = audio.stop.as_ref() {
            stop.send_replace(true);
        }
        let mut routes = lock(&engine.voice_runtime.routes)?;
        if let Some(id) = routes.active_id().map(str::to_owned) {
            routes.cancel(&id);
        }
        audio.recording.take()
    };
    drop(pending);
    set_tray_status(app, "Trayvora");
    crate::floating_voice::update(app, engine, "idle", None);
    Ok(())
}

pub(crate) fn cancel_for_power(app: &AppHandle, engine: &Engine) -> Result<(), String> {
    cancel_audio(app, engine)?;
    *lock(&engine.voice_runtime.external)? = None;
    let mut active = lock(&engine.voice_runtime.review)?;
    lock(&engine.voice_runtime.routes)?.cancel_all();
    *active = None;
    if let Some(window) = app.get_webview_window(REVIEW) {
        let _ = window.hide();
    }
    Ok(())
}

pub(crate) async fn toggle(
    app: &AppHandle,
    engine: &Arc<Engine>,
    mode: Mode,
) -> Result<(), String> {
    let result = toggle_capture(app, engine, mode).await;
    if let Err(error) = &result {
        crate::error_log::write(&engine.data_root, "Voice shortcut", Some(&format!("{mode:?}")), error);
        crate::activity_log::add("Error", error.clone());
    }
    if result.is_err() {
        crate::diagnostics::record(
            &engine.data_root,
            crate::diagnostics::Event::VoiceActionFailed,
        );
    }
    if mode == Mode::AutoSend && lock(&engine.voice_runtime.routes)?.active_id().is_none() {
        match &result {
            Ok(()) => crate::floating_voice::update(app, engine, "idle", None),
            Err(error) => crate::floating_voice::update(app, engine, "error", Some(error)),
        }
    }
    result
}

async fn toggle_capture(app: &AppHandle, engine: &Arc<Engine>, mode: Mode) -> Result<(), String> {
    let _gate = engine
        .voice_runtime
        .capture_gate
        .try_lock()
        .map_err(|_| "An audio action is already starting or processing.")?;
    let directed = matches!(mode, Mode::AutoSend | Mode::Review);
    let source = if mode == Mode::System {
        Source::SystemLoopback
    } else {
        Source::Microphone
    };
    let target = if directed && lock(&engine.voice_runtime.routes)?.active_id().is_none() {
        capture_route(engine, mode).await?
    } else {
        None
    };
    let action = lock(&engine.voice_runtime.routes)?.start(mode, source, target, now())?;
    let visible = mode == Mode::Dictate;
    match action {
        StartAction::Started { capture_id } => {
            if matches!(mode, Mode::Anywhere | Mode::DesktopDictation) {
                let desktop = mode == Mode::DesktopDictation;
                let target = crate::external_dictation::capture(desktop);
                if desktop && target.is_none() {
                    lock(&engine.voice_runtime.routes)?.cancel(&capture_id);
                    return Err("Focus the Codex Desktop composer before dictating into it.".into());
                }
                *lock(&engine.voice_runtime.external)? = Some((capture_id.clone(), target));
            }
            let engine_owned = engine.clone();
            let id = capture_id.clone();
            let capture = if source == Source::SystemLoopback {
                CaptureSource::System
            } else {
                CaptureSource::Microphone
            };
            let started = tauri::async_runtime::spawn_blocking(move || {
                begin_recording_for(&engine_owned, capture, Some((&id, mode)))
            })
            .await
            .map_err(|error| error.to_string())
            .and_then(|result| result);
            if let Err(error) = started {
                lock(&engine.voice_runtime.routes)?.cancel(&capture_id);
                return Err(error);
            }
            if !is_active(engine, &capture_id) {
                return Ok(());
            }
            crate::activity_log::add(
                "Recording",
                if source == Source::SystemLoopback {
                    "Listening to the computer sound."
                } else {
                    "Listening to the microphone."
                },
            );
            set_tray_status(app, "Trayvora · Recording");
            if mode == Mode::AutoSend {
                crate::floating_voice::update(app, engine, "recording", None);
            }
            if visible {
                show_workspace(app);
                shortcut_event(app, "recording", None);
            }
            Ok(())
        }
        StartAction::StopRequested { capture_id } => {
            if visible {
                shortcut_event(app, "transcribing", None);
            }
            set_tray_status(app, "Trayvora · Transcribing");
            if mode == Mode::AutoSend {
                crate::floating_voice::update(app, engine, "transcribing", None);
            }
            let finished = finish_recording_for(engine, Some(&capture_id)).await;
            set_tray_status(app, "Trayvora");
            if !is_active(engine, &capture_id) {
                return Ok(());
            }
            let text = match finished {
                Ok(text) => {
                    crate::activity_log::add(
                        "Recognized",
                        match text.trim().chars().count() {
                            0 => "No speech detected.".to_owned(),
                            count => format!("{count} characters."),
                        },
                    );
                    text
                }
                Err(error) => {
                    lock(&engine.voice_runtime.routes)?.cancel(&capture_id);
                    return Err(error);
                }
            };
            let current = if directed {
                capture_route(engine, mode).await.ok().flatten()
            } else {
                None
            };
            let result = lock(&engine.voice_runtime.routes)?.complete(
                &capture_id,
                &text,
                current.as_ref(),
                now(),
            )?;
            match result {
                Completion::Composer { text } => {
                    show_workspace(app);
                    shortcut_event(app, "finished", Some(text));
                    Ok(())
                }
                Completion::External { text, codex_only } => {
                    let target = lock(&engine.voice_runtime.external)?
                        .take()
                        .filter(|(id, _)| id == &capture_id)
                        .and_then(|(_, target)| target);
                    let delivery = tauri::async_runtime::spawn_blocking(move || {
                        crate::external_dictation::deliver(target, codex_only, text)
                    })
                    .await
                    .map_err(|error| error.to_string())?;
                    match delivery {
                        crate::external_dictation::Delivered::Typed => {
                            set_tray_status(app, "Trayvora · Dictation inserted")
                        }
                        crate::external_dictation::Delivered::Clipboard => {
                            set_tray_status(app, "Trayvora · Dictation copied to the clipboard")
                        }
                        crate::external_dictation::Delivered::Draft(text) => {
                            show_workspace(app);
                            shortcut_event(app, "finished", Some(text));
                        }
                    }
                    Ok(())
                }
                Completion::Send { route, text } => deliver(app, engine, &route, text),
                Completion::Review { token, .. } => present_review(app, engine, token),
                Completion::Quick { text } => {
                    let read_aloud = reads_answer_aloud(engine, mode);
                    question(app, engine, openai_questions::Mode::Short, text, read_aloud).await
                }
                Completion::Deep { text } => {
                    let read_aloud = reads_answer_aloud(engine, mode);
                    question(app, engine, openai_questions::Mode::Long, text, read_aloud).await
                }
                Completion::NoSpeech => {
                    if visible {
                        shortcut_event(app, "nospeech", None);
                    }
                    set_tray_status(app, "Trayvora · No speech detected");
                    Ok(())
                }
                Completion::Draft { text } => {
                    show_workspace(app);
                    shortcut_event(app, "draft", Some(text));
                    Ok(())
                }
            }
        }
    }
}

/// Computer-sound questions are always answered aloud; voice questions only when read-aloud
/// (Voice mode) is on (C# VoiceOverlay.AskQuestionAsync).
fn reads_answer_aloud(engine: &Engine, mode: Mode) -> bool {
    answer_aloud(
        mode,
        lock(&engine.voice_runtime.target)
            .ok()
            .and_then(|target| target.as_ref().map(|target| target.voice_mode))
            .unwrap_or(false),
    )
}

fn answer_aloud(mode: Mode, read_aloud: bool) -> bool {
    mode == Mode::System || read_aloud
}

async fn question(
    app: &AppHandle,
    engine: &Engine,
    mode: openai_questions::Mode,
    text: String,
    read_aloud: bool,
) -> Result<(), String> {
    let kind = if matches!(mode, openai_questions::Mode::Short) {
        "quick"
    } else {
        "deep"
    };
    crate::activity_log::add(
        "OpenAI",
        format!("Request sent ({kind} question, {} characters).", text.chars().count()),
    );
    let history = crate::ask_question(app, engine, mode, &text).await?;
    if let Some(last) = history.exchanges.last() {
        crate::activity_log::add(
            "OpenAI",
            format!("Answer received ({} characters).", last.answer.chars().count()),
        );
    }
    let _ = app.emit(
        "voice-question-finished",
        serde_json::json!({"mode":mode,"history":history}),
    );
    if read_aloud {
        if let Some(last) = history.exchanges.last() {
            crate::play_speech(engine, &last.answer, None).await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_computer_sound_or_read_aloud_speaks_the_answer() {
        assert!(answer_aloud(Mode::System, false));
        assert!(!answer_aloud(Mode::Quick, false));
        assert!(!answer_aloud(Mode::Deep, false));
        assert!(answer_aloud(Mode::Quick, true));
        assert!(answer_aloud(Mode::Deep, true));
    }
}

fn present_review(app: &AppHandle, engine: &Arc<Engine>, token: String) -> Result<(), String> {
    {
        let mut active = lock(&engine.voice_runtime.review)?;
        if let Some(old) = active.replace(token.clone()) {
            lock(&engine.voice_runtime.routes)?.dismiss_review(&old);
        }
    }
    let result = (|| {
        let window = match app.get_webview_window(REVIEW) {
            Some(window) => window,
            None => WebviewWindowBuilder::new(app, REVIEW, WebviewUrl::App("index.html".into()))
                .data_directory(engine.data_root.join("webview"))
                .title("Trayvora · Review voice message")
                .initialization_script("window.__TRAYVORA_SURFACE__='voice-review';")
                .inner_size(540.0, 265.0)
                .resizable(false)
                .decorations(false)
                .always_on_top(true)
                .skip_taskbar(true)
                .visible(false)
                .build()
                .map_err(|error| error.to_string())?,
        };
        let monitor = app
            .get_webview_window("main")
            .and_then(|main| main.current_monitor().ok().flatten());
        if let Some(monitor) = monitor {
            let area = monitor.work_area();
            let width = (540.0 * monitor.scale_factor()) as i32;
            let x = area.position.x + (area.size.width as i32 - width).max(0) / 2;
            let y = area.position.y + (22.0 * monitor.scale_factor()) as i32;
            let _ = window.set_position(PhysicalPosition::new(x, y));
        }
        window.show().map_err(|error| error.to_string())?;
        let _ = window.set_focus();
        let _ = app.emit_to(REVIEW, "voice-review-changed", ());
        Ok(())
    })();
    if result.is_err() {
        dismiss(app, engine, &token)?;
    } else {
        let (app, engine) = (app.clone(), engine.clone());
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(Duration::from_millis(crate::voice_routes::REVIEW_TTL_MS)).await;
            let _ = dismiss(&app, &engine, &token);
        });
    }
    result
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReviewView {
    id: String,
    text: String,
    target_label: String,
    send_shortcut: Option<String>,
    theme: serde_json::Value,
    appearance: serde_json::Value,
}

#[tauri::command]
pub(crate) fn get_voice_review(
    window: WebviewWindow,
    engine: AppState<'_>,
) -> Result<Option<ReviewView>, String> {
    require_window(&window, REVIEW)?;
    let Some(id) = lock(&engine.voice_runtime.review)?.clone() else {
        return Ok(None);
    };
    let Some(Completion::Review { text, route, .. }) =
        lock(&engine.voice_runtime.routes)?.review_payload(&id, now())
    else {
        return Ok(None);
    };
    let title = engine.store.get_session(&route.room)?.title;
    let recipient = match route.recipient.as_str() {
        "claude" => "Claude",
        "both" => "Codex and Claude",
        _ => "Codex",
    };
    let settings = engine.store.load_settings()?;
    Ok(Some(ReviewView {
        id,
        text,
        target_label: format!("{recipient} · {title}"),
        send_shortcut: configured_shortcuts(&engine)?.send_review,
        theme: settings["theme"].clone(),
        appearance: settings["appearance"].clone(),
    }))
}

#[tauri::command]
pub(crate) fn send_voice_review(
    app: AppHandle,
    window: WebviewWindow,
    engine: AppState<'_>,
    id: String,
    text: String,
) -> Result<(), String> {
    require_window(&window, REVIEW)?;
    let current = current_route(&engine)?
        .ok_or("The voice discussion changed. Discard this review and record again.")?;
    let mut token = lock(&engine.voice_runtime.review)?;
    if token.as_deref() != Some(id.as_str()) {
        return Err("This voice review is no longer active.".into());
    }
    lock(&engine.voice_runtime.routes)?.commit_review(
        &id,
        &text,
        &current,
        now(),
        |route, text| deliver(&app, engine.inner(), &route, text),
    )?;
    *token = None;
    let _ = window.hide();
    Ok(())
}

#[tauri::command]
pub(crate) fn discard_voice_review(
    app: AppHandle,
    window: WebviewWindow,
    engine: AppState<'_>,
    id: String,
) -> Result<(), String> {
    require_window(&window, REVIEW)?;
    dismiss(&app, &engine, &id)
}

fn dismiss(app: &AppHandle, engine: &Engine, token: &str) -> Result<(), String> {
    let mut active = lock(&engine.voice_runtime.review)?;
    if active.as_deref() == Some(token) {
        lock(&engine.voice_runtime.routes)?.dismiss_review(token);
        *active = None;
        if let Some(window) = app.get_webview_window(REVIEW) {
            let _ = window.hide();
        }
        let _ = app.emit_to(REVIEW, "voice-review-changed", ());
    }
    Ok(())
}

pub(crate) fn submit_shortcut(app: &AppHandle) {
    if app
        .get_webview_window(REVIEW)
        .is_some_and(|window| window.is_visible().unwrap_or(false))
    {
        let _ = app.emit_to(REVIEW, "voice-review-send", ());
    }
}

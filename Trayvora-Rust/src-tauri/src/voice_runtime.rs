use crate::{
    begin_recording_for, configured_shortcuts, current_settings, finish_recording_for, lock,
    openai_questions, queue, queue_runtime, shortcut_event, show_workspace,
    voice_routes::{Completion, Mode, Route, Source, StartAction, VoiceRoutes},
    AppState, CaptureSource, Engine, Session, Settings,
};
use serde::Serialize;
use std::{
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tauri::{
    AppHandle, Emitter, Manager, PhysicalPosition, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
};
use tokio::sync::watch;

const REVIEW: &str = "voice-review";
#[derive(Clone, PartialEq, Eq)]
struct Target {
    room: String,
    recipient: String,
    voice_mode: bool,
    delivery: crate::collaboration::Delivery,
}
#[derive(Default)]
pub(crate) struct Runtime {
    routes: Mutex<VoiceRoutes>,
    target: Mutex<Option<Target>>,
    selection: AtomicU64,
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
    delivery: Option<crate::collaboration::Delivery>,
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
    let mut delivery = delivery.unwrap_or_default();
    delivery.plan_id = None;
    let selected = id.map(|room| Target {
        room,
        recipient,
        voice_mode,
        delivery,
    });
    if *target != selected {
        *target = selected;
        engine
            .voice_runtime
            .selection
            .fetch_add(1, Ordering::AcqRel);
    }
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
    delivery: &crate::collaboration::Delivery,
) -> Result<Route, String> {
    use sha2::{Digest, Sha256};
    let mut delivery = delivery.clone();
    // A typed draft's preview hashes its own text. Voice has a separate snapshot.
    delivery.plan_id = None;
    let plan = crate::collaboration::plan(recipient, Some(delivery.clone()))?;
    let mut agents = Vec::new();
    for step in plan.initial.iter().chain(&plan.follow) {
        let agent = step.agent.id().to_owned();
        if !agents.contains(&agent) {
            agents.push(agent);
        }
    }
    // The transcript is not available at microphone start. Pin a potential
    // phrase-based reviewer as well, so inference cannot pick up a changed chat.
    if delivery.reply_only() && !delivery.explicit && recipient != "both" {
        agents.push(
            if recipient == "claude" {
                "codex"
            } else {
                "claude"
            }
            .into(),
        );
    }
    let bindings = queue::Bindings::capture(session, settings, &agents);
    let key = serde_json::to_vec(&(bindings, settings.follow_active_ide))
        .map_err(|error| error.to_string())?;
    let route = Route {
        room: session.id.clone(),
        recipient: recipient.into(),
        generation: format!("{:x}", Sha256::digest(key)),
        delivery,
        selection: 0,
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

fn selected(engine: &Engine) -> Result<(Option<Target>, u64), String> {
    let target = lock(&engine.voice_runtime.target)?;
    Ok((
        target.clone(),
        engine.voice_runtime.selection.load(Ordering::Acquire),
    ))
}

fn current_route(engine: &Engine) -> Result<Option<Route>, String> {
    let (target, selection) = selected(engine)?;
    let Some(target) = target else {
        return Ok(None);
    };
    let _settings = lock(&engine.route_settings)?;
    let mut route = route(
        &engine.store.get_session(&target.room)?,
        &current_settings(engine)?,
        &target.recipient,
        &target.delivery,
    )?;
    route.selection = selection;
    Ok(Some(route))
}

fn ide_route(engine: &Engine, ide: crate::ide_bridge::Target) -> Result<Route, String> {
    use crate::ide_bridge::Agent;
    let (active, selection) = selected(engine)?;
    let _guard = lock(&engine.route_settings)?;
    let settings = current_settings(engine)?;
    let (key, recipient) = match ide.agent {
        Agent::Codex => ("codex-desktop", "codex"),
        Agent::Claude => ("claude", "claude"),
    };
    let id = ide.id.to_string();
    let matches = engine
        .store
        .discussion_index()?
        .into_iter()
        .filter(|session| {
            session
                .provider_sessions
                .get(key)
                .is_some_and(|value| value.eq_ignore_ascii_case(&id))
        })
        .collect::<Vec<_>>();
    let session = matches
        .iter()
        .find(|s| active.as_ref().is_some_and(|t| t.room == s.id))
        .or_else(|| {
            if matches.len() == 1 {
                matches.first()
            } else {
                None
            }
        })
        .ok_or(
            "Link the exact IDE chat in a single Trayvora discussion before sending voice input.",
        )?;
    // Candidate lookup needs only metadata. Pin the route from the selected
    // record and verify its thread is still the one observed in the IDE.
    let selected = engine.store.get_session(&session.id)?;
    let session = &selected;
    if !session.provider_sessions.get(key).is_some_and(|thread| thread.eq_ignore_ascii_case(&id)) {
        return Err("The linked IDE chat changed. Select it again before sending voice input.".into());
    }
    if let Some(target) = active.filter(|t| t.room == session.id && t.recipient == recipient) {
        let mut pinned = route(session, &settings, recipient, &target.delivery)?;
        pinned.selection = selection;
        return Ok(pinned);
    }
    // Following an external IDE thread must not import a different discussion's workflow.
    route(
        session,
        &settings,
        recipient,
        &crate::collaboration::Delivery {
            explicit: true,
            ..Default::default()
        },
    )
}

fn voice_entry(
    pinned: &Route,
    text: String,
    infer: impl FnOnce() -> Option<crate::collaboration::Next>,
) -> Result<queue::Entry, String> {
    let delivery = if pinned.recipient == "both" {
        pinned.delivery.clone()
    } else {
        pinned.delivery.clone().with_phrase(infer)
    };
    let mut entry = queue::Entry::new(pinned.recipient.clone(), text, vec![], delivery)?;
    // After a durable commit, changing the visible discussion must not invalidate
    // an otherwise correct queued turn. Bindings and models remain pinned.
    entry.voice_route = Some(Route {
        selection: 0,
        ..pinned.clone()
    });
    Ok(entry)
}

fn store_transcript(
    session: &mut Session,
    pinned: &Route,
    text: &str,
    reason: &str,
) -> Result<(), String> {
    if pinned.room != session.id {
        return Err("The original voice discussion is no longer available.".into());
    }
    if text.trim().is_empty() || text.contains('\0') {
        return Err("No recoverable transcript.".into());
    }
    // NotSent has no scheduler reservation and requires an explicit Restore
    // draft. In particular, neither a typed draft nor its attachments are consumed.
    let mut entry = queue::Entry::new(
        pinned.recipient.clone(),
        text.into(),
        vec![],
        pinned.delivery.clone(),
    )
    .or_else(|_| {
        queue::Entry::new(
            pinned.recipient.clone(),
            text.into(),
            vec![],
            crate::collaboration::Delivery {
                explicit: true,
                ..Default::default()
            },
        )
    })?;
    entry.status = queue::Status::NotSent;
    entry.error = Some(reason.into());
    let mut message = crate::message("user", &entry.recipient, text.into(), "not-sent");
    message.id = entry.post_id.clone();
    message.delivery_id = Some(entry.id.clone());
    message.error = entry.error.clone();
    session.messages.push(message);
    session.queue.push(entry);
    session.updated_at = crate::storage::now();
    Ok(())
}

/// Failure does not insert text into the current composer or revive a deleted room.
fn preserve_transcript(
    app: &AppHandle,
    engine: &Engine,
    pinned: Option<&Route>,
    text: &str,
    error: &str,
) -> String {
    if text.trim().is_empty() {
        return error.into();
    }
    let reason = format!("Voice message not sent. {error}");
    if let Some(original) = pinned {
        if let Ok((saved, ())) = engine
            .store
            .update_session_preserving_reply(&original.room, |s| {
                store_transcript(s, original, text, &reason)
            })
        {
            crate::publish_session(app, &saved);
            return format!("{reason} Use Restore draft in the original discussion.");
        }
    }
    show_workspace(app);
    let _ = app.emit_to(
        "main",
        "voice-transcript-recovery",
        serde_json::json!({
            "text":text,"reason":reason,"room":pinned.map(|p|p.room.as_str())
        }),
    );
    reason
}

fn deliver(
    app: &AppHandle,
    engine: &Arc<Engine>,
    pinned: &Route,
    text: String,
) -> Result<(), String> {
    let settings_guard = lock(&engine.route_settings)?;
    let settings = current_settings(engine)?;
    let mut stripped=None;
    let mut entry = voice_entry(pinned, text.clone(), || {
        let (next, rest)=crate::key_phrases::detect(&engine.data_root, &pinned.recipient, text.trim())?;
        stripped=rest;
        Some(next)
    })?;
    if let Some(routed)=stripped {entry.typed=Some(text);entry.text=routed;}
    let entry_id = entry.id.clone();
    let result = queue_runtime::enqueue_checked(app, engine, &pinned.room, entry, |session| {
        let mut actual = route(session, &settings, &pinned.recipient, &pinned.delivery)?;
        if pinned.selection != 0 {
            actual.selection = engine.voice_runtime.selection.load(Ordering::Acquire);
        }
        if actual != *pinned {
            return Err(
                "The voice discussion, selected agent, or plan changed before sending.".into(),
            );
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
    let directed = matches!(mode, Mode::AutoSend | Mode::Review | Mode::Dictate);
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
            let (captured, result) = {
                let mut routes = lock(&engine.voice_runtime.routes)?;
                if routes.active_id() != Some(&capture_id) {
                    return Ok(());
                }
                let pinned = routes.captured_route(&capture_id);
                let completed = routes.complete(&capture_id, &text, current.as_ref(), now());
                (pinned, completed)
            };
            let result = match result {
                Ok(done) => done,
                Err(error) if directed => {
                    return Err(preserve_transcript(
                        app,
                        engine,
                        captured.as_ref(),
                        &text,
                        &error,
                    ))
                }
                Err(error) => return Err(error),
            };
            match result {
                Completion::Composer { text } => {
                    show_workspace(app);
                    app.emit_to(
                        "main",
                        "voice-shortcut",
                        serde_json::json!({
                            "phase":"finished", "text":text,"discussion":true,
                            "room":captured.as_ref().map(|p|p.room.as_str()),
                            "recipient":captured.as_ref().map(|p|p.recipient.as_str())
                        }),
                    )
                    .map_err(|error| {
                        preserve_transcript(
                            app,
                            engine,
                            captured.as_ref(),
                            &text,
                            &error.to_string(),
                        )
                    })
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
                Completion::Send { route, text } => deliver(app, engine, &route, text.clone())
                    .map_err(|error| preserve_transcript(app, engine, Some(&route), &text, &error)),
                Completion::Review {
                    token, text, route, ..
                } => present_review(app, engine, token)
                    .map_err(|error| preserve_transcript(app, engine, Some(&route), &text, &error)),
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
mod route_tests {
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
        target_label: match route.delivery.next {
            crate::collaboration::Next::Relay => format!("{recipient} → review · {title}"),
            crate::collaboration::Next::Discuss => format!("{recipient} → discussion · {title}"),
            crate::collaboration::Next::Reply if route.delivery.verify_latest => {
                format!("{recipient} · verify patch · {title}")
            }
            _ => format!("{recipient} · {title}"),
        },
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
    let current = current_route(&engine).ok().flatten();
    let mut token = lock(&engine.voice_runtime.review)?;
    if token.as_deref() != Some(id.as_str()) {
        return Err("This voice review is no longer active.".into());
    }
    let mut routes = lock(&engine.voice_runtime.routes)?;
    let captured = match routes.review_payload(&id, now()) {
        Some(Completion::Review { route, .. }) => Some(route),
        _ => None,
    };
    if text.trim().is_empty()
        || text.len() > crate::voice_routes::MAX_TEXT_BYTES
        || text.contains('\0')
    {
        return Err("Enter a non-empty review within the voice text limit.".into());
    }
    let sent = match current {
        Some(current) => routes.commit_review(&id, &text, &current, now(), |route, text| {
            deliver(&app, engine.inner(), &route, text)
        }),
        None => Err("The selected discussion changed before sending.".into()),
    };
    routes.dismiss_review(&id);
    *token = None;
    drop(routes);
    drop(token);
    let _ = window.hide();
    sent.map_err(|error| {
        let reason = preserve_transcript(&app, &engine, captured.as_ref(), &text, &error);
        shortcut_event(&app, "error", Some(reason.clone()));
        reason
    })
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collaboration::{Delivery, Next, ReviewMode};

    fn room() -> Session {
        serde_json::from_value(serde_json::json!({
            "id":"a","title":"First","updatedAt":0,"workspace":"project",
            "claudeBinding":{"profile":"test-profile","workspace":"project","title":"Test","threadId":"reviewer"}
        })).unwrap()
    }

    #[test]
    fn voice_plan_includes_both_chats_and_settings_and_does_not_import_a_draft_stamp() {
        let settings = Settings::default();
        let mut session = room();
        let delivery = Delivery {
            next: Next::Discuss,
            rounds: Some(2),
            pause_before_handoff: true,
            review_mode: ReviewMode::Independent,
            plan_id: Some("typed input".into()),
            ..Default::default()
        };
        let mut pinned = route(&session, &settings, "codex", &delivery).unwrap();
        pinned.selection = 12;
        let item = voice_entry(&pinned, "hello".into(), || panic!("explicit discussion")).unwrap();
        assert_eq!(item.touches, ["codex", "claude"]);
        assert_eq!(item.delivery.rounds, Some(2));
        assert!(item.delivery.pause_before_handoff);
        assert_eq!(item.delivery.review_mode, ReviewMode::Independent);
        assert!(item.delivery.plan_id.is_none());
        let committed = item.voice_route.unwrap();
        assert_eq!(
            committed,
            route(&session, &settings, "codex", &delivery).unwrap()
        );
        session.claude_effort = Some("low".into());
        assert_ne!(
            committed,
            route(&session, &settings, "codex", &delivery).unwrap()
        );
        session.claude_effort = None;
        session.codex_model = Some("test-model".into());
        assert_ne!(
            committed,
            route(&session, &settings, "codex", &delivery).unwrap()
        );
        session.codex_model = None;
        session.shared_brief = Some("new instructions".into());
        assert_ne!(
            committed,
            route(&session, &settings, "codex", &delivery).unwrap()
        );
        session.shared_brief = None;
        session.workspace = Some("another".into());
        assert_ne!(
            committed,
            route(&session, &settings, "codex", &delivery).unwrap()
        );
        session.workspace = Some("project".into());
        session.claude_binding.as_mut().unwrap().thread_id = "another".into();
        assert_ne!(
            committed,
            route(&session, &settings, "codex", &delivery).unwrap()
        );
    }

    #[test]
    fn voice_uses_shared_phrase_logic_unless_the_user_made_an_explicit_choice() {
        let session = room();
        let mut pinned = route(
            &session,
            &Settings::default(),
            "codex",
            &Delivery::default(),
        )
        .unwrap();
        let item = voice_entry(&pinned, "ask Claude".into(), || Some(Next::Relay)).unwrap();
        assert_eq!(item.delivery.next, Next::Relay);
        pinned.delivery.explicit = true;
        let item = voice_entry(&pinned, "ask Claude".into(), || {
            panic!("explicit direct route")
        })
        .unwrap();
        assert_eq!(item.touches, ["codex"]);
    }

    #[test]
    fn failed_voice_delivery_is_a_recoverable_record_not_a_runnable_turn() {
        let mut session = room();
        let pinned = route(
            &session,
            &Settings::default(),
            "codex",
            &Delivery {
                next: Next::Relay,
                ..Default::default()
            },
        )
        .unwrap();
        session.draft = Some(queue::Draft {
            text: "my typed message".into(),
            recipient: "claude".into(),
            delivery: Default::default(),
            attachment_ids: vec!["attachment".into()],
        });
        store_transcript(
            &mut session,
            &pinned,
            "voice message",
            "destination changed",
        )
        .unwrap();
        let recovered: Session =
            serde_json::from_value(serde_json::to_value(&session).unwrap()).unwrap();
        let draft = recovered.draft.as_ref().unwrap();
        assert_eq!(draft.text, "my typed message");
        assert_eq!(draft.attachment_ids, ["attachment"]);
        assert_eq!(draft.recipient, "claude");
        assert!(queue::select_ready(&recovered.queue, &[]).is_empty());
        assert_eq!(recovered.queue[0].status, queue::Status::NotSent);
        assert_eq!(recovered.messages[0].status, "not-sent");
        let restore = queue::Draft::from(&recovered.queue[0]);
        assert_eq!(restore.text, "voice message");
        assert_eq!(restore.delivery.next, Next::Relay);
        assert_eq!(restore.recipient, "codex");
        session.id = "other".into();
        assert!(store_transcript(&mut session, &pinned, "private", "stale").is_err());
        assert_eq!(session.messages.len(), 1);
    }
}

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod account_login;
mod account_probe;
mod account_runtime;
mod activity_log;
mod activity_runtime;
mod agent_activity;
mod attachments;
mod audio_files;
mod audio_playback;
mod autostart;
mod capture;
mod chat_folders;
mod claude_binding;
mod claude_cli;
mod claude_followup;
mod claude_history;
mod claude_permissions;
mod codex_desktop;
mod codex_registry;
mod collaboration;
mod command_runtime;
mod decision_runtime;
mod decisions;
mod delivery_runtime;
mod desktop_registration;
mod diagnostics;
mod discussion_folders;
mod error_log;
mod exclusive_file;
mod explorer_runtime;
mod explorer_watch;
mod external_dictation;
mod floating_voice;
mod folder_runtime;
mod hotkeys;
mod html_preview;
mod ide_bridge;
mod key_phrases;
mod legacy_appearance;
mod legacy_catalog;
mod legacy_import;
mod legacy_links;
mod legacy_preferences;
mod legacy_preferences_runtime;
mod legacy_shell;
mod loopback;
mod maintenance;
mod mcp;
mod media_encoding;
mod media_image;
mod media_runtime;
mod microphone;
mod notifications;
mod openai_audio;
mod openai_http;
mod openai_questions;
mod package_check;
mod portable_update;
mod power;
mod preview_diff;
mod preview_runtime;
mod preview_syntax;
mod provider_commands;
mod providers;
mod queue;
mod queue_runtime;
mod reconciliation;
mod request_history;
mod secret;
mod session_changes;
mod shared_explorer;
mod shell_settings;
mod storage;
mod team_profiles;
mod terminal_commands;
mod terminal_pty;
mod terminal_runtime;
mod tray;
mod update_apply;
mod update_runtime;
mod usage;
mod voice;
mod voice_model_runtime;
mod voice_preferences;
mod voice_routes;
mod voice_runtime;
mod volume_wheel;
mod whisper_models;
mod windows_speech;
mod workbench;
mod workspace;
mod workspace_actions;
mod workspace_git;

use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    io,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};
use storage::{Message, Session, Store};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::{oneshot, watch};
use uuid::Uuid;

#[derive(Clone, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
struct Settings {
    theme: String,
    codex_path: Option<String>,
    claude_path: Option<String>,
    claude_profile: Option<PathBuf>,
    whisper_path: Option<PathBuf>,
    whisper_model_path: Option<PathBuf>,
    #[serde(deserialize_with = "pane_width")]
    sessions_width: Option<u16>,
    #[serde(deserialize_with = "pane_width")]
    files_width: Option<u16>,
    /// Message box height set with the divider above it; missing means the default.
    #[serde(deserialize_with = "pane_width", skip_serializing_if = "Option::is_none")]
    composer_height: Option<u16>,
    allow_appearance_mcp: bool,
    transcription_backend: TranscriptionBackend,
    speech_backend: SpeechBackend,
    openai_transcription_model: String,
    openai_voice: String,
    /// OpenAI speed multiplier, separate from the Windows voice rate (C# PlaybackOptions).
    openai_speed: f32,
    speech_rate: i32,
    openai_question_model: String,
    allow_audio_mcp: bool,
    follow_active_ide: bool,
    notify_replies: bool,
    plain_replies: bool,
    appearance: serde_json::Value,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: "dark".into(),
            codex_path: None,
            claude_path: None,
            claude_profile: None,
            whisper_path: None,
            whisper_model_path: None,
            sessions_width: None,
            files_width: None,
            composer_height: None,
            allow_appearance_mcp: false,
            transcription_backend: TranscriptionBackend::Whisper,
            speech_backend: SpeechBackend::Windows,
            openai_transcription_model: "gpt-transcribe".into(),
            openai_voice: "marin".into(),
            openai_speed: 1.15,
            speech_rate: 0,
            openai_question_model: openai_questions::DEFAULT_MODEL.into(),
            allow_audio_mcp: false,
            follow_active_ide: false,
            notify_replies: false,
            plain_replies: false,
            appearance: serde_json::Value::Null,
        }
    }
}

/// A dragged splitter measures fractional pixels (262.19…); keep the nearest whole width instead of
/// refusing the whole settings save.
fn pane_width<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<u16>, D::Error> {
    let value = Option::<f64>::deserialize(deserializer)?;
    value
        .map(|width| {
            if width.is_finite() && (0.0..=f64::from(u16::MAX)).contains(&width) {
                Ok(width.round() as u16)
            } else {
                Err(serde::de::Error::custom(
                    "Panel width is outside the supported range.",
                ))
            }
        })
        .transpose()
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum TranscriptionBackend {
    Whisper,
    #[serde(rename = "openai")]
    OpenAi,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum SpeechBackend {
    Windows,
    #[serde(rename = "openai")]
    OpenAi,
}

struct Engine {
    store: Store,
    recovery: reconciliation::Recovery,
    route_settings: Mutex<()>,
    claude_active: claude_binding::ActiveChats,
    data_root: PathBuf,
    discussion_folders: Mutex<discussion_folders::FolderTree>,
    explorer: explorer_runtime::ExplorerCache,
    previews: preview_runtime::PreviewCache,
    media_slots: tokio::sync::Semaphore,
    accounts: account_runtime::Accounts,
    terminals: terminal_runtime::TerminalRuntime,
    attachments: attachments::AttachmentStore,
    pending_cleanup: Mutex<std::collections::BTreeSet<String>>,
    working_directory: PathBuf,
    jobs: Mutex<queue_runtime::Jobs>,
    approvals: Mutex<HashMap<String, delivery_runtime::PendingApproval>>,
    shortcuts: Mutex<hotkeys::Shortcuts>,
    recording_directory: PathBuf,
    audio: Mutex<AudioState>,
    voice_runtime: voice_runtime::Runtime,
    voice_indicator: Mutex<floating_voice::Indicator>,
    whisper_downloads: voice_model_runtime::Runtime,
    updates: update_runtime::Runtime,
    power_subscription: Mutex<usize>,
    question_stop: Mutex<Option<watch::Sender<bool>>>,
}
type AppState<'a> = State<'a, Arc<Engine>>;

#[derive(Default)]
struct AudioState {
    stop: Option<watch::Sender<bool>>,
    reply_room: Option<String>,
    recording: Option<ActiveRecording>,
    last_recording: Option<RecordingSummary>,
}

/// Live meter while recording, then the summary of the last recording (C# "loudest level").
#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
struct RecordingSummary {
    recording: bool,
    level: f32,
    loudest: f32,
    seconds: f64,
    silent: bool,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum CaptureSource {
    Microphone,
    System,
}

struct ActiveRecording {
    owner: Option<String>,
    language: String,
    recording: Recording,
    transcriber: Transcriber,
}

enum Recording {
    Microphone(microphone::Recorder),
    System(loopback::Recorder),
}
impl Recording {
    fn start(
        source: CaptureSource,
        output: PathBuf,
        microphone: Option<&str>,
    ) -> Result<Self, String> {
        match source {
            CaptureSource::Microphone => {
                microphone::Recorder::start_named(output, microphone).map(Self::Microphone)
            }
            CaptureSource::System => loopback::Recorder::start(output).map(Self::System),
        }
    }
    fn stop(self) -> Result<PathBuf, String> {
        match self {
            Self::Microphone(recorder) => recorder.stop(),
            Self::System(recorder) => recorder.stop(),
        }
    }
    fn level(&self) -> Arc<capture::Level> {
        match self {
            Self::Microphone(recorder) => recorder.level(),
            Self::System(recorder) => recorder.level(),
        }
    }
}

#[tauri::command]
fn get_recording_level(engine: AppState<'_>) -> Result<Option<RecordingSummary>, String> {
    let state = lock(&engine.audio)?;
    Ok(match &state.recording {
        Some(active) => {
            let level = active.recording.level();
            Some(RecordingSummary {
                recording: true,
                level: level.current(),
                loudest: level.loudest(),
                seconds: level.seconds(),
                silent: false,
            })
        }
        None => state.last_recording,
    })
}

fn lock<T>(mutex: &Mutex<T>) -> Result<std::sync::MutexGuard<'_, T>, String> {
    mutex
        .lock()
        .map_err(|_| "Application state is unavailable.".into())
}

fn choose_title(title: &str) -> Result<String, String> {
    let clean = title.trim();
    if clean.is_empty() || clean.chars().count() > 120 {
        return Err("Enter a title of 1 to 120 characters.".into());
    }
    Ok(clean.to_owned())
}

#[tauri::command]
fn list_sessions(engine: AppState<'_>) -> Result<Vec<Session>, String> {
    engine.store.list_sessions()
}
#[tauri::command]
fn get_session(engine: AppState<'_>, id: String) -> Result<Session, String> {
    engine.store.get_session(&id)
}
#[tauri::command]
fn create_session(
    engine: AppState<'_>,
    title: Option<String>,
    parent: Option<String>,
) -> Result<Session, String> {
    folder_runtime::create_session(
        &engine,
        choose_title(title.as_deref().unwrap_or("New session"))?,
        parent.as_deref(),
    )
}
#[tauri::command]
fn import_session(engine: AppState<'_>, path: PathBuf) -> Result<Session, String> {
    engine.store.import_legacy(&path)
}

pub(crate) fn edit_session(
    engine: &Engine,
    id: &str,
    edit: impl FnOnce(&mut Session) -> Result<(), String>,
) -> Result<Session, String> {
    let jobs = lock(&engine.jobs)?;
    if jobs.contains_key(id) {
        return Err("Stop the active response before changing this session.".into());
    }
    engine
        .store
        .update_session(id, |session| {
            edit(session)?;
            session.updated_at = storage::now();
            Ok(())
        })
        .map(|(session, ())| session)
}

#[tauri::command]
fn rename_session(engine: AppState<'_>, id: String, title: String) -> Result<Session, String> {
    edit_session(&engine, &id, |session| {
        session.title = choose_title(&title)?;
        Ok(())
    })
}
#[tauri::command]
async fn delete_session(
    engine: AppState<'_>,
    id: String,
) -> Result<folder_runtime::Deletion, String> {
    let engine = engine.inner().clone();
    tauri::async_runtime::spawn_blocking(move || folder_runtime::delete_session(&engine, &id))
        .await
        .map_err(|error| error.to_string())?
}
#[tauri::command]
fn set_workspace(
    engine: AppState<'_>,
    id: String,
    workspace: Option<String>,
) -> Result<Session, String> {
    edit_session(&engine, &id, |session| {
        if let Some(path) = &workspace {
            let dir = PathBuf::from(path);
            if !dir.is_absolute() || !dir.is_dir() {
                return Err("Choose an existing workspace folder.".into());
            }
        }
        if session.workspace != workspace {
            require_empty_queue(session)?;
            let old = session.effective_workspace().map(str::to_owned);
            session.workspace = workspace;
            if old.as_deref() == session.effective_workspace() {
                return Ok(());
            }
            // A provider session belongs to the workspace where it was started.
            session.provider_sessions.remove("codex");
            session.provider_sessions.remove("codex-app");
            if !session.provider_sessions.contains_key("codex-desktop") {
                decision_runtime::rotate_binding(session, "codex");
            }
            if session.claude_binding.is_none() {
                session.provider_sessions.remove("claude");
                session.claude_run_profile = None;
                decision_runtime::rotate_binding(session, "claude");
            }
        }
        Ok(())
    })
}

fn window_theme(theme: &str) -> Option<tauri::Theme> {
    match theme {
        "system" => None,
        "light" => Some(tauri::Theme::Light),
        _ => Some(tauri::Theme::Dark),
    }
}

fn sync_window_theme(app: &AppHandle, theme: &str) {
    if let Some(window) = app.get_webview_window("main") {
        if let Err(error) = window.set_theme(window_theme(theme)) {
            eprintln!("Trayvora: could not update the window theme: {error}");
        }
    }
}

fn current_settings(engine: &Engine) -> Result<Settings, String> {
    let mut settings: Settings=serde_json::from_value(engine.store.load_settings()?).map_err(|error| error.to_string())?;
    if let Ok(model)=openai_audio::transcription_model(&settings.openai_transcription_model){settings.openai_transcription_model=model.to_owned();}
    Ok(settings)
}
#[tauri::command]
fn get_settings(engine: AppState<'_>) -> Result<Settings, String> {
    current_settings(&engine)
}
#[tauri::command]
fn save_settings(
    app: AppHandle,
    engine: AppState<'_>,
    mut settings: Settings,
) -> Result<Settings, String> {
    let _route_settings = lock(&engine.route_settings)?;
    if let Some(profile) = settings.claude_profile.as_deref() {
        if !profile.is_absolute() || !profile.is_dir() {
            return Err("Choose an existing absolute Claude profile folder.".into());
        }
    }
    if !matches!(settings.theme.as_str(), "dark" | "light" | "system") {
        return Err("Choose Light, Dark or System.".into());
    }
    for width in [settings.sessions_width, settings.files_width]
        .into_iter()
        .flatten()
    {
        if !(140..=720).contains(&width) {
            return Err("Panel width is outside the supported range.".into());
        }
    }
    if settings
        .composer_height
        .is_some_and(|height| !(60..=2000).contains(&height))
    {
        return Err("Message box height is outside the supported range.".into());
    }
    settings.openai_transcription_model=openai_audio::transcription_model(&settings.openai_transcription_model)?.into();
    if !matches!(
        settings.openai_voice.as_str(),
        "alloy"
            | "ash"
            | "coral"
            | "echo"
            | "fable"
            | "nova"
            | "onyx"
            | "sage"
            | "shimmer"
            | "verse"
            | "ballad"
            | "marin"
            | "cedar"
    ) {
        return Err("Choose a supported OpenAI voice.".into());
    }
    if !(-10..=10).contains(&settings.speech_rate) {
        return Err("Set a playback rate between -10 and 10.".into());
    }
    if !settings.openai_speed.is_finite() || !(0.25..=4.0).contains(&settings.openai_speed) {
        return Err("Set an OpenAI speed between 0.25 and 4.".into());
    }
    if settings.openai_question_model.is_empty()
        || settings.openai_question_model.len() > 100
        || !settings
            .openai_question_model
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-._".contains(&byte))
    {
        return Err("Enter a valid OpenAI question model.".into());
    }
    let mut value = serde_json::to_value(&settings).map_err(|error| error.to_string())?;
    value
        .as_object_mut()
        .expect("settings object")
        .remove("appearance");
    let updated = mcp::update_settings(&engine.data_root, |mut stored| {
        for (key, value) in value.as_object().expect("settings object") {
            stored[key] = value.clone();
        }
        Ok(stored)
    })?;
    drop(_route_settings);
    sync_window_theme(&app, &settings.theme);
    serde_json::from_value(updated).map_err(|error| error.to_string())
}

#[tauri::command]
fn get_appearance_schema(engine: AppState<'_>) -> Result<serde_json::Value, String> {
    Ok(mcp::appearance_schema(&engine.store.load_settings()?))
}

#[tauri::command]
fn patch_appearance(engine: AppState<'_>, patch: serde_json::Value) -> Result<Settings, String> {
    let saved = mcp::patch_from_ui(&engine.data_root, &patch)?;
    serde_json::from_value(saved).map_err(|error| error.to_string())
}

#[tauri::command]
fn get_mcp_config(engine: AppState<'_>) -> Result<String, String> {
    let executable = std::env::current_exe()
        .map_err(|error| error.to_string())?
        .display()
        .to_string();
    let root = engine.data_root.display().to_string();
    Ok(format!("[mcp_servers.trayvora]\ncommand = {}\nargs = [\"--mcp\"]\nenv = {{ TRAYVORA_RUST_DATA_DIR = {} }}",
        serde_json::json!(executable), serde_json::json!(root)))
}

#[tauri::command]
fn list_attachments(
    engine: AppState<'_>,
    id: String,
) -> Result<Vec<attachments::Attachment>, String> {
    engine.store.get_session(&id)?;
    engine.attachments.list(&id)
}

#[tauri::command]
async fn add_attachments(
    engine: AppState<'_>,
    id: String,
    paths: Vec<PathBuf>,
) -> Result<Vec<attachments::Attachment>, String> {
    let engine = engine.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        engine
            .attachments
            .add_checked(&id, &paths, || engine.store.require_attachment_session(&id))
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn attach_clipboard_image(
    window: tauri::WebviewWindow,
    engine: AppState<'_>,
    id: String,
    bytes: Vec<u8>,
) -> Result<Vec<attachments::Attachment>, String> {
    if window.label() != "main" || bytes.is_empty() || bytes.len() > 8 * 1024 * 1024 {
        return Err("Paste an image up to 8 MB in the main composer.".into());
    }
    let engine = engine.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let extension = match image::guess_format(&bytes) {
            Ok(image::ImageFormat::Png) => "png",
            Ok(image::ImageFormat::Jpeg) => "jpg",
            Ok(image::ImageFormat::Gif) => "gif",
            Ok(image::ImageFormat::WebP) => "webp",
            _ => return Err("Clipboard image must be PNG, JPEG, GIF or WebP.".into()),
        };
        let temporary =
            tempfile::tempdir_in(&engine.recording_directory).map_err(|error| error.to_string())?;
        let image = temporary
            .path()
            .join(format!("Clipboard image.{extension}"));
        std::fs::write(&image, bytes).map_err(|error| error.to_string())?;
        engine.attachments.add_checked(&id, &[image], || {
            engine.store.require_attachment_session(&id)
        })
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
fn remove_attachment(
    engine: AppState<'_>,
    id: String,
    attachment_id: String,
) -> Result<Vec<attachments::Attachment>, String> {
    let jobs = lock(&engine.jobs)?;
    if jobs.contains_key(&id) {
        return Err("Stop the active response before removing an attachment.".into());
    }
    let session = engine.store.get_session(&id)?;
    if session.queue.iter().any(|entry| {
        entry.status == queue::Status::Queued && entry.attachment_ids.contains(&attachment_id)
    }) {
        return Err("Remove the waiting message before removing its attachment.".into());
    }
    if session
        .messages
        .iter()
        .any(|message| message.attachment_ids.contains(&attachment_id))
    {
        return Err(
            "This attachment belongs to a saved message. Uncheck it to remove it from the draft."
                .into(),
        );
    }
    engine.attachments.remove(&id, &attachment_id)?;
    engine.attachments.list(&id)
}

#[tauri::command]
async fn preview_attachment(
    engine: AppState<'_>,
    id: String,
    attachment_id: String,
) -> Result<attachments::Preview, String> {
    let engine = engine.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        engine.store.get_session(&id)?;
        engine.attachments.preview(&id, &attachment_id)
    })
    .await
    .map_err(|error| error.to_string())?
}

fn attachment_prompt(
    engine: &Engine,
    id: &str,
    text: &str,
    ids: &[String],
) -> Result<String, String> {
    // Paths of all attachments, with readable text files included whole (see attachments.rs).
    engine.attachments.prompt(id, text, ids, true)
}

#[tauri::command]
async fn list_desktop_threads(
    engine: AppState<'_>,
    cursor: Option<String>,
) -> Result<codex_desktop::ThreadPage, String> {
    let settings = current_settings(&engine)?;
    let executable = providers::native_codex(settings.codex_path.as_deref())?;
    let mut connection = codex_desktop::Client::connect(&executable, None).await?;
    let result = connection.list_threads(cursor).await;
    connection.close().await;
    result
}

/// The models the default Codex profile offers, for the composer's Codex model picker.
#[tauri::command]
async fn codex_models(
    engine: AppState<'_>,
    id: Option<String>,
) -> Result<Vec<codex_desktop::CodexModel>, String> {
    let settings = current_settings(&engine)?;
    // Ask the Codex profile and executable this discussion's next request will use, as
    // captured for a delivery, so a linked Desktop chat is offered only its own models.
    let route = match id {
        Some(id) => {
            let session = engine.store.get_session(&id)?;
            decision_runtime::capture(&session, &settings, &["codex".to_owned()])
                .routes
                .into_iter()
                .next()
        }
        None => None,
    };
    let configured = match &route {
        Some(route) => route.executable.clone(),
        None => settings.codex_path.clone(),
    };
    let profile = route
        .as_ref()
        .and_then(|route| route.profile.as_deref())
        .map(std::path::Path::new);
    let executable = providers::native_codex(configured.as_deref())?;
    let mut connection = codex_desktop::Client::connect(&executable, profile).await?;
    let result = connection.list_models().await;
    connection.close().await;
    result
}

#[derive(Serialize)]
struct ClaudeCatalog {
    profile: PathBuf,
    chats: Vec<claude_history::ClaudeChat>,
}

#[tauri::command]
async fn list_claude_chats(engine: AppState<'_>) -> Result<ClaudeCatalog, String> {
    let settings = current_settings(&engine)?;
    let profile = claude_history::profile(settings.claude_profile.as_deref())?;
    tauri::async_runtime::spawn_blocking(move || {
        let chats = claude_history::find(&profile)?;
        Ok(ClaudeCatalog { profile, chats })
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn link_claude_chat(
    app: AppHandle,
    engine: AppState<'_>,
    id: String,
    chat_id: Option<String>,
    profile: Option<PathBuf>,
) -> Result<Session, String> {
    let choice = if let Some(chat_id) = chat_id {
        let settings = current_settings(&engine)?;
        let selected = claude_history::profile(settings.claude_profile.as_deref())?;
        if profile.as_ref() != Some(&selected) {
            return Err("The Claude profile changed. Open the chat picker again.".into());
        }
        let selected_path = selected.clone();
        let chat = tauri::async_runtime::spawn_blocking(move || {
            claude_history::lookup(&selected_path, &chat_id)
        })
        .await
        .map_err(|error| error.to_string())??;
        Some(claude_binding::ClaudeBinding {
            profile: selected,
            workspace: chat.workspace,
            title: chat.title,
            thread_id: chat.id,
        })
    } else {
        None
    };
    let _route_settings = lock(&engine.route_settings)?;
    if let Some(choice) = &choice {
        let settings = current_settings(&engine)?;
        let selected = claude_history::profile(settings.claude_profile.as_deref())?;
        if selected != choice.profile {
            return Err("The Claude profile changed. Open the chat picker again.".into());
        }
    }
    let session = edit_session(&engine, &id, |session| {
        require_empty_queue(session)?;
        if session.claude_binding != choice
            || (choice.is_none() && session.provider_sessions.contains_key("claude"))
        {
            decision_runtime::rotate_binding(session, "claude");
            session.claude_run_profile = None;
            if let Some(choice) = &choice {
                session
                    .provider_sessions
                    .insert("claude".into(), choice.thread_id.clone());
            } else {
                session.provider_sessions.remove("claude");
            }
            session.claude_binding = choice;
        }
        Ok(())
    })?;
    publish_session(&app, &session);
    Ok(session)
}

#[tauri::command]
fn create_desktop_thread(engine: AppState<'_>, id: String) -> Result<Session, String> {
    edit_session(&engine, &id, |session| {
        require_empty_queue(session)?;
        if !session.desktop_draft {
            decision_runtime::rotate_binding(session, "codex");
            session.provider_sessions.remove("codex-desktop");
            session.desktop_draft = true;
        }
        Ok(())
    })
}

#[tauri::command]
fn link_desktop_thread(
    engine: AppState<'_>,
    id: String,
    thread_id: Option<String>,
) -> Result<Session, String> {
    edit_session(&engine, &id, |session| {
        require_empty_queue(session)?;
        if session.desktop_draft
            || session.provider_sessions.get("codex-desktop") != thread_id.as_ref()
        {
            decision_runtime::rotate_binding(session, "codex");
        }
        session.desktop_draft = false;
        if let Some(thread) = thread_id {
            Uuid::parse_str(&thread).map_err(|_| "Invalid Codex Desktop thread ID.")?;
            session
                .provider_sessions
                .insert("codex-desktop".into(), thread);
        } else {
            session.provider_sessions.remove("codex-desktop");
        }
        Ok(())
    })
}

#[tauri::command]
async fn steer_message(
    engine: AppState<'_>,
    id: String,
    text: String,
    agent: Option<String>,
) -> Result<(), String> {
    let agent = agent.as_deref().unwrap_or("codex");
    let name = match agent {
        "claude" => "Claude",
        "codex" => "Codex",
        _ => return Err("Choose Codex or Claude.".into()),
    };
    let text = text.trim();
    if text.is_empty() || text.len() > 32 * 1024 {
        return Err("Enter an update up to 32 KB.".into());
    }
    let sender = steering_sender(&engine, &id, agent, None)?
        .ok_or("This turn does not support live updates.")?;
    deliver_steering(sender, name, text).await
}

fn steering_sender(
    engine: &Engine,
    id: &str,
    agent: &str,
    expected_delivery: Option<&str>,
) -> Result<Option<tokio::sync::mpsc::Sender<codex_desktop::Steering>>, String> {
    let jobs = lock(&engine.jobs)?;
    Ok(jobs.get(id).and_then(|group| {
        group
            .iter()
            .filter(|(delivery, _)| expected_delivery.is_none_or(|expected| *delivery == expected))
            .find_map(|(_, job)| job.steering.get(agent).cloned())
    }))
}

async fn deliver_steering(
    sender: tokio::sync::mpsc::Sender<codex_desktop::Steering>,
    name: &str,
    text: &str,
) -> Result<(), String> {
    let (ack, reply) = oneshot::channel();
    sender
        .try_send(codex_desktop::Steering {
            text: text.into(),
            ack,
        })
        .map_err(|_| {
            format!("{name} is no longer accepting updates or its update queue is full.")
        })?;
    tokio::time::timeout(Duration::from_secs(35), reply)
        .await
        .map_err(|_| format!("{name} did not acknowledge the update in time."))?
        .map_err(|_| format!("{name} finished before confirming the update."))?
}

fn workspace_root(engine: &Engine, id: &str) -> Result<String, String> {
    engine
        .store
        .get_session(id)?
        .effective_workspace()
        .map(str::to_owned)
        .ok_or_else(|| "Choose a workspace folder first.".into())
}
#[tauri::command]
async fn list_files(
    engine: AppState<'_>,
    id: String,
    relative: Option<String>,
) -> Result<Vec<workspace::FileEntry>, String> {
    let root = workspace_root(&engine, &id)?;
    tauri::async_runtime::spawn_blocking(move || {
        workspace::list_files(&root, &relative.unwrap_or_default())
    })
    .await
    .map_err(|error| error.to_string())?
}
#[tauri::command]
async fn read_file(engine: AppState<'_>, id: String, relative: String) -> Result<String, String> {
    let root = workspace_root(&engine, &id)?;
    tauri::async_runtime::spawn_blocking(move || workspace::read_file(&root, &relative))
        .await
        .map_err(|error| error.to_string())?
}
#[tauri::command]
async fn git_changes(engine: AppState<'_>, id: String) -> Result<String, String> {
    let root = workspace_root(&engine, &id)?;
    let status = workspace_git::status(std::path::Path::new(&root)).await?;
    let mut lines: Vec<_> = status
        .changes
        .into_iter()
        .map(|change| format!("{} {}", change.status, change.path))
        .collect();
    lines.extend(status.warnings);
    if status.truncated {
        lines.push("Git results were truncated.".into());
    }
    Ok(lines.join("\n"))
}

#[tauri::command]
async fn read_diff(engine: AppState<'_>, id: String, relative: String) -> Result<String, String> {
    let root = workspace_root(&engine, &id)?;
    workspace_git::read_diff(std::path::Path::new(&root), &relative).await
}

fn message(role: &str, agent: &str, content: String, status: &str) -> Message {
    Message {
        id: Uuid::new_v4().to_string(),
        usage: None,
        role: role.into(),
        agent: agent.into(),
        content,
        status: status.into(),
        created_at: storage::now(),
        error: None,
        activity: vec![],
        activity_details: vec![],
        attachment_ids: vec![],
        delivery_id: None,
        remote_thread_id: None,
        source_workspace: None,
        remote_turn_id: None,
        desktop_delivery_marker: None,
        decision: None,
        decision_audience: None,
        resolves_decision: None,
    }
}
fn publish_session(app: &AppHandle, session: &Session) {
    let _ = app.emit("session-updated", session);
}

#[tauri::command]
async fn search_discussions(engine: AppState<'_>, query: String) -> Result<Vec<String>, String> {
    let query = discussion_folders::search_query(&query)?;
    if query.is_empty() {
        return Ok(Vec::new());
    }
    let engine = engine.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        if let Ok(rows)=engine.store.search_rows(&query){return Ok(rows.into_iter().map(|row|row.id).collect());}
        Ok(engine
            .store
            .list_sessions()?
            .into_iter()
            .filter(|session| discussion_folders::matches_session(session, &query))
            .map(|session| session.id)
            .collect())
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn export_discussion_markdown(
    window: tauri::WebviewWindow,
    engine: AppState<'_>,
    id: String,
    path: PathBuf,
) -> Result<(), String> {
    if window.label() != "main"
        || !path.is_absolute()
        || !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
    {
        return Err("Choose an absolute .md output path in the main window.".into());
    }
    let engine = engine.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        use std::io::Write;
        let session = engine.store.get_session(&id)?;
        let parent = path.parent().ok_or("Missing Markdown output directory.")?;
        let mut file =
            tempfile::NamedTempFile::new_in(parent).map_err(|error| error.to_string())?;
        let write = (|| -> std::io::Result<()> {
            writeln!(file, "# {}", session.title.replace(['\r', '\n'], " "))?;
            if let Some(brief) = session
                .shared_brief
                .filter(|brief| !brief.trim().is_empty())
            {
                writeln!(file, "\n## Shared brief\n\n{brief}")?;
            }
            for message in session.messages {
                if message.content.trim().is_empty() {
                    continue;
                }
                let actor = match (message.role.as_str(), message.agent.as_str()) {
                    ("user", "codex") => "You → Codex",
                    ("user", "claude") => "You → Claude",
                    ("user", _) => "You",
                    ("assistant", "codex") => "Codex",
                    ("assistant", "claude") => "Claude",
                    ("command", _) => "Command output",
                    _ => "Note",
                };
                writeln!(file, "\n## {actor}\n\n{}", message.content)?;
            }
            file.as_file().sync_all()
        })();
        write.map_err(|error| error.to_string())?;
        file.persist(path)
            .map(|_| ())
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
fn send_message(
    app: AppHandle,
    engine: AppState<'_>,
    id: String,
    agent: String,
    text: String,
    attachment_ids: Option<Vec<String>>,
    delivery: Option<collaboration::Delivery>,
) -> Result<Session, String> {
    let (delivery, text, typed) =
        key_phrases::apply(&engine.data_root, &agent, delivery.unwrap_or_default(), &text);
    let mut entry =
        queue::Entry::new(agent, text, attachment_ids.unwrap_or_default(), delivery)?;
    entry.typed = typed;
    queue_runtime::enqueue(&app, engine.inner(), &id, entry)
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
enum SubmitIntent {
    Automatic,
    Queue,
    Update,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
enum SubmitOutcome {
    Queued { session: Box<Session> },
    Updated { agent: String },
}

fn permits_live_update(
    agent: &str,
    text: &str,
    attachments: &[String],
    delivery: &collaboration::Delivery,
) -> bool {
    matches!(agent, "codex" | "claude")
        && text.len() <= 32 * 1024
        && attachments.is_empty()
        && delivery.reply_only()
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LiveTarget {
    id: String,
    agent: String,
    delivery_id: String,
    enabled: bool,
    reason: &'static str,
}

/// Keep Alt+Space and right-click window commands with the custom caption.
#[tauri::command]
fn window_menu(window: tauri::WebviewWindow, keyboard: bool) -> Result<(), String> {
    if window.label() != "main" {
        return Err("Main window only.".into());
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::{Foundation::POINT, UI::WindowsAndMessaging::*};
        let hwnd = window.hwnd().map_err(|e| e.to_string())?.0;
        let mut point = POINT { x: 0, y: 0 };
        // HWND is the live main WebView window, and the system owns its menu.
        unsafe {
            let menu = GetSystemMenu(hwnd, 0);
            if menu.is_null() {
                return Ok(());
            }
            if keyboard {
                if let Ok(pos) = window.outer_position() {
                    point.x = pos.x + 12;
                    point.y = pos.y + 42;
                }
            } else if GetCursorPos(&mut point) == 0 {
                return Ok(());
            }
            let command = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_RIGHTBUTTON,
                point.x,
                point.y,
                0,
                hwnd,
                std::ptr::null(),
            );
            if command > 0 {
                PostMessageW(hwnd, WM_SYSCOMMAND, command as usize, 0);
            }
        }
    }
    Ok(())
}

#[tauri::command]
fn live_target(
    engine: AppState<'_>,
    id: String,
    agent: String,
    delivery_id: String,
    bytes: usize,
    attachments: bool,
    verification: bool,
) -> Result<LiveTarget, String> {
    let reason = if attachments {
        "Attachments require a new message."
    } else if verification {
        "Patch verification needs its own turn."
    } else if bytes > 32 * 1024 {
        "Live updates are limited to 32 KiB."
    } else if !steering_sender(&engine, &id, &agent, Some(&delivery_id))?
        .is_some_and(|tx| !tx.is_closed())
    {
        "This turn cannot receive live updates. Send a separate message."
    } else {
        ""
    };
    Ok(LiveTarget {
        id,
        agent,
        delivery_id,
        enabled: reason.is_empty(),
        reason,
    })
}

#[tauri::command]
async fn submit_message(
    app: AppHandle,
    engine: AppState<'_>,
    id: Option<String>,
    agent: String,
    text: String,
    attachment_ids: Vec<String>,
    delivery: collaboration::Delivery,
    intent: SubmitIntent,
    expected_delivery: Option<String>,
) -> Result<SubmitOutcome, String> {
    if matches!(intent, SubmitIntent::Update) && expected_delivery.is_none() {
        return Err("Choose a running task to update.".into());
    }
    let (delivery, routed, typed) = if agent == "both" {
        (delivery, text.trim().to_owned(), None)
    } else if matches!(intent, SubmitIntent::Update) {
        (delivery, text.trim().to_owned(), None)
    } else {
        key_phrases::apply(&engine.data_root, &agent, delivery, &text)
    };
    if delivery.held_for_removed_route() {return Err(collaboration::LEGACY_ROUTE_HELD.into())}
    let text = routed.as_str();
    let mut entry = queue::Entry::new(
        agent.clone(),
        text.to_owned(),
        attachment_ids,
        delivery.clone(),
    )?;
    entry.typed = typed;
    if !matches!(intent, SubmitIntent::Queue) {
        if let Some(id) = id
            .as_deref()
            .filter(|_| permits_live_update(&agent, text, &entry.attachment_ids, &delivery))
        {
            if let Some(sender) =
                steering_sender(&engine, id, &agent, expected_delivery.as_deref())?
            {
                let name = if agent == "claude" { "Claude" } else { "Codex" };
                // Once attempted, an update is never resent through the queue.
                deliver_steering(sender, name, text).await?;
                let _ = engine.store.update_session(id, |session| {
                    if let Some(draft) = session.draft.as_mut() {
                        if draft.recipient == agent && draft.attachment_ids.is_empty() {
                            draft.consume(&entry);
                        }
                    }
                    Ok(())
                });
                return Ok(SubmitOutcome::Updated { agent });
            }
        }
        if matches!(intent, SubmitIntent::Update) {
            return Err("The selected turn cannot accept this live update. Queue the message to send it separately.".into());
        }
    }

    account_runtime::check_targets(engine.inner(),id.as_deref(),&entry.touches.iter().map(String::as_str).collect::<Vec<_>>(),false).await?;
    let id = match id {
        Some(id) => id,
        None => folder_runtime::create_session(&engine, choose_title("New session")?, None)?.id,
    };
    let session = queue_runtime::enqueue(&app, engine.inner(), &id, entry)?;
    Ok(SubmitOutcome::Queued {
        session: Box::new(session),
    })
}

#[cfg(test)]
mod composer_tests {
    use super::*;

    #[test]
    fn dragged_fractional_panel_widths_are_saved_as_whole_pixels() {
        let settings: Settings = serde_json::from_value(serde_json::json!({
            "sessionsWidth": 262.199951171875,
            "filesWidth": 300
        }))
        .unwrap();
        assert_eq!(settings.sessions_width, Some(262));
        assert_eq!(settings.files_width, Some(300));
        let tall: Settings =
            serde_json::from_value(serde_json::json!({"composerHeight": 240.6})).unwrap();
        assert_eq!(tall.composer_height, Some(241));
        let missing: Settings = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(missing.sessions_width, None);
        let negative = serde_json::from_value::<Settings>(serde_json::json!({"filesWidth": -5}));
        assert!(negative.is_err());
    }

    #[test]
    fn only_short_single_recipient_replies_can_update_an_active_turn() {
        let normal = collaboration::Delivery::default();
        let handoff = normal
            .clone()
            .with_phrase(|| Some(collaboration::Next::Relay));
        assert!(permits_live_update("codex", "correction", &[], &normal));
        assert!(permits_live_update("claude", "correction", &[], &normal));
        assert!(!permits_live_update("codex", "correction", &[], &handoff));
        assert!(!permits_live_update("both", "correction", &[], &normal));
        assert!(!permits_live_update(
            "codex",
            "correction",
            &["attachment".into()],
            &normal
        ));
        assert!(!permits_live_update(
            "claude",
            &"я".repeat(17_000),
            &[],
            &normal
        ));
    }
}

pub(crate) fn require_empty_queue(session: &Session) -> Result<(), String> {
    if session.queue.iter().any(|entry| {
        matches!(
            entry.status,
            queue::Status::Queued | queue::Status::Running | queue::Status::Unconfirmed
        )
    }) {
        return Err(
            "Resolve the waiting deliveries before changing the workspace or linked chat.".into(),
        );
    }
    Ok(())
}

#[tauri::command]
fn resolve_decision(
    app: AppHandle,
    engine: AppState<'_>,
    id: String,
    message_id: String,
    option_index: usize,
) -> Result<Session, String> {
    decision_runtime::resolve(&app, engine.inner(), &id, &message_id, option_index)
}

#[tauri::command]
fn set_queue_paused(
    app: AppHandle,
    engine: AppState<'_>,
    id: String,
    paused: bool,
) -> Result<Session, String> {
    queue_runtime::pause(&app, engine.inner(), &id, paused)
}

#[tauri::command]
fn edit_queued(
    app: AppHandle,
    engine: AppState<'_>,
    id: String,
    entry_id: String,
    text: String,
) -> Result<Session, String> {
    queue_runtime::edit_queued(&app, &engine, &id, &entry_id, &text)
}

#[tauri::command]
fn remove_queued(
    app: AppHandle,
    engine: AppState<'_>,
    id: String,
    entry_id: String,
) -> Result<Session, String> {
    queue_runtime::remove_queued(&app, engine.inner(), &id, &entry_id)
}

#[tauri::command]
fn retry_unsent(
    app: AppHandle,
    engine: AppState<'_>,
    id: String,
    entry_id: String,
) -> Result<Session, String> {
    queue_runtime::retry_unsent(&app, engine.inner(), &id, &entry_id)
}

#[tauri::command]
fn resolve_unconfirmed(
    app: AppHandle,
    engine: AppState<'_>,
    id: String,
    entry_id: String,
) -> Result<Session, String> {
    queue_runtime::resolve_unconfirmed(&app, engine.inner(), &id, &entry_id)
}

#[tauri::command]
async fn check_reply(
    app: AppHandle,
    engine: AppState<'_>,
    id: String,
    message_id: String,
) -> Result<Session, String> {
    reconciliation::check(&app, engine.inner(), &id, &message_id).await
}

#[tauri::command]
fn set_recovery_session(
    app: AppHandle,
    engine: AppState<'_>,
    id: Option<String>,
) -> Result<(), String> {
    if let Some(id) = &id {
        Uuid::parse_str(id).map_err(|_| "Invalid discussion ID.")?;
    }
    engine.recovery.activate(app, engine.inner().clone(), id)
}

#[tauri::command]
fn set_draft(
    engine: AppState<'_>,
    id: String,
    draft: Option<queue::Draft>,
) -> Result<Session, String> {
    if let Some(value) = &draft {
        if !queue::within_typed_limit(&value.text) || value.attachment_ids.len() > 20 {
            return Err("Keep drafts within 2,000,000 characters and 20 attachments.".into());
        }
        collaboration::plan(&value.recipient, Some(value.delivery.clone()))?;
    }
    engine
        .store
        .update_session(&id, |session| {
            session.draft = draft;
            Ok(())
        })
        .map(|(session, ())| session)
}

#[tauri::command]
fn stop_agent(
    app: AppHandle,
    engine: AppState<'_>,
    id: String,
    agent: String,
) -> Result<(), String> {
    if !matches!(agent.as_str(), "codex" | "claude") {
        return Err("Choose Codex or Claude.".into());
    }
    let stop = lock(&engine.jobs)?
        .get(&id)
        .and_then(|group| {
            group
                .values()
                .find_map(|job| job.stops.get(&agent).cloned())
        })
        .ok_or("This agent has no active response.")?;
    stop.send_replace(true);
    delivery_runtime::cancel_approvals(&app, &engine, &id, Some(&agent));
    Ok(())
}

#[tauri::command]
fn answer_approval(
    app: AppHandle,
    engine: AppState<'_>,
    id: String,
    approved: bool,
) -> Result<(), String> {
    delivery_runtime::answer(&app, &engine, &id, approved)
}

#[tauri::command]
fn stop_message(app: AppHandle, engine: AppState<'_>, id: String) -> Result<(), String> {
    queue_runtime::stop_session(&app, &engine, &id)
}

fn start_audio(engine: &Engine) -> Result<watch::Receiver<bool>, String> {
    let mut state = lock(&engine.audio)?;
    power::require_awake()?;
    if state.stop.is_some() || state.recording.is_some() {
        return Err("An audio operation is already running.".into());
    }
    let (stop, receiver) = watch::channel(false);
    state.stop = Some(stop);
    Ok(receiver)
}

fn voice_capture_preferences(
    engine: &Engine,
    settings: &Settings,
) -> Result<voice_preferences::Preferences, String> {
    let value = engine.store.load_settings()?;
    let mut preferences = match value.get("voiceCapture") {
        Some(value) => serde_json::from_value(value.clone()).map_err(|error| error.to_string())?,
        None => voice_preferences::Preferences::default(),
    };
    preferences.backend = match settings.transcription_backend {
        TranscriptionBackend::Whisper => voice_preferences::Backend::Whisper,
        TranscriptionBackend::OpenAi => voice_preferences::Backend::OpenAi,
    };
    preferences.openai_model = settings.openai_transcription_model.clone();
    preferences.validate()
}

#[tauri::command]
fn get_voice_capture_settings(
    engine: AppState<'_>,
) -> Result<voice_preferences::Preferences, String> {
    voice_capture_preferences(&engine, &current_settings(&engine)?)
}

#[tauri::command]
fn save_voice_capture_settings(
    engine: AppState<'_>,
    settings: voice_preferences::Preferences,
) -> Result<voice_preferences::Preferences, String> {
    let mut settings = settings;
    let main = current_settings(&engine)?;
    settings.backend = match main.transcription_backend {
        TranscriptionBackend::Whisper => voice_preferences::Backend::Whisper,
        TranscriptionBackend::OpenAi => voice_preferences::Backend::OpenAi,
    };
    settings.openai_model = main.openai_transcription_model;
    let settings = settings.validate()?;
    mcp::update_settings(&engine.data_root, |mut all| {
        all["voiceCapture"] = serde_json::to_value(&settings).map_err(|error| error.to_string())?;
        Ok(all)
    })?;
    Ok(settings)
}

#[tauri::command]
async fn list_microphones() -> Result<Vec<microphone::MicrophoneDevice>, String> {
    tauri::async_runtime::spawn_blocking(microphone::devices)
        .await
        .map_err(|error| error.to_string())?
}
fn whisper_paths(
    settings: &Settings,
    preferences: &voice_preferences::Preferences,
) -> Result<(PathBuf, PathBuf), String> {
    let executable_dir = std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(PathBuf::from));
    let executable = settings
        .whisper_path
        .clone()
        .or_else(|| {
            executable_dir.as_ref().map(|path| {
                let bundled = path.join("whisper").join("whisper-cli.exe");
                if bundled.is_file() {
                    bundled
                } else {
                    path.join("whisper-cli.exe")
                }
            })
        })
        .filter(|path| path.is_absolute() && path.is_file())
        .ok_or("Set a valid Whisper CLI path in Settings.")?;
    let file = preferences.model_filename()?;
    let model = settings.whisper_model_path.clone().or_else(|| executable_dir.as_ref().map(|path| path.join("models").join(file)))
        .filter(|path| path.is_absolute() && path.is_file())
        .ok_or("Set a valid Whisper model path in Settings or place it in the models folder next to Trayvora.")?;
    Ok((executable, model))
}

enum Transcriber {
    Whisper {
        executable: PathBuf,
        model: PathBuf,
        hints: String,
    },
    OpenAi {
        key: zeroize::Zeroizing<String>,
        model: String,
    },
}
impl Transcriber {
    fn from_settings(engine: &Engine) -> Result<Self, String> {
        let settings = current_settings(engine)?;
        let preferences = voice_capture_preferences(engine, &settings)?;
        Self::for_place(
            engine,
            &settings,
            &preferences,
            voice_preferences::Place::Main,
        )
    }
    fn for_place(
        engine: &Engine,
        settings: &Settings,
        preferences: &voice_preferences::Preferences,
        place: voice_preferences::Place,
    ) -> Result<Self, String> {
        match preferences.backend_with_key(place, secret::configured(&engine.data_root)) {
            voice_preferences::Backend::Whisper => {
                let (executable, model) = whisper_paths(settings, preferences)?;
                Ok(Self::Whisper {
                    executable,
                    model,
                    hints: preferences.hints.clone(),
                })
            }
            voice_preferences::Backend::OpenAi => Ok(Self::OpenAi {
                key: secret::get(&engine.data_root)?,
                model: preferences.openai_model.clone(),
            }),
        }
    }
    async fn transcribe(
        &self,
        path: &std::path::Path,
        language: Option<&str>,
        cancel: &mut watch::Receiver<bool>,
    ) -> Result<String, String> {
        match self {
            Self::Whisper {
                executable,
                model,
                hints,
            } => {
                voice::transcribe_with_hints(
                    executable,
                    model,
                    path,
                    language.unwrap_or("auto"),
                    hints,
                    cancel,
                )
                .await
            }
            Self::OpenAi { key, model } => {
                openai_audio::transcribe(
                    key,
                    path,
                    model,
                    language.filter(|language| *language != "auto"),
                    None,
                    cancel,
                )
                .await
            }
        }
    }
}

#[tauri::command]
fn openai_key_configured(engine: AppState<'_>) -> bool {
    secret::configured(&engine.data_root)
}
#[tauri::command]
fn save_openai_key(engine: AppState<'_>, key: Option<String>) -> Result<bool, String> {
    secret::put(&engine.data_root, key)?;
    Ok(secret::configured(&engine.data_root))
}

#[tauri::command]
async fn start_recording(
    engine: AppState<'_>,
    source: Option<CaptureSource>,
) -> Result<(), String> {
    let engine = engine.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        begin_recording_for(&engine, source.unwrap_or(CaptureSource::Microphone), None)
    })
    .await
    .map_err(|error| error.to_string())?
}

fn begin_recording_for(
    engine: &Engine,
    source: CaptureSource,
    owner: Option<(&str, voice_routes::Mode)>,
) -> Result<(), String> {
    let settings = current_settings(engine)?;
    let preferences = voice_capture_preferences(engine, &settings)?;
    let place = match (source, owner.map(|(_, mode)| mode)) {
        (CaptureSource::System, _) => voice_preferences::Place::ComputerSound,
        (_, Some(voice_routes::Mode::Quick | voice_routes::Mode::Deep)) => {
            voice_preferences::Place::Questions
        }
        (_, _) => voice_preferences::Place::Sessions,
    };
    let transcriber = Transcriber::for_place(engine, &settings, &preferences, place)?;
    let mut state = lock(&engine.audio)?;
    power::require_awake()?;
    if state.stop.is_some() || state.recording.is_some() {
        return Err("An audio operation is already running.".into());
    }
    if owner.is_some_and(|(id, _)| !voice_runtime::is_active(engine, id)) {
        return Err("The recording was cancelled before startup.".into());
    }
    let output = engine
        .recording_directory
        .join(format!("{}.wav", Uuid::new_v4()));
    state.recording = Some(ActiveRecording {
        owner: owner.map(|(id, _)| id.to_owned()),
        language: preferences.language,
        recording: Recording::start(source, output, preferences.microphone.as_deref())?,
        transcriber,
    });
    Ok(())
}

#[tauri::command]
async fn stop_recording(engine: AppState<'_>) -> Result<String, String> {
    finish_recording_for(&engine, None).await
}

async fn finish_recording_for(engine: &Engine, owner: Option<&str>) -> Result<String, String> {
    let (recorder, mut stop) = {
        let mut state = lock(&engine.audio)?;
        if state
            .recording
            .as_ref()
            .ok_or("Audio is not recording.")?
            .owner
            .as_deref()
            != owner
        {
            return Err("Stop this recording using the action that started it.".into());
        }
        let recorder = state.recording.take().ok_or("Audio is not recording.")?;
        let (stop, receiver) = watch::channel(false);
        state.stop = Some(stop);
        (recorder, receiver)
    };
    let result = async {
        let ActiveRecording {
            recording,
            transcriber,
            language,
            ..
        } = recorder;
        let level = recording.level();
        let path = tauri::async_runtime::spawn_blocking(move || recording.stop())
            .await
            .map_err(|error| error.to_string())??;
        let checked = path.clone();
        let peak = tauri::async_runtime::spawn_blocking(move || capture::wav_peak(&checked))
            .await
            .map_err(|error| error.to_string())
            .and_then(|peak| peak);
        let silent = peak.as_ref().is_ok_and(|peak| capture::is_silent(*peak));
        if let Ok(mut state) = lock(&engine.audio) {
            state.last_recording = Some(RecordingSummary {
                recording: false,
                level: 0.0,
                loudest: level.loudest(),
                seconds: level.seconds(),
                silent,
            });
        }
        // Silence never reaches Whisper or OpenAI; an empty transcript means "No speech detected".
        // Long recordings are split near two-minute marks so no upload exceeds the OpenAI limit.
        let result = match peak {
            Ok(_) if silent => Ok(String::new()),
            Ok(_) => transcribe_selected_file(
                &transcriber,
                &path,
                &engine.recording_directory,
                &language,
                false,
                &mut stop,
            )
            .await
            .map(|(text, _)| text),
            Err(error) => Err(error),
        };
        let _ = std::fs::remove_file(path);
        result
    }
    .await;
    lock(&engine.audio)?.stop = None;
    result
}

#[tauri::command]
async fn transcribe_audio(
    engine: AppState<'_>,
    audio: PathBuf,
    language: Option<String>,
) -> Result<String, String> {
    let transcriber = Transcriber::from_settings(&engine)?;
    let mut stop = start_audio(&engine)?;
    let result = transcribe_selected_file(
        &transcriber,
        &audio,
        &engine.recording_directory,
        language.as_deref().unwrap_or("auto"),
        false,
        &mut stop,
    )
    .await
    .and_then(|(text, _)| require_transcript(text));
    lock(&engine.audio)?.stop = None;
    result
}

fn require_transcript(text: String) -> Result<String, String> {
    if text.trim().is_empty() {
        Err("No speech detected.".into())
    } else {
        Ok(text)
    }
}

async fn transcribe_selected_file(
    transcriber: &Transcriber,
    path: &std::path::Path,
    scratch: &std::path::Path,
    language: &str,
    subtitles: bool,
    stop: &mut watch::Receiver<bool>,
) -> Result<(String, Option<String>), String> {
    let data_directory = scratch.to_owned();
    let input_path = path.to_owned();
    let mut audio = tokio::task::spawn_blocking({
        let stop = stop.clone();
        move || audio_files::PreparedAudio::open(&input_path, &data_directory, &stop)
    })
    .await
    .map_err(|_| "Audio preparation stopped.")??;
    let subtitle_files = if subtitles && matches!(transcriber, Transcriber::Whisper { .. }) {
        Some(tempfile::tempdir_in(scratch).map_err(|_| "Could not create a subtitle workspace.")?)
    } else {
        None
    };
    let mut output = String::new();
    let mut captions = audio_files::Captions::default();
    loop {
        let (rest, clip) = tokio::task::spawn_blocking({
            let stop = stop.clone();
            move || {
                let clip = audio.next(&stop)?;
                Ok::<_, String>((audio, clip))
            }
        })
        .await
        .map_err(|_| "Audio segmentation stopped.")??;
        audio = rest;
        let Some(clip) = clip else { break };
        let checked = clip.audio.clone();
        let peak = tokio::task::spawn_blocking(move || capture::wav_peak(&checked))
            .await
            .map_err(|_| "Audio level check stopped.")?;
        if peak.is_ok_and(capture::is_silent) {
            continue;
        }
        let text = match transcriber {
            Transcriber::Whisper {
                executable,
                model,
                hints,
            } if subtitle_files.is_some() => {
                let files = subtitle_files
                    .as_ref()
                    .ok_or("Subtitle workspace unavailable.")?;
                let stem = files.path().join(format!("segment-{}", clip.offset_ms));
                voice::transcribe_file(
                    executable,
                    model,
                    &clip.audio,
                    language,
                    hints,
                    Some(&stem),
                    stop,
                )
                .await?;
                let srt = read_generated_transcript(&stem.with_extension("srt"))?;
                captions.import(&srt, clip.offset_ms)?;
                read_generated_transcript(&stem.with_extension("txt"))?
            }
            _ => {
                let text = transcriber
                    .transcribe(&clip.audio, Some(language), stop)
                    .await?;
                if subtitles {
                    captions.approximate(&text, clip.offset_ms, clip.duration_ms)?;
                }
                text
            }
        };
        let text = text.trim();
        if text.is_empty() {
            continue;
        }
        if output.len() + text.len() + 2 > 1_048_576 {
            return Err("The transcript exceeds 1 MB.".into());
        }
        if !output.is_empty() {
            output.push_str("\n\n");
        }
        output.push_str(text);
    }
    let captions = captions.finish();
    Ok((output, (!captions.is_empty()).then_some(captions)))
}

fn read_generated_transcript(path: &std::path::Path) -> Result<String, String> {
    use std::io::Read;
    let mut text = String::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(1_048_577).read_to_string(&mut text))
        .map_err(|_| "Whisper did not produce a transcript file.")?;
    if text.len() > 1_048_576 {
        return Err("Whisper returned an oversized transcript.".into());
    }
    Ok(text)
}

#[derive(Serialize, Deserialize)]
struct AudioTranscript {
    name: String,
    text: Option<String>,
    subtitles: Option<String>,
    error: Option<String>,
}

#[tauri::command]
async fn transcribe_audio_batch(
    window: tauri::WebviewWindow,
    engine: AppState<'_>,
    paths: Vec<PathBuf>,
    subtitles: bool,
) -> Result<Vec<AudioTranscript>, String> {
    if window.label() != "main"
        || paths.is_empty()
        || paths.len() > 32
        || paths.iter().any(|path| !path.is_absolute())
    {
        return Err("Choose 1 to 32 audio files in the main window.".into());
    }
    let settings = current_settings(&engine)?;
    let preferences = voice_capture_preferences(&engine, &settings)?;
    let transcriber = Transcriber::for_place(
        &engine,
        &settings,
        &preferences,
        voice_preferences::Place::Main,
    )?;
    let mut stop = start_audio(&engine)?;
    let mut rows = Vec::new();
    let total = paths.len();
    for (index, path) in paths.into_iter().enumerate() {
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        if *stop.borrow() {
            rows.push(AudioTranscript {
                name,
                text: None,
                subtitles: None,
                error: Some("Cancelled".into()),
            });
            continue;
        }
        let _ = window.emit(
            "audio-batch-progress",
            serde_json::json!({"index":index + 1,"total":total,"name":name}),
        );
        let result = transcribe_selected_file(
            &transcriber,
            &path,
            &engine.recording_directory,
            &preferences.language,
            subtitles,
            &mut stop,
        )
        .await
        .and_then(|(text, subtitles)| Ok((require_transcript(text)?, subtitles)));
        match result {
            Ok((text, subtitles)) => rows.push(AudioTranscript {
                name,
                text: Some(text),
                subtitles,
                error: None,
            }),
            Err(error) => rows.push(AudioTranscript {
                name,
                text: None,
                subtitles: None,
                error: Some(error),
            }),
        }
    }
    lock(&engine.audio)?.stop = None;
    Ok(rows)
}

#[tauri::command]
async fn export_audio_batch(
    window: tauri::WebviewWindow,
    directory: PathBuf,
    rows: Vec<AudioTranscript>,
) -> Result<usize, String> {
    if window.label() != "main" || !directory.is_absolute() || rows.is_empty() || rows.len() > 32 {
        return Err("Choose a folder and up to 32 completed transcripts.".into());
    }
    tauri::async_runtime::spawn_blocking(move || {
        use std::io::Write;
        let directory = directory
            .canonicalize()
            .map_err(|error| error.to_string())?;
        if !directory.is_dir() {
            return Err("Choose an existing destination folder.".into());
        }
        let mut exported = 0;
        for row in rows {
            let stem = std::path::Path::new(&row.name)
                .file_stem()
                .and_then(std::ffi::OsStr::to_str)
                .unwrap_or("audio");
            let stem = stem
                .chars()
                .take(70)
                .map(|ch| {
                    if ch.is_alphanumeric() || ch == '-' || ch == '_' {
                        ch
                    } else {
                        '-'
                    }
                })
                .collect::<String>();
            for (extension, value) in [("txt", row.text), ("srt", row.subtitles)] {
                let Some(value) =
                    value.filter(|value| !value.trim().is_empty() && value.len() <= 1_048_576)
                else {
                    continue;
                };
                let mut temp = tempfile::NamedTempFile::new_in(&directory)
                    .map_err(|error| error.to_string())?;
                temp.write_all(value.as_bytes())
                    .map_err(|error| error.to_string())?;
                for copy in 1..=1000 {
                    let suffix = if copy == 1 {
                        String::new()
                    } else {
                        format!("-{copy}")
                    };
                    let path = directory.join(format!("transcript-{stem}{suffix}.{extension}"));
                    match temp.persist_noclobber(path) {
                        Ok(_) => {
                            exported += 1;
                            break;
                        }
                        Err(error)
                            if error.error.kind() == std::io::ErrorKind::AlreadyExists
                                && copy < 1000 =>
                        {
                            temp = error.file
                        }
                        Err(error) => {
                            return Err(format!(
                                "Saved {exported} file(s). Could not save the next one: {}",
                                error.error
                            ))
                        }
                    }
                }
            }
        }
        Ok(exported)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn export_transcript(
    window: tauri::WebviewWindow,
    path: PathBuf,
    text: String,
) -> Result<(), String> {
    if window.label() != "main"
        || !path.is_absolute()
        || text.is_empty()
        || text.len() > 1_048_576
        || !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("txt") || ext.eq_ignore_ascii_case("srt"))
    {
        return Err("Choose a TXT or SRT path and a transcript up to 1 MB.".into());
    }
    tauri::async_runtime::spawn_blocking(move || {
        use std::io::Write;
        let parent = path
            .parent()
            .ok_or("Missing transcript output directory.")?;
        let mut file =
            tempfile::NamedTempFile::new_in(parent).map_err(|error| error.to_string())?;
        file.write_all(text.as_bytes())
            .map_err(|error| error.to_string())?;
        file.persist(path)
            .map(|_| ())
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
fn get_playback_settings(engine: AppState<'_>) -> Result<audio_playback::PlaybackSettings, String> {
    audio_playback::load_settings(&engine.data_root)
}

#[tauri::command]
fn save_playback_settings(
    engine: AppState<'_>,
    settings: audio_playback::PlaybackSettings,
) -> Result<audio_playback::PlaybackSettings, String> {
    audio_playback::save_settings(&engine.data_root, &settings)
}

#[tauri::command]
async fn list_windows_speech_voices() -> Result<Vec<windows_speech::Voice>, String> {
    windows_speech::list().await
}

#[tauri::command]
async fn list_playback_outputs() -> Result<Vec<audio_playback::OutputDevice>, String> {
    tauri::async_runtime::spawn_blocking(audio_playback::list_outputs)
        .await
        .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn speak_text(engine: AppState<'_>, text: String, rate: Option<i32>) -> Result<(), String> {
    play_speech(&engine, &text, rate).await
}

async fn synthesize_speech(
    engine: &Engine,
    settings: &Settings,
    text: &str,
    rate: i32,
    stop: &mut watch::Receiver<bool>,
) -> Result<Vec<u8>, String> {
    match settings.speech_backend {
        SpeechBackend::Windows => {
            let playback = audio_playback::load_settings(&engine.data_root)?;
            windows_speech::synthesize(text, rate, &playback, stop).await
        }
        SpeechBackend::OpenAi => {
            let key = secret::get(&engine.data_root)?;
            openai_audio::synthesize(
                &key,
                text,
                openai_audio::SPEECH_MODEL,
                &settings.openai_voice,
                settings.openai_speed,
                stop,
            )
            .await
        }
    }
}

#[tauri::command]
async fn export_speech_file(
    window: tauri::WebviewWindow,
    engine: AppState<'_>,
    text: String,
    path: PathBuf,
) -> Result<(), String> {
    use openai_audio::SpeechFormat;
    if window.label() != "main" || !path.is_absolute() {
        return Err("Choose an absolute .wav or .mp3 output path in the main window.".into());
    }
    let format = SpeechFormat::parse(
        path.extension()
            .and_then(|v| v.to_str())
            .unwrap_or_default(),
    )?;
    let settings = current_settings(&engine)?;
    let rate = settings.speech_rate;
    let mut stop = start_audio(&engine)?;
    let result = async {
        // OpenAI reads at most 4096 characters per request: longer text is generated in pieces
        // split at sentence ends and joined into one file (C# TextToAudioView).
        let pieces = audio_files::split_speech(&text, OPENAI_SPEECH_PIECE);
        let bytes = match (settings.speech_backend, format) {
            (SpeechBackend::OpenAi, SpeechFormat::Mp3) if pieces.len() <= 1 => {
                let key = secret::get(&engine.data_root)?;
                openai_audio::synthesize_formatted(
                    &key,
                    &text,
                    openai_audio::SPEECH_MODEL,
                    &settings.openai_voice,
                    settings.openai_speed,
                    format,
                    &mut stop,
                )
                .await?
            }
            (SpeechBackend::OpenAi, format) => {
                let mut clips = Vec::with_capacity(pieces.len());
                for piece in &pieces {
                    if *stop.borrow() {
                        return Err("Speech cancelled.".into());
                    }
                    clips.push(synthesize_speech(&engine, &settings, piece, rate, &mut stop).await?);
                }
                let wav = tauri::async_runtime::spawn_blocking(move || audio_files::join_wav(&clips))
                    .await
                    .map_err(|error| error.to_string())??;
                match format {
                    SpeechFormat::Wav => wav,
                    SpeechFormat::Mp3 => {
                        windows_speech::encode_mp3(&engine.data_root, wav, stop.clone()).await?
                    }
                }
            }
            (_, format) => {
                let wav = synthesize_speech(&engine, &settings, &text, rate, &mut stop).await?;
                match format {
                    SpeechFormat::Wav => wav,
                    SpeechFormat::Mp3 => {
                        windows_speech::encode_mp3(&engine.data_root, wav, stop.clone()).await?
                    }
                }
            }
        };
        if *stop.borrow() {
            return Err("Speech cancelled.".into());
        }
        tauri::async_runtime::spawn_blocking(move || {
            let parent = path.parent().ok_or("Missing audio output directory.")?;
            let mut file = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
            std::io::Write::write_all(&mut file, &bytes).map_err(|e| e.to_string())?;
            file.persist(path)
                .map(|_| ())
                .map_err(|error| error.to_string())
        })
        .await
        .map_err(|error| error.to_string())?
    }
    .await;
    let cancelled = *stop.borrow();
    lock(&engine.audio)?.stop = None;
    if !cancelled {
        let event = if result.is_ok() {
            diagnostics::Event::AudioExported
        } else {
            diagnostics::Event::AudioExportFailed
        };
        if let Err(error) = &result {
            error_log::write(&engine.data_root, "Audio export", None, error);
        }
        diagnostics::record(&engine.data_root, event);
    }
    result
}

const OPENAI_SPEECH_PIECE: usize = 4000;

async fn play_speech(engine: &Engine, text: &str, rate: Option<i32>) -> Result<(), String> {
    speech_with_scope(engine, text, rate, None).await
}

async fn speech_with_scope(
    engine: &Engine,
    text: &str,
    rate: Option<i32>,
    room: Option<&str>,
) -> Result<(), String> {
    let settings = current_settings(engine)?;
    let rate = rate.unwrap_or(settings.speech_rate);
    if !(-10..=10).contains(&rate) {
        return Err("Set a playback rate between -10 and 10.".into());
    }
    let mut stop = match room {
        Some(room) => match voice_runtime::start_reply_audio(engine, room)? {
            Some(stop) => stop,
            None => return Ok(()),
        },
        None => start_audio(engine)?,
    };
    let result = async {
        let playback = audio_playback::load_settings(&engine.data_root)?;
        let limit = if matches!(settings.speech_backend, SpeechBackend::OpenAi) {
            OPENAI_SPEECH_PIECE
        } else {
            30_000
        };
        for part in audio_files::split_speech(text, limit) {
            if *stop.borrow() {
                break;
            }
            let wav = synthesize_speech(engine, &settings, &part, rate, &mut stop).await?;
            audio_playback::play_wav_with_settings(wav, &stop, &playback).await?;
        }
        Ok(())
    }
    .await;
    let result = if room.is_some() && *stop.borrow() {
        Ok(())
    } else {
        result
    };
    let mut audio = lock(&engine.audio)?;
    audio.stop = None;
    audio.reply_room = None;
    result
}

#[tauri::command]
fn stop_audio(engine: AppState<'_>) -> Result<(), String> {
    if let Some(sender) = lock(&engine.audio)?.stop.as_ref() {
        sender.send_replace(true);
    }
    Ok(())
}

#[tauri::command]
fn question_history(
    engine: AppState<'_>,
    mode: openai_questions::Mode,
) -> Result<openai_questions::History, String> {
    openai_questions::load(&engine.data_root, mode)
}

#[tauri::command]
fn reset_question_history(
    engine: AppState<'_>,
    mode: openai_questions::Mode,
) -> Result<openai_questions::History, String> {
    let active = lock(&engine.question_stop)?;
    if active.is_some() {
        return Err("Stop the current question before starting a new conversation.".into());
    }
    let history = openai_questions::History::default();
    openai_questions::save(&engine.data_root, mode, &history)?;
    Ok(history)
}

#[tauri::command]
async fn ask_openai(
    app: AppHandle,
    engine: AppState<'_>,
    mode: openai_questions::Mode,
    question: String,
) -> Result<openai_questions::History, String> {
    ask_question(&app, &engine, mode, &question).await
}

async fn ask_question(
    app: &AppHandle,
    engine: &Engine,
    mode: openai_questions::Mode,
    question: &str,
) -> Result<openai_questions::History, String> {
    power::require_awake()?;
    let question = question.trim();
    if question.is_empty() || question.chars().count() > 16_000 {
        return Err("Enter a question of up to 16,000 characters.".into());
    }
    let key = secret::get(&engine.data_root)?;
    let model = current_settings(&engine)?.openai_question_model;
    let (mut history, mut cancellation) = {
        let mut active = lock(&engine.question_stop)?;
        if active.is_some() {
            return Err("A question is already running.".into());
        }
        let history = openai_questions::load(&engine.data_root, mode)?;
        let (sender, receiver) = watch::channel(false);
        *active = Some(sender);
        (history, receiver)
    };
    let result = async {
        const LONG_HISTORY_PAIRS: usize = 12;
        if matches!(mode, openai_questions::Mode::Long)
            && history.exchanges.len() > LONG_HISTORY_PAIRS
        {
            let older_count = history.exchanges.len() - openai_questions::SHORT_HISTORY_PAIRS;
            let mut bytes = 0;
            let end = history
                .exchanges
                .iter()
                .take(older_count)
                .take_while(|turn| {
                    bytes += turn.question.len() + turn.answer.len();
                    bytes < 100 * 1024
                })
                .count()
                .max(1);
            let summary = openai_questions::summarize(
                &key,
                &model,
                history.summary.as_deref(),
                &history.exchanges[..end],
                &mut cancellation,
            )
            .await?;
            let summary: String = summary.chars().take(10_000).collect();
            history.summary = Some(summary);
            history.exchanges.drain(..end);
            openai_questions::save(&engine.data_root, mode, &history)?;
        }
        let mut bytes = 0;
        let recent_limit = match mode {
            openai_questions::Mode::Long => LONG_HISTORY_PAIRS,
            openai_questions::Mode::Short => openai_questions::SHORT_HISTORY_PAIRS,
        };
        let recent_count = history
            .exchanges
            .iter()
            .rev()
            .take(recent_limit)
            .take_while(|turn| {
                bytes += turn.question.len() + turn.answer.len();
                bytes < 100 * 1024
            })
            .count();
        let answer = openai_questions::ask(
            &key,
            &model,
            question,
            &history.exchanges[history.exchanges.len() - recent_count..],
            history.summary.as_deref(),
            &mut cancellation,
            |text| {
                let _ = app.emit(
                    "question-delta",
                    serde_json::json!({"mode": mode, "text": text}),
                );
            },
        )
        .await?;
        history.exchanges.push(openai_questions::Exchange {
            question: question.into(),
            answer,
        });
        if matches!(mode, openai_questions::Mode::Short)
            && history.exchanges.len() > openai_questions::SHORT_HISTORY_PAIRS
        {
            history
                .exchanges
                .drain(..history.exchanges.len() - openai_questions::SHORT_HISTORY_PAIRS);
        }
        openai_questions::save(&engine.data_root, mode, &history)?;
        Ok(history)
    }
    .await;
    *lock(&engine.question_stop)? = None;
    result
}

#[tauri::command]
fn stop_question(engine: AppState<'_>) -> Result<(), String> {
    if let Some(sender) = lock(&engine.question_stop)?.as_ref() {
        sender.send_replace(true);
    }
    Ok(())
}

fn configured_shortcuts(engine: &Engine) -> Result<hotkeys::Preferences, String> {
    let value = engine.store.load_settings()?;
    match value.get("shortcuts") {
        Some(shortcuts) => {
            serde_json::from_value(shortcuts.clone()).map_err(|error| error.to_string())
        }
        // Distinct defaults apply only while the user has not saved shortcuts.
        None => Ok(hotkeys::Preferences::defaults()),
    }
}

#[tauri::command]
async fn export_ide_extension(window: tauri::WebviewWindow, path: PathBuf) -> Result<(), String> {
    if window.label() != "main" {
        return Err("Export the extension from the main window.".into());
    }
    tauri::async_runtime::spawn_blocking(move || ide_bridge::export(&path))
        .await
        .map_err(|error| error.to_string())?
}

#[tauri::command]
fn get_shortcuts(engine: AppState<'_>) -> Result<hotkeys::Preferences, String> {
    configured_shortcuts(&engine)
}

#[tauri::command]
async fn save_shortcuts(
    app: AppHandle,
    engine: AppState<'_>,
    shortcuts: hotkeys::Preferences,
) -> Result<hotkeys::Preferences, String> {
    let engine = engine.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let next = hotkeys::Shortcuts::parse(&shortcuts)?;
        let mut active = lock(&engine.shortcuts)?;
        let previous = *active;
        // A shortcut Windows refuses keeps every previous binding and is not saved.
        active.apply(&mut hotkeys::AppRegistrar(&app), next, true)?;
        if let Err(error) = mcp::update_settings(&engine.data_root, |mut settings| {
            settings["shortcuts"] =
                serde_json::to_value(&shortcuts).map_err(|error| error.to_string())?;
            Ok(settings)
        }) {
            let _ = active.apply(&mut hotkeys::AppRegistrar(&app), previous, true);
            return Err(error);
        }
        Ok(shortcuts)
    })
    .await
    .map_err(|error| error.to_string())?
}

fn shortcut_event(app: &AppHandle, phase: &str, text: Option<String>) {
    let _ = app.emit(
        "voice-shortcut",
        serde_json::json!({"phase": phase, "text": text}),
    );
}

fn on_shortcut(app: &AppHandle, key: tauri_plugin_global_shortcut::Shortcut) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let engine = app.state::<Arc<Engine>>().inner().clone();
        let action = lock(&engine.shortcuts)
            .ok()
            .and_then(|active| active.action(&key));
        if let Some(action) = action {
            activity_log::add(
                activity_log::PRESS_KIND,
                format!("{} pressed", activity_log::describe(action)),
            );
        }
        use hotkeys::Action;
        use voice_routes::Mode;
        let mode = match action {
            Some(Action::Dictate) => Mode::Dictate,
            Some(Action::Anywhere) => Mode::Anywhere,
            Some(Action::DesktopDictation) => Mode::DesktopDictation,
            Some(Action::SystemAudio) => Mode::System,
            Some(Action::AutoSend) => Mode::AutoSend,
            Some(Action::Review) => Mode::Review,
            Some(Action::Quick) => Mode::Quick,
            Some(Action::Deep) => Mode::Deep,
            Some(Action::SendReview) => {
                voice_runtime::submit_shortcut(&app);
                return;
            }
            Some(Action::StopAudio) => {
                let _ = stop_question(app.state());
                let worker_app = app.clone();
                let _ = tauri::async_runtime::spawn_blocking(move || {
                    voice_runtime::cancel_audio(&worker_app, &engine)
                })
                .await;
                shortcut_event(&app, "cancelled", None);
                return;
            }
            None => return,
        };
        if let Err(error) = voice_runtime::toggle(&app, &engine, mode).await {
            shortcut_event(&app, "error", Some(error));
        }
    });
}

fn maintain_desktop_settings(app: AppHandle, engine: Arc<Engine>) {
    let initial = engine.store.load_settings().ok();
    let shortcut_app = app.clone();
    let shortcut_engine = engine.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let result = (|| {
            let (desired, mut warnings) =
                hotkeys::Shortcuts::parse_lenient(&configured_shortcuts(&shortcut_engine)?);
            warnings.extend(lock(&shortcut_engine.shortcuts)?.apply(
                &mut hotkeys::AppRegistrar(&shortcut_app),
                desired,
                false,
            )?);
            Ok::<_, String>(warnings)
        })();
        match result {
            Ok(warnings) if warnings.is_empty() => {}
            Ok(warnings) => shortcut_event(&shortcut_app, "error", Some(warnings.join(" "))),
            Err(error) => {
                error_log::write(&shortcut_engine.data_root, "Global shortcuts", None, &error);
                shortcut_event(&shortcut_app, "error", Some(error));
            }
        }
    });
    tauri::async_runtime::spawn(async move {
        let mut previous = initial;
        loop {
            tokio::time::sleep(Duration::from_millis(500)).await;
            if let Ok(settings) = engine.store.load_settings() {
                if previous.as_ref() != Some(&settings) {
                    previous = Some(settings.clone());
                    if let Ok(view) = serde_json::from_value::<Settings>(settings) {
                        sync_window_theme(&app, &view.theme);
                        let _ = app.emit("appearance-settings-changed", view);
                    }
                }
            }
        }
    });
}

fn data_directory() -> Result<PathBuf, String> {
    let executable = std::env::current_exe().map_err(|error| error.to_string())?;
    Ok(std::env::var_os("TRAYVORA_RUST_DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| executable.with_file_name("trayvora-data")))
}

fn setup_engine(root: PathBuf) -> Result<Engine, String> {
    let store = Store::new(root.clone())?;
    let saved_layout = store.initial_layout()?;
    let (session_ids, deletion_ids) = store.folder_session_ids()?;
    let folder_layout = saved_layout.clone().normalize(&session_ids);
    if folder_layout != saved_layout {
        store.install_normalized_layout(&folder_layout)?;
    }
    let attachments = attachments::AttachmentStore::new(root.join("attachments"))?;
    let working_directory = root.join("scratch");
    std::fs::create_dir_all(&working_directory).map_err(|error| error.to_string())?;
    let recording_directory = root.join("recordings");
    std::fs::create_dir_all(&recording_directory).map_err(|error| error.to_string())?;
    for mut session in store.sessions_to_recover()? {
        let mut interrupted = queue::recover_interrupted(&mut session.queue);
        if !session.queue_paused
            && session.queue.iter().any(|entry| {
                matches!(
                    entry.status,
                    queue::Status::Queued | queue::Status::Unconfirmed
                )
            })
        {
            session.queue_paused = true;
            interrupted = true;
        }
        for message in &mut session.messages {
            if message.status == "running" {
                message.status = "unconfirmed".into();
                message.error = Some("Trayvora closed before delivery could be confirmed.".into());
                interrupted = true;
            }
        }
        if interrupted {
            store.save_session(&session)?;
        }
    }
    let engine = Engine {
        store,
        recovery: reconciliation::Recovery::default(),
        route_settings: Mutex::new(()),
        claude_active: Default::default(),
        data_root: root,
        discussion_folders: Mutex::new(folder_layout),
        explorer: explorer_runtime::ExplorerCache::default(),
        previews: preview_runtime::PreviewCache::default(),
        media_slots: tokio::sync::Semaphore::new(2),
        accounts: account_runtime::Accounts::default(),
        terminals: terminal_runtime::TerminalRuntime::default(),
        attachments,
        pending_cleanup: Mutex::new(deletion_ids),
        shortcuts: Mutex::new(hotkeys::Shortcuts::default()),
        working_directory,
        jobs: Mutex::new(HashMap::new()),
        approvals: Mutex::new(HashMap::new()),
        recording_directory,
        audio: Mutex::new(AudioState::default()),
        voice_runtime: voice_runtime::Runtime::default(),
        voice_indicator: Mutex::new(floating_voice::Indicator::default()),
        whisper_downloads: voice_model_runtime::Runtime::default(),
        updates: update_runtime::Runtime::default(),
        power_subscription: Mutex::new(0),
        question_stop: Mutex::new(None),
    };
    folder_runtime::retry_cleanup(&engine)?;
    Ok(engine)
}

fn show_workspace(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

/// Shows a startup failure that happened before the window could open.
fn startup_failed(message: &str) {
    eprintln!("Trayvora: {message}");
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};
        let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<u16>>();
        let text = wide(&format!(
            "Trayvora could not start.\n\n{message}\n\nThe error was saved in the error log."
        ));
        let title = wide("Trayvora");
        unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                text.as_ptr(),
                title.as_ptr(),
                MB_OK | MB_ICONERROR,
            );
        }
    }
}

fn main() {
    if let Ok(data) = data_directory() {
        error_log::install_panic_hook(data);
    }
    if std::env::args_os().any(|arg| arg == package_check::ARGUMENT) {
        std::process::exit(package_check::run());
    }
    let mut args = std::env::args_os().skip(1);
    if args
        .next()
        .is_some_and(|arg| arg == "--apply-portable-update")
    {
        let result = match (args.next(), args.next()) {
            (Some(plan), None) => update_apply::run_worker(std::path::Path::new(&plan)),
            _ => Err("Invalid portable update worker arguments.".into()),
        };
        if let Err(error) = result {
            eprintln!("Trayvora updater: {error}");
            std::process::exit(1);
        }
        return;
    }
    if std::env::args_os().any(|arg| arg == "--mcp") {
        if let Err(error) = data_directory().and_then(mcp::serve) {
            eprintln!("Trayvora MCP: {error}");
            std::process::exit(1);
        }
        return;
    }
    let app = tauri::Builder::default()
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, key, event| {
                    if event.state() == tauri_plugin_global_shortcut::ShortcutState::Released {
                        on_shortcut(app, *key);
                    }
                })
                .build(),
        )
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            show_workspace(app)
        }))
        .plugin(tauri_plugin_dialog::init())
        .on_window_event(|window, event| {
            // Closing the main window keeps Trayvora in the tray; Quit in the tray menu exits.
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if window.label() == "main" {
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
        })
        .setup(|app| {
            let data = data_directory().map_err(io::Error::other)?;
            error_log::notify_with(app.handle().clone());
            activity_log::start(&data, app.handle().clone());
            let pruned = data.clone();
            std::thread::spawn(move || error_log::prune(&pruned));
            maintenance::before_webview(&data);
            let engine = Arc::new(setup_engine(data.clone()).map_err(io::Error::other)?);
            let theme = window_theme(&current_settings(&engine).unwrap_or_default().theme);
            app.manage(engine);
            tauri::WebviewWindowBuilder::from_config(app, &app.config().app.windows[0])?
                .theme(theme)
                .decorations(false)
                .data_directory(data.join("webview"))
                .visible(!std::env::args_os().any(|arg| arg == "--start-hidden"))
                .build()?;
            tray::configure(app)?;
            // Adds Codex Desktop chats that wait until it is closed (created here or imported from Classic).
            codex_registry::watch(data.clone());
            diagnostics::record(&data, diagnostics::Event::Started);
            if let Ok(playback) = audio_playback::load_settings(&data) {
                volume_wheel::set_enabled(playback.alt_wheel);
            }
            volume_wheel::start(app.handle().clone());
            match power::subscribe(app.handle().clone()) {
                Ok(subscription) => {
                    if let Ok(mut state) = app.state::<Arc<Engine>>().power_subscription.lock() {
                        *state = subscription;
                    }
                }
                Err(error) => {
                    eprintln!("Trayvora: {error}");
                    error_log::write(&data, "Windows power events", None, &error);
                }
            }
            maintain_desktop_settings(
                app.handle().clone(),
                app.state::<Arc<Engine>>().inner().clone(),
            );
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            list_sessions,
            get_session,
            create_session,
            import_session,
            media_runtime::open_original_codex_chat,
            rename_session,
            delete_session,
            folder_runtime::import_legacy_organizer,
            legacy_preferences_runtime::import_legacy_preferences,
            error_log::error_log_entries,
            error_log::clear_error_log,
            activity_log::activity_log_entries,
            activity_log::clear_activity_log,
            shell_settings::get_shell_preferences,
            shell_settings::save_ui_language,
            shell_settings::save_discussion_rounds,
            autostart::remove_legacy_startup,
            folder_runtime::get_discussion_folders,
            folder_runtime::effective_session_workspace,
            folder_runtime::history_warnings,
            maintenance::space_report,
            maintenance::clear_cache,
            usage::discussion_usage,
            folder_runtime::discussion_index,
            folder_runtime::discussion_rows,
            folder_runtime::add_discussion_folder,
            folder_runtime::rename_discussion_folder,
            folder_runtime::collapse_discussion_folder,
            folder_runtime::set_discussion_folder_workspace,
            folder_runtime::validate_discussion_move,
            folder_runtime::move_discussion_items,
            folder_runtime::remove_discussion_folder,
            folder_runtime::plan_discussion_deletion,
            folder_runtime::retry_discussion_cleanup,
            folder_runtime::delete_discussion_subtree,
            set_workspace,
            get_settings,
            save_settings,
            autostart::get_startup,
            autostart::set_startup,
            get_appearance_schema,
            patch_appearance,
            account_runtime::agent_readiness,
            account_runtime::delivery_check,
            account_runtime::begin_account_login,
            account_runtime::cancel_account_login,
            account_runtime::account_sign_out,
            claude_binding::set_claude_permissions,
            claude_binding::set_claude_options,
            claude_binding::set_codex_options,
            codex_models,
            get_shortcuts,
            get_voice_capture_settings,
            save_voice_capture_settings,
            list_microphones,
            voice_model_runtime::list_whisper_models,
            voice_model_runtime::download_whisper_model,
            voice_model_runtime::verify_whisper_model,
            voice_model_runtime::cancel_whisper_model,
            voice_runtime::set_voice_target,
            voice_runtime::toggle_discussion_mic,
            voice_runtime::get_voice_review,
            voice_runtime::send_voice_review,
            voice_runtime::discard_voice_review,
            floating_voice::show_floating_voice,
            floating_voice::get_voice_indicator,
            floating_voice::toggle_floating_voice,
            floating_voice::hide_floating_voice,
            update_runtime::confirm_update_boot,
            update_runtime::check_portable_update,
            update_runtime::apply_portable_update,
            update_runtime::cancel_portable_update,
            save_shortcuts,
            export_ide_extension,
            get_mcp_config,
            list_attachments,
            add_attachments,
            attach_clipboard_image,
            remove_attachment,
            preview_attachment,
            media_runtime::read_preview_image,
            media_runtime::resolve_preview_link,
            media_runtime::workspace_preview_kind,
            media_runtime::open_html_preview,
            media_runtime::open_attachment_html,
            media_runtime::render_html_snippet,
            media_runtime::open_html_in_browser,
            media_runtime::open_external_web_link,
            list_desktop_threads,
            list_claude_chats,
            link_claude_chat,
            create_desktop_thread,
            link_desktop_thread,
            steer_message,
            key_phrases::get_key_phrases,
            key_phrases::save_key_phrases,
            command_runtime::command_suggestions,
            command_runtime::run_provider_command,
            terminal_commands::list_terminals,
            terminal_commands::open_terminal,
            terminal_commands::terminal_snapshot,
            terminal_commands::terminal_write,
            terminal_commands::terminal_resize,
            terminal_commands::close_terminal,
            list_files,
            read_file,
            git_changes,
            read_diff,
            explorer_runtime::explorer_roots,
            explorer_runtime::explorer_files,
            explorer_runtime::add_explorer_folder,
            explorer_runtime::remove_explorer_folder,
            explorer_runtime::explorer_read_file,
            explorer_runtime::explorer_read_diff,
            explorer_runtime::explorer_adjacent_change,
            workspace_actions::open_workspace_folder,
            workspace_actions::workspace_git_head,
            workspace_actions::initialize_workspace_git,
            explorer_watch::watch_explorer,
            explorer_watch::unwatch_explorer,
            preview_runtime::open_code_preview,
            preview_runtime::ask_about_preview,
            preview_runtime::open_local_preview,
            activity_runtime::draft_activity_question,
            start_recording,
            stop_recording,
            openai_key_configured,
            save_openai_key,
            question_history,
            reset_question_history,
            ask_openai,
            stop_question,
            send_message,
            submit_message,
            resolve_decision,
            set_draft,
            set_queue_paused,
            edit_queued,
            remove_queued,
            retry_unsent,
            resolve_unconfirmed,
            check_reply,
            set_recovery_session,
            stop_agent,
            search_discussions,
            export_discussion_markdown,
            workbench::draft_peer_review,
            workbench::preview_route,
            session_changes::session_changes,
            session_changes::mark_finding,
            session_changes::session_patch,
            session_changes::isolate_worktree,
            session_changes::take_worktree_file,
            queue_runtime::resolve_handoff,
            team_profiles::team_profile,
            team_profiles::save_team_profile,
            team_profiles::apply_team_profile,
            team_profiles::workspace_branch,
            live_target,
            window_menu,
            command_runtime::agent_models,
            workbench::open_aside,
            workbench::return_from_aside,
            workbench::visit_discussion,
            workbench::get_prompt_templates,
            workbench::request_history,
            request_history::history_chats,
            request_history::history_select_chat,
            request_history::history_requests,
            request_history::history_request,
            request_history::history_delete,
            diagnostics::app_diagnostics,
            workbench::edit_prompt_template,
            answer_approval,
            stop_message,
            transcribe_audio,
            transcribe_audio_batch,
            get_recording_level,
            volume_wheel::volume_wheel_available,
            export_transcript,
            export_audio_batch,
            get_playback_settings,
            save_playback_settings,
            list_playback_outputs,
            list_windows_speech_voices,
            speak_text,
            export_speech_file,
            stop_audio
        ])
        .build(tauri::generate_context!());
    let app = match app {
        Ok(app) => app,
        Err(error) => {
            let message = error.to_string();
            if let Ok(data) = data_directory() {
                error_log::write_kind(&data, "Startup", None, "Startup", &message, "");
            }
            startup_failed(&message);
            std::process::exit(1);
        }
    };
    app.run(|app, event| {
            if let tauri::RunEvent::ExitRequested { .. } = event {
                let engine = app.state::<Arc<Engine>>();
                if let Ok(jobs) = engine.jobs.lock() {
                    for job in jobs.values().flat_map(|group| group.values()) {
                        job.stop_all();
                    }
                }
                if let Ok(mut subscription) = engine.power_subscription.lock() {
                    power::unsubscribe(std::mem::take(&mut *subscription));
                }
                engine.accounts.stop_all();
                let _ = engine.terminals.stop_all();
                let _ = stop_audio(engine.clone());
                let _ = voice_model_runtime::cancel_whisper_model(engine.clone());
                let _ = stop_question(engine.clone());
                let recording = lock(&engine.audio)
                    .ok()
                    .and_then(|mut audio| audio.recording.take());
                drop(recording);
            }
        });
}

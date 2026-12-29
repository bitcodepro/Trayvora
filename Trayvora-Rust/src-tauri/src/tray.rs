//! The notification-area icon: open on a single click, record, stop everything while work runs,
//! start with Windows, and a background check of a configured signed update channel.
use crate::{
    floating_voice, lock, portable_update, shortcut_event, show_workspace, stop_question,
    voice_runtime, Engine,
};
use std::{sync::Arc, time::Duration};
use tauri::{
    menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Emitter, Manager,
};

static UKRAINIAN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Tray labels follow the interface language saved when Trayvora starts.
fn tr(text: &str) -> String {
    if !UKRAINIAN.load(std::sync::atomic::Ordering::Relaxed) {
        return text.to_owned();
    }
    match text {
        "Show Trayvora" => "Показати Trayvora",
        "Quit Trayvora" => "Вийти з Trayvora",
        "Hide to tray" => "Сховати в трей",
        "Record / Stop" => "Записати / Зупинити",
        "Show floating microphone" => "Показувати плаваючий мікрофон",
        "Quick questions" => "Швидкі запитання",
        "Deep questions" => "Глибокі запитання",
        "Settings…" => "Параметри…",
        "Accounts…" => "Облікові записи…",
        "History…" => "Історія…",
        "Start with Windows" => "Запускати разом із Windows",
        "Start with Windows (used by another Trayvora folder)" => {
            "Запускати разом із Windows (використовує інша папка Trayvora)"
        }
        "Updates…" => "Оновлення…",
        "Stop audio" => "Зупинити аудіо",
        "Stop everything" => "Зупинити все",
        "Update available" => "Доступне оновлення",
        other => other,
    }
    .to_owned()
}

const UPDATE_FIRST_CHECK: Duration = Duration::from_secs(60);
const UPDATE_INTERVAL: Duration = Duration::from_secs(12 * 60 * 60);

/// Something the user may want to stop: agent work, recording or playback, or a question.
pub(crate) fn busy(engine: &Engine) -> bool {
    lock(&engine.jobs).is_ok_and(|jobs| jobs.values().any(|group| !group.is_empty()))
        || lock(&engine.audio).is_ok_and(|audio| audio.recording.is_some() || audio.stop.is_some())
        || lock(&engine.question_stop).is_ok_and(|question| question.is_some())
}

/// Stops agent deliveries, recording, playback and questions. Queues stay as they are.
pub(crate) fn stop_everything(app: &AppHandle) {
    let engine = app.state::<Arc<Engine>>();
    if let Ok(jobs) = engine.jobs.lock() {
        for job in jobs.values().flat_map(|group| group.values()) {
            job.stop_all();
        }
    }
    let _ = stop_question(engine.clone());
    let _ = voice_runtime::cancel_audio(app, &engine);
    let _ = crate::stop_audio(engine.clone());
    crate::activity_log::add("Stopped", "Stop everything from the tray.");
    shortcut_event(app, "cancelled", None);
}

fn startup_label(status: &Result<crate::autostart::Status, String>) -> (String, bool, bool) {
    match status {
        Err(_) => (tr("Start with Windows"), false, false),
        Ok(status) if status.other_installation() => (
            tr("Start with Windows (used by another Trayvora folder)"),
            false,
            true,
        ),
        Ok(status) => (tr("Start with Windows"), status.enabled(), true),
    }
}

pub(crate) fn configure(app: &tauri::App) -> tauri::Result<()> {
    if let Ok(settings) = app.state::<Arc<Engine>>().store.load_settings() {
        UKRAINIAN.store(
            crate::shell_settings::ui_language(&settings) == "uk",
            std::sync::atomic::Ordering::Relaxed,
        );
    }
    let show = MenuItem::with_id(app, "show", tr("Show Trayvora"), true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", tr("Quit Trayvora"), true, None::<&str>)?;
    let hide = MenuItem::with_id(app, "hide", tr("Hide to tray"), true, None::<&str>)?;
    let record = MenuItem::with_id(app, "record", tr("Record / Stop"), true, None::<&str>)?;
    let floating = MenuItem::with_id(
        app,
        "floating",
        tr("Show floating microphone"),
        true,
        None::<&str>,
    )?;
    let quick = MenuItem::with_id(app, "quick", tr("Quick questions"), true, None::<&str>)?;
    let deep = MenuItem::with_id(app, "deep", tr("Deep questions"), true, None::<&str>)?;
    let settings = MenuItem::with_id(app, "settings", tr("Settings…"), true, None::<&str>)?;
    let accounts = MenuItem::with_id(app, "accounts", tr("Accounts…"), true, None::<&str>)?;
    let history = MenuItem::with_id(app, "history", tr("History…"), true, None::<&str>)?;
    let (label, checked, enabled) = startup_label(&crate::autostart::current());
    let startup = CheckMenuItem::with_id(app, "startup", label, enabled, checked, None::<&str>)?;
    let updates = MenuItem::with_id(app, "updates", tr("Updates…"), true, None::<&str>)?;
    let stop = MenuItem::with_id(app, "stop-audio", tr("Stop audio"), true, None::<&str>)?;
    let stop_all = MenuItem::with_id(app, "stop-all", tr("Stop everything"), false, None::<&str>)?;
    let separator = PredefinedMenuItem::separator(app)?;
    let separator_end = PredefinedMenuItem::separator(app)?;
    let menu = Menu::with_items(
        app,
        &[
            &show,
            &hide,
            &record,
            &floating,
            &quick,
            &deep,
            &history,
            &separator,
            &settings,
            &accounts,
            &startup,
            &updates,
            &separator_end,
            &stop,
            &stop_all,
            &quit,
        ],
    )?;
    let startup_item = startup.clone();
    let mut builder = TrayIconBuilder::with_id("trayvora")
        .tooltip("Trayvora")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(move |app, event| match event.id().as_ref() {
            "show" => show_workspace(app),
            "hide" => {
                if let Some(window) = app.get_webview_window("main") {
                    let _ = window.hide();
                }
            }
            "record" => {
                let app = app.clone();
                tauri::async_runtime::spawn(async move {
                    crate::activity_log::add(
                        crate::activity_log::PRESS_KIND,
                        "Record / Stop from the tray",
                    );
                    let engine = app.state::<Arc<Engine>>().inner().clone();
                    if let Err(error) =
                        voice_runtime::toggle(&app, &engine, crate::voice_routes::Mode::Dictate)
                            .await
                    {
                        shortcut_event(&app, "error", Some(error));
                    }
                });
            }
            "floating" => {
                let app = app.clone();
                tauri::async_runtime::spawn(async move {
                    if let Err(error) = floating_voice::show(&app) {
                        shortcut_event(&app, "error", Some(error));
                    }
                });
            }
            "quick" | "deep" | "history" | "settings" | "updates" | "accounts" => {
                show_workspace(app);
                let _ = app.emit_to("main", "tray-open", event.id().as_ref());
            }
            "startup" => {
                let wanted = crate::autostart::current().is_ok_and(|status| !status.enabled());
                let result = crate::autostart::set(wanted);
                if let Err(error) = &result {
                    crate::error_log::write(
                        &app.state::<Arc<Engine>>().data_root,
                        "Start with Windows",
                        None,
                        error,
                    );
                }
                let (label, checked, enabled) = startup_label(&crate::autostart::current());
                let _ = startup_item.set_text(label);
                let _ = startup_item.set_checked(checked);
                let _ = startup_item.set_enabled(enabled);
                let _ = app.emit("startup-changed", ());
            }
            "stop-audio" => {
                let app = app.clone();
                tauri::async_runtime::spawn_blocking(move || {
                    let engine = app.state::<Arc<Engine>>();
                    let _ = stop_question(engine.clone());
                    let _ = voice_runtime::cancel_audio(&app, &engine);
                    shortcut_event(&app, "cancelled", None);
                });
            }
            "stop-all" => {
                let app = app.clone();
                tauri::async_runtime::spawn_blocking(move || stop_everything(&app));
            }
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } | TrayIconEvent::DoubleClick {
                    button: MouseButton::Left,
                    ..
                }
            ) {
                show_workspace(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app)?;
    watch_busy(app.handle().clone(), stop_all);
    check_updates(app.handle().clone(), updates);
    Ok(())
}

/// "Stop everything" is available only while something runs.
fn watch_busy(app: AppHandle, item: MenuItem<tauri::Wry>) {
    tauri::async_runtime::spawn(async move {
        let mut shown = false;
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let running = busy(&app.state::<Arc<Engine>>());
            if running != shown && item.set_enabled(running).is_ok() {
                shown = running;
            }
        }
    });
}

/// Checks the configured signed channel a minute after start and then every 12 hours.
fn check_updates(app: AppHandle, item: MenuItem<tauri::Wry>) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(UPDATE_FIRST_CHECK).await;
        loop {
            if let Some(version) = available_update(&app).await {
                let _ = item.set_text(format!("{} · {version}…", tr("Update available")));
            }
            tokio::time::sleep(UPDATE_INTERVAL).await;
        }
    });
}

async fn available_update(app: &AppHandle) -> Option<String> {
    let folder = std::env::current_exe().ok()?.parent()?.to_owned();
    let policy = match portable_update::load_policy(&folder, crate::package_check::VERSION) {
        Ok(Some(policy)) => policy,
        Ok(None) => return None,
        Err(error) => {
            crate::error_log::write(
                &app.state::<Arc<Engine>>().data_root,
                "Checking for updates",
                None,
                &error,
            );
            return None;
        }
    };
    let (_keep, cancel) = tokio::sync::watch::channel(false);
    match portable_update::check(&policy, cancel).await {
        Ok(update) => Some(update.manifest().version.clone()),
        Err(error) if error == "No newer Rust portable update is available." => None,
        Err(error) => {
            crate::error_log::write(
                &app.state::<Arc<Engine>>().data_root,
                "Checking for updates",
                None,
                &error,
            );
            None
        }
    }
}

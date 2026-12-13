use crate::{
    audio_playback, configured_shortcuts, hotkeys, legacy_appearance, legacy_links,
    legacy_preferences, legacy_shell, lock,
    mcp, secret, voice_preferences, AppState,
};
use serde::Serialize;
use serde_json::{json, Value};
use std::path::PathBuf;
use tauri::{AppHandle, Emitter};

#[derive(Serialize)]
pub(crate) struct ImportReport {
    imported: Vec<&'static str>,
    warnings: Vec<String>,
}

fn merge_speech(
    stored: &mut Value,
    speech: &legacy_preferences::LegacySpeech,
) -> Result<bool, String> {
    let mut voice: voice_preferences::Preferences = match stored.get("voiceCapture") {
        Some(value) => serde_json::from_value(value.clone()).map_err(|e| e.to_string())?,
        None => voice_preferences::Preferences::default(),
    };
    let cloud = speech.backend == Some(voice_preferences::Backend::OpenAi)
        || [
            speech.session_backend,
            speech.question_backend,
            speech.system_backend,
        ]
        .into_iter()
        .any(|backend| backend == Some(Some(voice_preferences::Backend::OpenAi)));
    if let Some(backend) = speech.backend {
        voice.backend = backend;
        stored["transcriptionBackend"] = json!(match backend {
            voice_preferences::Backend::Whisper => "whisper",
            voice_preferences::Backend::OpenAi => "openai",
        });
    }
    if let Some(model) = &speech.whisper_model {
        voice.whisper_model = model.clone();
    }
    if let Some(model) = &speech.openai_model {
        voice.openai_model = model.clone();
        stored["openaiTranscriptionModel"] = json!(model);
    }
    if let Some(hints) = &speech.hints {
        voice.hints = hints.clone();
    }
    if let Some(backend) = speech.session_backend {
        voice.session_backend = backend;
    }
    if let Some(backend) = speech.question_backend {
        voice.question_backend = backend;
    }
    if let Some(backend) = speech.system_backend {
        voice.system_backend = backend;
    }
    stored["voiceCapture"] = serde_json::to_value(voice.validate()?).map_err(|e| e.to_string())?;
    Ok(cloud)
}

fn merge_playback(
    stored: &mut Value,
    playback: &legacy_preferences::LegacyPlayback,
    warnings: &mut Vec<String>,
) -> bool {
    if let Some(cloud) = playback.cloud {
        stored["speechBackend"] = json!(if cloud { "openai" } else { "windows" });
    }
    if let Some(voice) = &playback.openai_voice {
        stored["openaiVoice"] = json!(voice);
    }
    if let Some(speed) = playback
        .openai_speed
        .filter(|speed| speed.is_finite() && (0.25..=4.0).contains(speed))
    {
        stored["openaiSpeed"] = json!(speed);
    }
    // The OpenAI speed is its own setting now; the shared rate is the Windows voice rate.
    let _ = warnings;
    let rate = playback.windows_rate;
    if let Some(rate) = rate {
        stored["speechRate"] = json!(rate);
    }
    playback.cloud == Some(true)
}

fn merge_appearance(
    mut stored: Value,
    appearance: &legacy_appearance::LegacyAppearance,
) -> Result<Value, String> {
    for (name, theme) in &appearance.themes {
        let mut colors = json!(theme.colors);
        if theme.reset_primary_ink {
            colors["primary-ink"] = Value::Null;
        }
        stored = mcp::edit_appearance(
            stored,
            &json!({
                "theme": name,
                "colors": colors,
                "typography": theme.typography,
            }),
        )?;
    }
    if let Some(theme) = &appearance.theme {
        stored["theme"] = json!(theme);
    }
    if let Some(plain_replies) = appearance.plain_replies {
        stored["plainReplies"] = json!(plain_replies);
    }
    Ok(stored)
}

#[cfg(test)]
#[test]
fn appearance_import_keeps_unrelated_fields_and_resets_legacy_primary_ink() {
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(
        folder.path().join("appearance.json"),
        json!({
            "ActiveTheme": "light",
            "PlainReplies": true,
            "Chat": {"Font": "Segoe UI, Arial"},
            "Light": {"UseDefaultPrimaryInk": true, "Colors": {"accent": "#334499"}},
            "Dark": {"Colors": {"on-accent": "#EEDDCC"}}
        })
        .to_string(),
    )
    .unwrap();
    let patch = legacy_appearance::load(folder.path()).unwrap().unwrap();
    let settings = merge_appearance(
        json!({
            "theme":"dark",
            "notifyReplies":true,
            "appearance":{"light":{"colors":{"primary-ink":"#101010","surface":"#EEEEEE"}}}
        }),
        &patch,
    )
    .unwrap();
    assert_eq!(settings["theme"], "light");
    assert_eq!(settings["plainReplies"], true);
    assert_eq!(settings["notifyReplies"], true);
    assert_eq!(
        settings["appearance"]["light"]["colors"]["accent"],
        "#334499"
    );
    assert_eq!(
        settings["appearance"]["light"]["colors"]["surface"],
        "#EEEEEE"
    );
    assert!(settings["appearance"]["light"]["colors"]
        .get("primary-ink")
        .is_none());
    assert_eq!(
        settings["appearance"]["dark"]["colors"]["primary-ink"],
        "#EEDDCC"
    );
    assert_eq!(
        settings["appearance"]["dark"]["typography"]["agent-replies"]["font"],
        "Segoe UI, Arial"
    );
}

#[tauri::command]
pub(crate) async fn import_legacy_preferences(
    window: tauri::WebviewWindow,
    app: AppHandle,
    engine: AppState<'_>,
    directory: PathBuf,
) -> Result<ImportReport, String> {
    if window.label() != "main" {
        return Err("Import legacy settings from the main window.".into());
    }
    let engine = engine.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let mut plan = legacy_preferences::load(&directory)?;
        let appearance = legacy_appearance::load(&directory)?;
        let appearance = appearance.filter(|patch| {
            plan.warnings.extend(patch.warnings.iter().cloned());
            patch.has_changes()
        });
        let mut imported = Vec::new();
        if plan.speech.is_some() {
            imported.push("recognition");
        }
        if plan.shortcuts.is_some() {
            imported.push("voice shortcuts");
        }
        if plan.playback.is_some() {
            imported.push("playback");
        }
        if appearance.is_some() {
            imported.push("appearance");
        }
        let mut shell = legacy_shell::load(&directory)?;
        imported.extend(shell.labels());
        plan.warnings.append(&mut shell.warnings);
        let mut links = legacy_links::load(&directory);
        imported.extend(links.labels());
        plan.warnings.append(&mut links.warnings);
        if imported.is_empty() {
            return Err(plan
                .warnings
                .pop()
                .unwrap_or_else(|| "No supported legacy settings were found.".into()));
        }
        let _settings = lock(&engine.route_settings)?;
        let mut active_shortcuts = lock(&engine.shortcuts)?;
        let previous_shortcuts = *active_shortcuts;
        let shortcuts = plan
            .shortcuts
            .as_ref()
            .map(|legacy| configured_shortcuts(&engine).map(|current| legacy.merge(current)))
            .transpose()?;
        if let Some(shortcuts) = &shortcuts {
            active_shortcuts.apply(
                &mut hotkeys::AppRegistrar(&app),
                hotkeys::Shortcuts::parse(shortcuts)?,
                true,
            )?;
        }

        let volume = plan.playback.as_ref().and_then(|playback| playback.volume);
        let voice = plan
            .playback
            .as_ref()
            .and_then(|playback| playback.windows_voice.clone());
        let mut needs_key = false;
        let save = audio_playback::import_legacy(&engine.data_root, volume, voice, || {
            mcp::update_settings(&engine.data_root, |mut stored| {
                if let Some(speech) = &plan.speech {
                    needs_key |= merge_speech(&mut stored, speech)?;
                }
                if let Some(playback) = &plan.playback {
                    needs_key |= merge_playback(&mut stored, playback, &mut plan.warnings);
                }
                if let Some(appearance) = &appearance {
                    stored = merge_appearance(stored, appearance)?;
                }
                stored = shell.merge_settings(stored);
                stored = links.merge_settings(stored);
                if let Some(shortcuts) = &shortcuts {
                    stored["shortcuts"] =
                        serde_json::to_value(shortcuts).map_err(|e| e.to_string())?;
                }
                Ok(stored)
            })
        });
        if let Err(error) = save {
            if shortcuts.is_some()
                && active_shortcuts
                    .apply(&mut hotkeys::AppRegistrar(&app), previous_shortcuts, true)
                    .is_err()
            {
                return Err(format!(
                    "{error} The earlier shortcut registrations could not all be restored."
                ));
            }
            return Err(error);
        }
        if let Err(error) = shell.apply_files(&engine.data_root) {
            shell.warnings.push(error);
        }
        plan.warnings.append(&mut shell.warnings);
        match links.apply(&engine.store, &engine.data_root) {
            Ok(created) => {
                for session in &created {
                    crate::publish_session(&app, session);
                }
            }
            Err(error) => links.warnings.push(error),
        }
        plan.warnings.append(&mut links.warnings);
        if needs_key && !secret::configured(&engine.data_root) {
            plan.warnings.push(
                "Add an OpenAI API key here to use the imported OpenAI audio settings.".into(),
            );
        }
        let _ = app.emit("legacy-preferences-imported", ());
        Ok(ImportReport {
            imported,
            warnings: plan.warnings,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

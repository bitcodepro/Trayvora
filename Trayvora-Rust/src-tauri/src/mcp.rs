use crate::{openai_audio::SpeechFormat, storage::Store};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::{Deserialize, Deserializer};
use serde_json::{json, Value};
use std::{
    fs,
    io::{BufRead, Read, Write},
    path::{Component, Path, PathBuf},
};
use tokio::sync::watch;

const MAX_REQUEST_BYTES: usize = 1024 * 1024;
const MAX_AUDIO_BYTES: usize = 25_000_000;
const MAX_BASE64_BYTES: usize = MAX_AUDIO_BYTES.div_ceil(3) * 4;
const MAX_INLINE_REQUEST_BYTES: usize = MAX_REQUEST_BYTES + MAX_BASE64_BYTES;
const TRANSCRIPTION_FORMATS: &[&str] = &[
    "wav", "mp3", "flac", "mp4", "mpeg", "mpga", "m4a", "ogg", "webm",
];

pub const AREAS: &[&str] = &[
    "interface",
    "agent-replies",
    "user-messages",
    "composer",
    "chat-details",
    "activity",
    "sidebar",
    "workspace",
    "buttons",
    "menus",
    "dropdowns",
    "tabs",
    "input",
    "toggles",
    "code",
    "headings",
    "labels",
    "tooltips",
];
pub(crate) const COLORS: &[&str] = &[
    "background",
    "surface",
    "elevated",
    "sidebar",
    "hover",
    "text",
    "muted",
    "subtle",
    "accent",
    "border",
    "selection",
    "workspace-rail",
    "rail-text",
    "button-text",
    "button-hover-text",
    "button-hover-bg",
    "button-border",
    "primary-ink",
    "input-bg",
    "menu-bg",
    "menu-hover",
    "dropdown-bg",
    "dropdown-hover",
    "danger",
    "success",
    "warning",
    "diff-addition",
    "diff-removal",
    "code-bg",
    "code-text",
];

type Output = std::sync::Arc<std::sync::Mutex<std::io::Stdout>>;
type Active = std::sync::Arc<std::sync::Mutex<Option<(Value, tokio::sync::watch::Sender<bool>)>>>;

fn write_response(output: &Output, response: &Value) -> Result<(), String> {
    let mut output = output.lock().map_err(|_| "MCP output is unavailable.")?;
    serde_json::to_writer(&mut *output, response).map_err(|e| e.to_string())?;
    output.write_all(b"\n").map_err(|e| e.to_string())?;
    output.flush().map_err(|e| e.to_string())
}

fn inline_transcription(request: &Value) -> bool {
    request["method"] == "tools/call"
        && request.get("id").is_some()
        && request["params"]["name"] == "transcribe_audio"
        && request["params"]["arguments"]["audioBase64"].is_string()
}

pub fn serve(root: PathBuf) -> Result<(), String> {
    let store = Store::new(root.clone())?;
    let output = std::sync::Arc::new(std::sync::Mutex::new(std::io::stdout()));
    let active: Active = Default::default();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|error| error.to_string())?;
    let stdin = std::io::stdin();
    let mut input = stdin.lock();
    loop {
        let mut line = String::new();
        let bytes = (&mut input)
            .take(MAX_INLINE_REQUEST_BYTES as u64 + 1)
            .read_line(&mut line)
            .map_err(|e| e.to_string())?;
        if bytes == 0 {
            break;
        }
        if bytes > MAX_INLINE_REQUEST_BYTES {
            return Err("MCP request exceeds the inline audio frame limit.".into());
        }
        let mut request: Value = match serde_json::from_str(&line) {
            Ok(request) => request,
            Err(_) => {
                write_response(
                    &output,
                    &json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Invalid JSON"}}),
                )?;
                continue;
            }
        };
        if bytes > MAX_REQUEST_BYTES && !inline_transcription(&request) {
            return Err("MCP requests other than inline transcription are limited to 1 MB.".into());
        }
        drop(line);
        if request["method"] == "notifications/cancelled" {
            if let Some((id, stop)) = active
                .lock()
                .map_err(|_| "MCP job state unavailable.")?
                .as_ref()
            {
                if *id == request["params"]["requestId"] {
                    stop.send_replace(true);
                }
            }
            continue;
        }
        let audio = request["method"] == "tools/call"
            && matches!(
                request["params"]["name"].as_str(),
                Some("transcribe_audio" | "synthesize_speech")
            );
        if audio && request.get("id").is_some() {
            let id = request["id"].clone();
            let mut state = active.lock().map_err(|_| "MCP job state unavailable.")?;
            if state.is_some() {
                write_response(
                    &output,
                    &audio_response(id, Err("Another audio request is running.".into())),
                )?;
                continue;
            }
            let (stop, receiver) = tokio::sync::watch::channel(false);
            *state = Some((id.clone(), stop));
            drop(state);
            let output = output.clone();
            let active = active.clone();
            let root = root.clone();
            let params = request["params"].take();
            runtime.spawn(async move {
                let mut receiver = receiver;
                let result = audio_call(&root, params, &mut receiver).await;
                let cancelled = *receiver.borrow();
                let mut state = match active.lock() {
                    Ok(state) => state,
                    Err(_) => return,
                };
                if !cancelled {
                    let _ = write_response(&output, &audio_response(id, result));
                }
                *state = None;
            });
        } else if let Some(response) = dispatch(&store, &root, &request) {
            write_response(&output, &response)?;
        }
    }
    if let Some((_, stop)) = active
        .lock()
        .map_err(|_| "MCP job state unavailable.")?
        .take()
    {
        stop.send_replace(true);
    }
    runtime.shutdown_timeout(std::time::Duration::from_secs(2));
    Ok(())
}

fn audio_response(id: Value, result: Result<Value, String>) -> Value {
    let value = match result {
        Ok(value) => value,
        Err(error) => json!({"isError":true,"content":[{"type":"text","text":error}]}),
    };
    json!({"jsonrpc":"2.0","id":id,"result":value})
}

fn provided<'de, D, T>(value: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(value).map(Some)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TranscriptionArgs {
    #[serde(default, deserialize_with = "provided")]
    path: Option<PathBuf>,
    #[serde(default, deserialize_with = "provided")]
    audio_base64: Option<String>,
    #[serde(default, deserialize_with = "provided")]
    format: Option<String>,
    #[serde(default, deserialize_with = "provided")]
    language: Option<String>,
    #[serde(default, deserialize_with = "provided")]
    prompt: Option<String>,
}

enum AudioInput {
    File(PathBuf),
    Inline(String),
}

fn audio_format(extension: &str) -> Option<&'static str> {
    TRANSCRIPTION_FORMATS
        .iter()
        .copied()
        .find(|format| format.eq_ignore_ascii_case(extension))
}

impl TranscriptionArgs {
    fn validate(
        self,
    ) -> Result<(AudioInput, &'static str, Option<String>, Option<String>), String> {
        if self.language.as_ref().is_some_and(|language| {
            language.len() != 2 || !language.bytes().all(|value| value.is_ascii_lowercase())
        }) {
            return Err("Use a two-letter language code or omit language.".into());
        }
        if self
            .prompt
            .as_ref()
            .is_some_and(|prompt| prompt.len() > 16_000)
        {
            return Err("Transcription hints exceed 16 KB.".into());
        }
        let (input, extension) =
            match (self.path, self.audio_base64, self.format) {
                (Some(path), None, None) => {
                    let extension = path
                        .extension()
                        .and_then(|ext| ext.to_str())
                        .and_then(audio_format)
                        .ok_or("Choose a supported audio file format.")?;
                    (AudioInput::File(path), extension)
                }
                (None, Some(encoded), Some(extension)) => {
                    if encoded.is_empty() || encoded.len() > MAX_BASE64_BYTES {
                        return Err("Supply audio between 1 byte and 25 MB.".into());
                    }
                    let extension =
                        audio_format(&extension).ok_or("Choose a supported audio format.")?;
                    (AudioInput::Inline(encoded), extension)
                }
                _ => return Err(
                    "Provide either an absolute local audio path or base64 audio and its format."
                        .into(),
                ),
            };
        Ok((input, extension, self.language, self.prompt))
    }
}

fn open_local_audio(path: &Path) -> Result<fs::File, String> {
    if !path.is_absolute()
        || path.to_str().is_none_or(|value| {
            value.len() > 32_768 || value.starts_with(r"\\") || value.starts_with("//")
        })
        || path.components().any(|part| match part {
            Component::ParentDir => true,
            Component::Normal(name) => name.to_string_lossy().contains(':'),
            _ => false,
        })
    {
        return Err("Choose an absolute local audio path.".into());
    }
    // Inspect ancestors before traversing them so a directory link cannot redirect this read.
    let ancestors: Vec<_> = path.ancestors().collect();
    for part in ancestors.into_iter().rev() {
        let metadata =
            fs::symlink_metadata(part).map_err(|_| "Cannot inspect the local audio file.")?;
        #[cfg(windows)]
        let reparse = {
            use std::os::windows::fs::MetadataExt;
            metadata.file_attributes() & 0x400 != 0
        };
        #[cfg(not(windows))]
        let reparse = false;
        if reparse
            || metadata.file_type().is_symlink()
            || (part == path && !metadata.is_file())
            || (part != path && !metadata.is_dir())
        {
            return Err("Choose a regular local audio file without links or junctions.".into());
        }
    }
    let file = fs::File::open(path).map_err(|_| "Cannot open the local audio file.")?;
    let metadata = file
        .metadata()
        .map_err(|_| "Cannot inspect the local audio file.")?;
    if !metadata.is_file() || metadata.len() == 0 || metadata.len() > MAX_AUDIO_BYTES as u64 {
        return Err("Supply audio between 1 byte and 25 MB.".into());
    }
    Ok(file)
}

struct StagedAudio {
    path: PathBuf,
    _directory: tempfile::TempDir,
}

fn stage_audio(
    root: &Path,
    input: AudioInput,
    format: &'static str,
    stop: &watch::Receiver<bool>,
) -> Result<StagedAudio, String> {
    if *stop.borrow() {
        return Err("Audio operation cancelled.".into());
    }
    let encoded;
    let (mut input, read_error): (Box<dyn Read + '_>, _) = match input {
        AudioInput::File(path) => (
            Box::new(open_local_audio(&path)?),
            "Cannot read the local audio file.",
        ),
        AudioInput::Inline(data) => {
            encoded = data;
            (
                Box::new(base64::read::DecoderReader::new(
                    encoded.as_bytes(),
                    &STANDARD,
                )),
                "Inline audio must be valid base64.",
            )
        }
    };
    let root = root
        .canonicalize()
        .map_err(|_| "The Trayvora data folder is unavailable.")?;
    let directory = tempfile::Builder::new()
        .prefix(".mcp-audio-")
        .tempdir_in(root)
        .map_err(|_| "Cannot stage audio in the Trayvora data folder.")?;
    let path = directory.path().join(format!("recording.{format}"));
    let mut output =
        fs::File::create_new(&path).map_err(|_| "Cannot create the staged audio file.")?;
    let mut buffer = [0; 32 * 1024];
    let mut size = 0;
    loop {
        if *stop.borrow() {
            return Err("Audio operation cancelled.".into());
        }
        let count = input.read(&mut buffer).map_err(|_| read_error)?;
        if count == 0 {
            break;
        }
        size += count;
        if size > MAX_AUDIO_BYTES {
            return Err("Supply audio between 1 byte and 25 MB.".into());
        }
        output
            .write_all(&buffer[..count])
            .map_err(|_| "Cannot write the staged audio file.")?;
    }
    if size == 0 {
        return Err("Supply audio between 1 byte and 25 MB.".into());
    }
    drop(output);
    Ok(StagedAudio {
        path,
        _directory: directory,
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SpeechArgs {
    text: String,
    #[serde(default, deserialize_with = "provided")]
    format: Option<String>,
}

impl SpeechArgs {
    fn format(&self) -> Result<SpeechFormat, String> {
        self.format
            .as_deref()
            .map(SpeechFormat::parse)
            .transpose()
            .map(|value| value.unwrap_or(SpeechFormat::Mp3))
    }
}

async fn audio_call(
    root: &Path,
    mut params: Value,
    stop: &mut watch::Receiver<bool>,
) -> Result<Value, String> {
    let settings = Store::new(root.to_owned())?.load_settings()?;
    if settings["allowAudioMcp"].as_bool() != Some(true) {
        return Err("Enable Allow audio requests from MCP in Trayvora Settings.".into());
    }
    let key = crate::secret::get(root)?;
    let args = params["arguments"].take();
    match params["name"].as_str() {
        Some("transcribe_audio") => {
            if settings["transcriptionBackend"] != "openai" {
                return Err("Select OpenAI transcription in Settings.".into());
            }
            let request: TranscriptionArgs = serde_json::from_value(args)
                .map_err(|_| "Provide valid transcription arguments.")?;
            let (input, format, language, prompt) = request.validate()?;
            let root = root.to_owned();
            let stage_stop = stop.clone();
            let staged =
                tokio::task::spawn_blocking(move || stage_audio(&root, input, format, &stage_stop))
                    .await
                    .map_err(|_| "Audio staging stopped.")??;
            let model = settings["openaiTranscriptionModel"]
                .as_str()
                .unwrap_or(crate::openai_audio::TRANSCRIPTION_MODEL);
            let text = crate::openai_audio::transcribe(
                &key,
                &staged.path,
                model,
                language.as_deref(),
                prompt.as_deref(),
                stop,
            )
            .await?;
            Ok(json!({"content":[{"type":"text","text":text}],"structuredContent":{"text":text}}))
        }
        Some("synthesize_speech") => {
            if settings["speechBackend"] != "openai" {
                return Err("Select OpenAI playback in Settings.".into());
            }
            let request: SpeechArgs = serde_json::from_value(args)
                .map_err(|_| "Provide text and an optional WAV or MP3 format.")?;
            let voice = settings["openaiVoice"].as_str().unwrap_or("marin");
            let speed = settings["openaiSpeed"]
                .as_f64()
                .filter(|speed| (0.25..=4.0).contains(speed))
                .unwrap_or(1.15) as f32;
            let format = request.format()?;
            let audio = crate::openai_audio::synthesize_formatted(
                &key,
                &request.text,
                crate::openai_audio::SPEECH_MODEL,
                voice,
                speed,
                format,
                stop,
            )
            .await?;
            if audio.len() > MAX_AUDIO_BYTES {
                return Err("The generated audio exceeds 25 MB.".into());
            }
            Ok(
                json!({"structuredContent":{"format":format.extension(),"mimeType":format.mime_type()},"content":[{"type":"audio","mimeType":format.mime_type(),"data":STANDARD.encode(audio)}]}),
            )
        }
        _ => Err("Unknown audio tool.".into()),
    }
}
pub(crate) fn appearance_schema(settings: &Value) -> Value {
    json!({"activeTheme":settings.get("theme").unwrap_or(&json!("dark")),
      "allowChanges":settings.get("allowAppearanceMcp").and_then(Value::as_bool).unwrap_or(false),
      "appearance":settings.get("appearance").cloned().unwrap_or(json!({"dark":{},"light":{}})),
      "plainReplies":settings["plainReplies"].as_bool().unwrap_or(false),
      "typographyAreas":AREAS,"colorRoles":COLORS,"minFontSize":10,"maxFontSize":40})
}

pub fn dispatch(store: &Store, root: &std::path::Path, request: &Value) -> Option<Value> {
    let id = request.get("id")?.clone();
    let method = request.get("method").and_then(Value::as_str).unwrap_or("");
    let result: Result<Value, String> = match method {
        "initialize" => Ok(
            json!({"protocolVersion":"2024-11-05","capabilities":{"tools":{}},"serverInfo":{"name":"trayvora","version":"0.1.0"}}),
        ),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools":[
            {"name":"get_appearance","description":"Read saved theme overrides, active theme, area IDs and whether requested changes are allowed.","inputSchema":{"type":"object","additionalProperties":false}},
            {"name":"transcribe_audio","description":"Transcribe a local audio file or inline base64 audio up to 25 MB. Requires audio MCP permission, the saved OpenAI key and OpenAI transcription.","inputSchema":{"type":"object","properties":{
                "path":{"type":"string","minLength":1,"description":"An absolute local audio file path."},
                "audioBase64":{"type":"string","minLength":1,"maxLength":MAX_BASE64_BYTES},
                "format":{"type":"string","enum":TRANSCRIPTION_FORMATS},
                "language":{"type":"string","pattern":"^[a-z]{2}$"},
                "prompt":{"type":"string","maxLength":16000}
            },"oneOf":[
                {"required":["path"],"not":{"anyOf":[{"required":["audioBase64"]},{"required":["format"]}]}},
                {"required":["audioBase64","format"],"not":{"required":["path"]}}
            ],"additionalProperties":false}},
            {"name":"synthesize_speech","description":"Return MP3 or WAV audio for text using the saved OpenAI key and selected voice. Requires audio MCP permission and OpenAI playback.","inputSchema":{"type":"object","required":["text"],"properties":{"text":{"type":"string","minLength":1,"maxLength":4096},"format":{"type":"string","enum":["mp3","wav"],"default":"mp3"}},"additionalProperties":false}},
            {"name":"set_appearance","description":"Patch requested appearance fields. Null removes an override and restores inheritance. Requires Allow appearance changes from MCP in Trayvora.","inputSchema":{"type":"object","required":["theme"],"properties":{"theme":{"enum":["dark","light"]},"activate":{"type":"boolean"},"plainReplies":{"type":"boolean"},"colors":{"type":"object"},"typography":{"type":"object"}},"additionalProperties":false}}
        ]})),
        "tools/call" => {
            let params = &request["params"];
            let call = match params["name"].as_str() {
                Some("get_appearance") => store.load_settings().map(|s| appearance_schema(&s)),
                Some("set_appearance") => patch(store, root, &params["arguments"]),
                _ => Err("Unknown tool".into()),
            };
            Ok(match call {
                Ok(value) => {
                    json!({"content":[{"type":"text","text":value.to_string()}],"structuredContent":value})
                }
                Err(error) => json!({"isError":true,"content":[{"type":"text","text":error}]}),
            })
        }
        _ => Err("Method not found".into()),
    };
    Some(match result {
        Ok(result) => json!({"jsonrpc":"2.0","id":id,"result":result}),
        Err(message) => json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":message}}),
    })
}

const SETTINGS_LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

pub fn update_settings(
    root: &std::path::Path,
    edit: impl FnOnce(Value) -> Result<Value, String>,
) -> Result<Value, String> {
    let lock_path = root.join("settings-write.lock");
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(|error| error.to_string())?;
    // The app and `--mcp` processes take turns: each reads, edits and saves the latest settings
    // while holding the lock, so neither overwrites the other's change.
    let deadline = std::time::Instant::now() + SETTINGS_LOCK_WAIT;
    loop {
        match lock.try_lock() {
            Ok(()) => break,
            Err(fs::TryLockError::WouldBlock) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Err(error) => return Err(format!("Could not lock settings: {error}")),
        }
    }
    let store = Store::new(root.to_path_buf())?;
    let settings = edit(store.load_settings()?)?;
    store.save_settings(&settings)?;
    Ok(settings)
}

fn patch(_store: &Store, root: &std::path::Path, args: &Value) -> Result<Value, String> {
    update_settings(root, |settings| {
        if settings["allowAppearanceMcp"].as_bool() != Some(true) {
            return Err("Enable Allow appearance changes from MCP in Trayvora Settings.".into());
        }
        edit_appearance(settings, args)
    })
    .map(|settings| appearance_schema(&settings))
}

/// Native settings are a direct user action. Remote MCP writes retain their own consent gate.
pub(crate) fn patch_from_ui(root: &std::path::Path, args: &Value) -> Result<Value, String> {
    update_settings(root, |settings| edit_appearance(settings, args))
}

pub(crate) fn edit_appearance(mut settings: Value, args: &Value) -> Result<Value, String> {
    let object = args.as_object().ok_or("Expected appearance patch object")?;
    if object.keys().any(|k| {
        !["theme", "activate", "plainReplies", "colors", "typography"].contains(&k.as_str())
    }) {
        return Err("Unknown appearance field".into());
    }
    let theme = args["theme"]
        .as_str()
        .filter(|v| ["dark", "light"].contains(v))
        .ok_or("Choose dark or light")?;
    if args.get("activate").is_some_and(|v| !v.is_boolean()) {
        return Err("activate must be boolean".into());
    }
    if let Some(value) = args.get("plainReplies") {
        settings["plainReplies"] = json!(value.as_bool().ok_or("plainReplies must be boolean")?);
    }
    if !settings["appearance"].is_object() {
        settings["appearance"] = json!({});
    }
    if !settings["appearance"][theme].is_object() {
        settings["appearance"][theme] = json!({});
    }
    if let Some(colors) = args.get("colors") {
        for (key, value) in colors.as_object().ok_or("colors must be an object")? {
            if !COLORS.contains(&key.as_str())
                || (!value.is_null() && !value.as_str().is_some_and(valid_color))
            {
                return Err("Unknown color role or invalid #RRGGBB color".into());
            }
            let target = &mut settings["appearance"][theme]["colors"];
            if !target.is_object() {
                *target = json!({});
            }
            if value.is_null() {
                target.as_object_mut().unwrap().remove(key);
            } else {
                target[key] = value.clone();
            }
        }
    }
    if let Some(typography) = args.get("typography") {
        for (area, fields) in typography
            .as_object()
            .ok_or("typography must be an object")?
        {
            if !AREAS.contains(&area.as_str()) {
                return Err("Unknown typography area".into());
            }
            for (field, value) in fields
                .as_object()
                .ok_or("Typography area must be an object")?
            {
                let valid = value.is_null()
                    || match field.as_str() {
                        "font" => value.as_str().is_some_and(|s| {
                            !s.trim().is_empty()
                                && s.len() <= 100
                                && !s.contains(['/', '\\', ':'])
                                && !s.chars().any(char::is_control)
                        }),
                        "size" => value.as_f64().is_some_and(|n| (10.0..=40.0).contains(&n)),
                        "color" => value.as_str().is_some_and(valid_color),
                        _ => false,
                    };
                if !valid || !["font", "size", "color"].contains(&field.as_str()) {
                    return Err("Invalid typography field".into());
                }
                let target = &mut settings["appearance"][theme]["typography"];
                if !target.is_object() {
                    *target = json!({});
                }
                if !target[area].is_object() {
                    target[area] = json!({});
                }
                if value.is_null() {
                    target[area].as_object_mut().unwrap().remove(field);
                } else {
                    target[area][field] = value.clone();
                }
            }
        }
    }
    if args["activate"].as_bool() == Some(true) {
        settings["theme"] = json!(theme);
    }
    Ok(settings)
}

fn valid_color(s: &str) -> bool {
    s.len() == 7 && s.starts_with('#') && s[1..].bytes().all(|b| b.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn permission_and_independent_field_reset() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().into()).unwrap();
        let args = json!({"theme":"dark","typography":{"agent-replies":{"color":"#AABBCC"}}});
        assert!(patch(&store, dir.path(), &args).is_err());
        store
            .save_settings(&json!({"theme":"dark","allowAppearanceMcp":true,"other":"preserved"}))
            .unwrap();
        patch(&store, dir.path(), &args).unwrap();
        let settings = store.load_settings().unwrap();
        assert_eq!(settings["other"], "preserved");
        assert!(
            settings["appearance"]["dark"]["typography"]["agent-replies"]
                .get("font")
                .is_none()
        );
        patch(
            &store,
            dir.path(),
            &json!({"theme":"dark","typography":{"agent-replies":{"color":null}}}),
        )
        .unwrap();
        assert!(
            store.load_settings().unwrap()["appearance"]["dark"]["typography"]["agent-replies"]
                .get("color")
                .is_none()
        );
    }

    #[test]
    fn concurrent_settings_edits_are_not_lost() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_owned();
        // Two writers stand in for the app and a `--mcp` process editing different fields.
        let writers: Vec<_> = ["app", "mcp"]
            .into_iter()
            .map(|name| {
                let root = root.clone();
                std::thread::spawn(move || {
                    for index in 0..40 {
                        update_settings(&root, |mut settings| {
                            let key = format!("{name}{index}");
                            settings[key.as_str()] = json!(index);
                            Ok(settings)
                        })
                        .unwrap();
                    }
                })
            })
            .collect();
        for writer in writers {
            writer.join().unwrap();
        }
        let settings = Store::new(root).unwrap().load_settings().unwrap();
        for name in ["app", "mcp"] {
            for index in 0..40 {
                assert_eq!(settings[format!("{name}{index}").as_str()], json!(index));
            }
        }
    }
}

#[cfg(test)]
mod audio_tests {
    use super::*;

    #[tokio::test]
    async fn audio_requires_separate_opt_in_before_loading_a_key() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::new(root.path().to_owned()).unwrap();
        store
            .save_settings(&json!({"allowAppearanceMcp":true}))
            .unwrap();
        let (_sender, mut receiver) = tokio::sync::watch::channel(false);
        let error = audio_call(
            root.path(),
            json!({"name":"synthesize_speech","arguments":{"text":"test"}}),
            &mut receiver,
        )
        .await
        .unwrap_err();
        assert!(error.contains("Allow audio requests"));
    }

    #[tokio::test]
    async fn missing_key_stops_inline_audio_before_staging() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::new(root.path().to_owned()).unwrap();
        store
            .save_settings(&json!({"allowAudioMcp":true,"transcriptionBackend":"openai"}))
            .unwrap();
        let (_sender, mut receiver) = watch::channel(false);
        let error = audio_call(
            root.path(),
            json!({"name":"transcribe_audio","arguments":{"audioBase64":"private-audio-data","format":"mp3"}}),
            &mut receiver,
        ).await.unwrap_err();
        assert!(error.contains("API key"));
        assert!(!error.contains("private-audio-data"));
        assert!(fs::read_dir(root.path()).unwrap().all(|entry| !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".mcp-audio-")));
    }

    #[test]
    fn tools_list_exposes_audio_schemas() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::new(root.path().to_owned()).unwrap();
        let response =
            dispatch(&store, root.path(), &json!({"id":1,"method":"tools/list"})).unwrap();
        let tools = response["result"]["tools"].as_array().unwrap();
        let transcription = tools
            .iter()
            .find(|tool| tool["name"] == "transcribe_audio")
            .unwrap();
        assert_eq!(
            transcription["inputSchema"]["oneOf"][1]["required"],
            json!(["audioBase64", "format"])
        );
        assert_eq!(
            transcription["inputSchema"]["properties"]["audioBase64"]["maxLength"],
            MAX_BASE64_BYTES
        );
        let speech = tools
            .iter()
            .find(|tool| tool["name"] == "synthesize_speech")
            .unwrap();
        assert_eq!(
            speech["inputSchema"]["properties"]["format"]["default"],
            "mp3"
        );
    }

    #[test]
    fn typed_transcription_arguments_reject_conflicts_and_wrong_types() {
        for invalid in [
            json!({"path":"chosen.wav","audioBase64":"QQ==","format":"wav"}),
            json!({"path":"chosen.wav","format":"wav"}),
            json!({"audioBase64":"QQ=="}),
            json!({"audioBase64":"QQ==","format":"zip"}),
            json!({"audioBase64":"QQ==","format":"wav","path":null}),
            json!({"audioBase64":"QQ==","format":"wav","language":42}),
            json!({"audioBase64":"QQ==","format":"wav","language":"EN"}),
            json!({"audioBase64":"QQ==","format":"wav","unsupported":"argument"}),
        ] {
            assert!(serde_json::from_value::<TranscriptionArgs>(invalid)
                .ok()
                .and_then(|request| request.validate().ok())
                .is_none());
        }
    }

    #[test]
    fn inline_and_file_audio_are_staged_in_the_selected_root_and_cleaned_up() {
        let selected = tempfile::tempdir().unwrap();
        let (_sender, stop) = watch::channel(false);
        let audio = b"audio fixture";
        let encoded = STANDARD.encode(audio);
        let request: TranscriptionArgs =
            serde_json::from_value(json!({"audioBase64":encoded,"format":"wav","language":"en"}))
                .unwrap();
        let (inline, format, language, _) = request.validate().unwrap();
        assert_eq!(language.as_deref(), Some("en"));
        let staged = stage_audio(selected.path(), inline, format, &stop).unwrap();
        let staged_folder = staged.path.parent().unwrap().to_path_buf();
        assert!(staged
            .path
            .starts_with(selected.path().canonicalize().unwrap()));
        assert_eq!(fs::read(&staged.path).unwrap(), audio);
        drop(staged);
        assert!(!staged_folder.exists());

        let source = selected.path().join("original.MP3");
        fs::write(&source, audio).unwrap();
        let request: TranscriptionArgs = serde_json::from_value(json!({"path":source})).unwrap();
        let (input, format, _, _) = request.validate().unwrap();
        let staged = stage_audio(selected.path(), input, format, &stop).unwrap();
        assert_eq!(staged.path.extension().unwrap(), "mp3");
        assert_eq!(fs::read(&staged.path).unwrap(), audio);
        assert!(source.is_file());
    }

    #[test]
    fn rejects_invalid_base64_cancelled_and_oversized_audio_without_leaving_files() {
        let root = tempfile::tempdir().unwrap();
        let (sender, stop) = watch::channel(false);
        assert!(stage_audio(
            root.path(),
            AudioInput::Inline("abcd private data".into()),
            "wav",
            &stop
        )
        .is_err());
        let oversized = AudioInput::Inline("AAAA".repeat(MAX_BASE64_BYTES / 4));
        assert!(stage_audio(root.path(), oversized, "wav", &stop).is_err());
        sender.send_replace(true);
        assert!(stage_audio(root.path(), AudioInput::Inline("QQ==".into()), "wav", &stop).is_err());
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
    }

    #[test]
    fn input_frame_exception_and_speech_format_are_explicit() {
        let request = |name, arguments| json!({"id":1,"method":"tools/call","params":{"name":name,"arguments":arguments}});
        assert!(inline_transcription(&request(
            "transcribe_audio",
            json!({"audioBase64":"QQ==","format":"wav"})
        )));
        assert!(!inline_transcription(&request(
            "transcribe_audio",
            json!({"path":"file.wav"})
        )));
        assert!(!inline_transcription(&request(
            "synthesize_speech",
            json!({"audioBase64":"QQ=="})
        )));
        let parse = |args| {
            serde_json::from_value::<SpeechArgs>(args)
                .unwrap()
                .format()
                .unwrap()
        };
        assert_eq!(parse(json!({"text":"test"})), SpeechFormat::Mp3);
        assert_eq!(
            parse(json!({"text":"test","format":"wav"})),
            SpeechFormat::Wav
        );
    }
}

#[cfg(test)]
mod native_appearance_tests {
    use super::*;

    #[test]
    fn native_patch_does_not_require_remote_permission_and_mcp_reads_same_value() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(directory.path().to_owned()).unwrap();
        store.save_settings(&json!({"theme":"dark","allowAppearanceMcp":false,"other":"keep","appearance":{"light":{"colors":{"text":"#112233"}}}})).unwrap();
        let saved=patch_from_ui(directory.path(),&json!({"theme":"dark","activate":true,"typography":{"agent-replies":{"color":"#AABBCC"}}})).unwrap();
        assert_eq!(saved["other"], "keep");
        assert_eq!(saved["allowAppearanceMcp"], false);
        assert!(saved["appearance"]["dark"]["typography"]["agent-replies"]
            .get("font")
            .is_none());
        assert_eq!(saved["appearance"]["light"]["colors"]["text"], "#112233");
        let response=dispatch(&store,directory.path(),&json!({"id":1,"method":"tools/call","params":{"name":"get_appearance","arguments":{}}})).unwrap();
        assert_eq!(
            response["result"]["structuredContent"]["appearance"],
            saved["appearance"]
        );
        assert_eq!(response["result"]["structuredContent"]["minFontSize"], 10);
        assert_eq!(response["result"]["structuredContent"]["maxFontSize"], 40);
        assert!(patch(
            &store,
            directory.path(),
            &json!({"theme":"dark","colors":{"accent":"#101010"}})
        )
        .is_err());
    }

    #[test]
    fn native_and_remote_patches_share_validation_and_atomic_failure() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(directory.path().to_owned()).unwrap();
        store
            .save_settings(&json!({"theme":"dark","allowAppearanceMcp":true}))
            .unwrap();
        patch_from_ui(directory.path(),&json!({"theme":"light","typography":{"buttons":{"font":"Segoe UI","size":18,"color":"#123456"}}})).unwrap();
        let before = store.load_settings().unwrap();
        for invalid in [
            json!({"theme":"light","colors":{"accent":"#12345Z"},"typography":{"buttons":{"font":"Georgia"}}}),
            json!({"theme":"light","typography":{"buttons":{"font":"Bad\rFont"}}}),
            json!({"theme":"light","typography":{"buttons":{"font":"Bad\tFont"}}}),
            json!({"theme":"light","typography":{"buttons":{"size":41}}}),
        ] {
            assert!(patch_from_ui(directory.path(), &invalid).is_err());
            assert!(patch(&store, directory.path(), &invalid).is_err());
            assert_eq!(store.load_settings().unwrap(), before);
        }
        let reset = patch_from_ui(
            directory.path(),
            &json!({"theme":"light","typography":{"buttons":{"color":null}}}),
        )
        .unwrap();
        let buttons = &reset["appearance"]["light"]["typography"]["buttons"];
        assert_eq!(buttons["font"], "Segoe UI");
        assert_eq!(buttons["size"], 18);
        assert!(buttons.get("color").is_none());
    }
}

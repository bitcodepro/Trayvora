//! Makes chats that Trayvora creates visible in the desktop apps, as Trayvora Classic does
//! (`DesktopRegistration.cs`).
//!
//! * Codex Desktop lists a chat without a project only if its id is in `projectless-thread-ids` of
//!   `.codex-global-state.json` in the Codex profile. Codex Desktop rewrites that file while it runs,
//!   so the id is added only while Codex Desktop is closed; until then it waits in
//!   `codex-pending-chats.json` in the Trayvora data folder (see `codex_registry`).
//! * Claude Desktop's Code tab lists one `local_<id>.json` per session in
//!   `%LOCALAPPDATA%\Claude-Data\<profile>\claude-code-sessions\<account>\<org>`. The record for a
//!   chat Trayvora started is copied from the newest existing one, so it has every field Claude
//!   Desktop expects.
//!
//! Only ids and records are added, never removed. Every other value in those files is kept in its
//! original order. Nothing is created when the target app's folder or file is missing. Failures go
//! to the error log and never fail a delivery.
use serde::{
    de::{self, MapAccess, SeqAccess, Visitor},
    ser::{SerializeMap, SerializeSeq},
    Deserialize, Deserializer, Serialize, Serializer,
};
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
    time::SystemTime,
};

/// A JSON value that keeps object members in file order, so files of other apps are rewritten
/// with only the intended change. Duplicate member names are refused.
#[derive(Clone, Debug, PartialEq)]
enum Json {
    Null,
    Bool(bool),
    Number(serde_json::Number),
    String(String),
    Array(Vec<Json>),
    Object(Vec<(String, Json)>),
}

impl Json {
    fn parse(bytes: &[u8]) -> Result<Self, String> {
        let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
        serde_json::from_slice(bytes).map_err(|error| error.to_string())
    }

    fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Object(members) => members
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value),
            _ => None,
        }
    }

    fn get_mut(&mut self, key: &str) -> Option<&mut Json> {
        match self {
            Json::Object(members) => members
                .iter_mut()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value),
            _ => None,
        }
    }

    /// Replaces a member in place, or appends it.
    fn set(&mut self, key: &str, value: Json) {
        if let Json::Object(members) = self {
            match members.iter_mut().find(|(name, _)| name == key) {
                Some((_, slot)) => *slot = value,
                None => members.push((key.to_owned(), value)),
            }
        }
    }

    fn remove(&mut self, key: &str) {
        if let Json::Object(members) = self {
            members.retain(|(name, _)| name != key);
        }
    }

    fn string(text: &str) -> Json {
        Json::String(text.to_owned())
    }

    fn compact(&self) -> Result<Vec<u8>, String> {
        serde_json::to_vec(self).map_err(|error| error.to_string())
    }
}

impl Serialize for Json {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Json::Null => serializer.serialize_unit(),
            Json::Bool(value) => serializer.serialize_bool(*value),
            Json::Number(value) => value.serialize(serializer),
            Json::String(value) => serializer.serialize_str(value),
            Json::Array(items) => {
                let mut seq = serializer.serialize_seq(Some(items.len()))?;
                for item in items {
                    seq.serialize_element(item)?;
                }
                seq.end()
            }
            Json::Object(members) => {
                let mut map = serializer.serialize_map(Some(members.len()))?;
                for (name, value) in members {
                    map.serialize_entry(name, value)?;
                }
                map.end()
            }
        }
    }
}

impl<'de> Deserialize<'de> for Json {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct JsonVisitor;
        impl<'de> Visitor<'de> for JsonVisitor {
            type Value = Json;
            fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
                formatter.write_str("a JSON value")
            }
            fn visit_unit<E>(self) -> Result<Json, E> {
                Ok(Json::Null)
            }
            fn visit_none<E>(self) -> Result<Json, E> {
                Ok(Json::Null)
            }
            fn visit_bool<E>(self, value: bool) -> Result<Json, E> {
                Ok(Json::Bool(value))
            }
            fn visit_i64<E>(self, value: i64) -> Result<Json, E> {
                Ok(Json::Number(value.into()))
            }
            fn visit_u64<E>(self, value: u64) -> Result<Json, E> {
                Ok(Json::Number(value.into()))
            }
            fn visit_f64<E: de::Error>(self, value: f64) -> Result<Json, E> {
                serde_json::Number::from_f64(value)
                    .map(Json::Number)
                    .ok_or_else(|| E::custom("invalid number"))
            }
            fn visit_str<E>(self, value: &str) -> Result<Json, E> {
                Ok(Json::string(value))
            }
            fn visit_string<E>(self, value: String) -> Result<Json, E> {
                Ok(Json::String(value))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Json, A::Error> {
                let mut items = Vec::new();
                while let Some(item) = seq.next_element()? {
                    items.push(item);
                }
                Ok(Json::Array(items))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Json, A::Error> {
                let mut members: Vec<(String, Json)> = Vec::new();
                let mut names = HashSet::new();
                while let Some((name, value)) = map.next_entry::<String, Json>()? {
                    if !names.insert(name.clone()) {
                        return Err(de::Error::custom(format!("duplicate member \"{name}\"")));
                    }
                    members.push((name, value));
                }
                Ok(Json::Object(members))
            }
        }
        deserializer.deserialize_any(JsonVisitor)
    }
}

fn io(error: std::io::Error) -> String {
    error.to_string()
}

// ---------------------------------------------------------------------------------------------
// Codex Desktop
// ---------------------------------------------------------------------------------------------

const PROJECTLESS: &str = "projectless-thread-ids";
const CODEX_PLACE: &str = "Codex Desktop chat list";

pub(crate) fn codex_state_file(profile: &Path) -> PathBuf {
    profile.join(".codex-global-state.json")
}

/// True when Desktop is running or the process list cannot prove it is closed.
#[cfg(windows)]
pub(crate) fn codex_desktop_running() -> bool {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
                TH32CS_SNAPPROCESS,
            },
            Threading::{
                OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
            },
        },
    };

    /// None when the path cannot be read, as for an elevated process.
    fn image(pid: u32) -> Option<String> {
        unsafe {
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if process.is_null() {
                return None;
            }
            let mut text = vec![0u16; 32768];
            let mut len = text.len() as u32;
            let ok = QueryFullProcessImageNameW(process, 0, text.as_mut_ptr(), &mut len);
            CloseHandle(process);
            (ok != 0).then(|| String::from_utf16_lossy(&text[..len as usize]))
        }
    }

    use windows_sys::Win32::Foundation::{GetLastError, ERROR_NO_MORE_FILES};
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE || snapshot.is_null() {
        return true;
    }
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut first = true;
    let running = desktop_may_be_running(|| {
        let ok = unsafe {
            if first {
                Process32FirstW(snapshot, &mut entry)
            } else {
                Process32NextW(snapshot, &mut entry)
            }
        };
        if ok == 0 {
            // Only a normal end after at least one process proves absence.
            return if !first && unsafe { GetLastError() } == ERROR_NO_MORE_FILES {
                Ok(None)
            } else {
                Err(())
            };
        }
        first = false;
        let length = entry
            .szExeFile
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(entry.szExeFile.len());
        let name = String::from_utf16_lossy(&entry.szExeFile[..length]);
        Ok(Some(is_codex_desktop(&name, || image(entry.th32ProcessID))))
    });
    unsafe { CloseHandle(snapshot) };
    running
}

#[cfg(any(windows, test))]
fn desktop_may_be_running(mut next: impl FnMut() -> Result<Option<bool>, ()>) -> bool {
    loop {
        match next() {
            Ok(Some(true)) | Err(()) => return true,
            Ok(Some(false)) => continue,
            Ok(None) => return false,
        }
    }
}

#[cfg(not(windows))]
pub(crate) fn codex_desktop_running() -> bool {
    false
}

/// The Desktop app is `Codex.exe` (the CLI is lower-case `codex.exe`) from the `OpenAI.Codex`
/// package. A process whose path cannot be read counts as running.
#[cfg_attr(not(windows), allow(dead_code))]
fn is_codex_desktop(exe_name: &str, path: impl FnOnce() -> Option<String>) -> bool {
    let stem = match exe_name
        .len()
        .checked_sub(4)
        .and_then(|at| Some((at, exe_name.get(at..)?)))
    {
        Some((at, extension)) if extension.eq_ignore_ascii_case(".exe") => &exe_name[..at],
        _ => exe_name,
    };
    if stem != "Codex" {
        return false;
    }
    match path() {
        Some(path) => path.to_lowercase().contains(r"\openai.codex"),
        None => true,
    }
}

/// Lists `thread_id` among Codex Desktop's chats now, or as soon as Codex Desktop is closed.
/// Returns true if listed, false if deferred, and an error if the queue is unavailable.
/// The waiting list is shared with chats imported from Trayvora Classic (`codex_registry`).
pub(crate) fn register_codex_chat(
    profile: &Path,
    data_root: &Path,
    thread_id: &str,
    running: impl Fn() -> bool,
) -> Result<bool, String> {
    crate::codex_registry::import(data_root, profile, &[thread_id.to_owned()])?;
    crate::codex_registry::apply_pending(data_root, running)
}
/// Adds ids to the projectless list, keeping every other value in the file as it is. False when
/// the file is missing or cannot be updated; the error, if any, goes to the error log.
pub(crate) fn add_to_codex_state_if_closed(
    file: &Path,
    ids: &[String],
    log_root: &Path,
    running: &dyn Fn() -> bool,
) -> bool {
    let Ok(metadata) = fs::symlink_metadata(file) else {
        return false;
    };
    if !metadata.is_file()
        || crate::legacy_catalog::reparse(&metadata)
        || metadata.len() > STATE_LIMIT
    {
        return false;
    }
    match try_add_to_codex_state(file, ids, running) {
        Ok(added) => added,
        Err(error) => {
            crate::error_log::write(log_root, CODEX_PLACE, None, &error);
            false
        }
    }
}

/// Ok(false) when the state is valid JSON but not an object.
fn try_add_to_codex_state(
    file: &Path,
    ids: &[String],
    running: &dyn Fn() -> bool,
) -> Result<bool, String> {
    let original = state_bytes(&fs::File::open(file).map_err(io)?)?;
    let mut root = Json::parse(&original)?;
    if !matches!(root, Json::Object(_)) {
        return Ok(false);
    }
    if !matches!(root.get(PROJECTLESS), Some(Json::Array(_))) {
        root.set(PROJECTLESS, Json::Array(Vec::new()));
    }
    let Some(Json::Array(list)) = root.get_mut(PROJECTLESS) else {
        unreachable!("the projectless list was just ensured");
    };
    let mut known = HashSet::new();
    for item in list.iter() {
        match item {
            Json::String(id) => {
                known.insert(id.clone());
            }
            Json::Null => {}
            _ => {
                return Err(format!(
                    "\"{PROJECTLESS}\" holds a value that is not a string."
                ))
            }
        }
    }
    let mut changed = false;
    for id in ids {
        if known.insert(id.clone()) {
            list.push(Json::string(id));
            changed = true;
        }
    }
    if !changed {
        let target = crate::exclusive_file::open(file).map_err(io)?;
        return Ok(state_bytes(&target)? == original && !running());
    }
    let replacement = root.compact()?;
    if replacement.len() as u64 > STATE_LIMIT {
        return Err("The updated Codex Desktop state exceeds the size limit.".into());
    }
    commit_state(file, &original, &replacement, running)
}

const STATE_LIMIT: u64 = 32 * 1024 * 1024;

fn state_bytes(file: &fs::File) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let metadata = file.metadata().map_err(io)?;
    if !metadata.is_file()
        || crate::legacy_catalog::reparse(&metadata)
        || metadata.len() > STATE_LIMIT
    {
        return Err("Codex Desktop state is not a regular file within the size limit.".into());
    }
    let mut data = Vec::new();
    file.take(STATE_LIMIT + 1)
        .read_to_end(&mut data)
        .map_err(io)?;
    if data.len() as u64 > STATE_LIMIT {
        return Err("Codex Desktop state grew during registration.".into());
    }
    Ok(data)
}

/// Never unlock and then rename a stale snapshot over a newer Desktop save.
/// Keep a synced preimage for crash recovery and restore it on an I/O failure.
fn commit_state(
    path: &Path,
    original: &[u8],
    replacement: &[u8],
    running: &dyn Fn() -> bool,
) -> Result<bool, String> {
    use std::io::Write;
    let mut recovery = tempfile::Builder::new()
        .prefix(".codex-global-state.json.trayvora-recovery-")
        .tempfile_in(path.parent().ok_or("Missing Codex profile directory.")?)
        .map_err(io)?;
    recovery.write_all(original).map_err(io)?;
    recovery.as_file().sync_all().map_err(io)?;

    let mut target = crate::exclusive_file::open(path).map_err(io)?;
    if state_bytes(&target)? != original || running() {
        return Ok(false);
    }
    let backup = suffixed(path, ".trayvora-backup");
    // On the first change the permanent backup doubles as the recovery image.
    let recovery = match recovery.persist_noclobber(&backup) {
        Ok(_) => None,
        Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => Some(error.file),
        Err(error) => return Err(io(error.error)),
    };
    if let Err(error) = crate::exclusive_file::write_image(&mut target, replacement) {
        if crate::exclusive_file::write_image(&mut target, original).is_err() {
            if let Some(recovery) = recovery {
                let _ = recovery.keep();
            }
            return Err("Cannot restore Codex Desktop state. Check the Trayvora recovery file or first backup in the profile.".into());
        }
        return Err(io(error));
    }
    Ok(true)
}

fn suffixed(file: &Path, suffix: &str) -> PathBuf {
    let mut name = file.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

// ---------------------------------------------------------------------------------------------
// Claude Desktop
// ---------------------------------------------------------------------------------------------

const CLAUDE_PLACE: &str = "Claude Desktop Code tab";
static CLAUDE_REGISTERED: Mutex<Option<HashSet<uuid::Uuid>>> = Mutex::new(None);
/// Values in a copied record that describe the template's own turns.
const TEMPLATE_TURN_KEYS: [&str; 8] = [
    "postTurnSummary",
    "postTurnSummaryFor",
    "lastAssistantUuid",
    "latestUserFrameAt",
    "titleTurn",
    "promptAppendSnapshot",
    "toolSurfaceSnapshot",
    "spawnSeed",
];

/// `%LOCALAPPDATA%`, where Claude Desktop keeps `Claude-Data`.
pub(crate) fn local_app_data() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

fn modified(path: &Path) -> SystemTime {
    fs::metadata(path)
        .and_then(|metadata| metadata.modified())
        .unwrap_or(SystemTime::UNIX_EPOCH)
}

fn directories(folder: &Path) -> Result<Vec<PathBuf>, String> {
    let mut found = Vec::new();
    for entry in fs::read_dir(folder).map_err(io)? {
        let entry = entry.map_err(io)?;
        if entry.file_type().map_err(io)?.is_dir() {
            found.push(entry.path());
        }
    }
    Ok(found)
}

fn has_records(folder: &Path) -> Result<bool, String> {
    for entry in fs::read_dir(folder).map_err(io)? {
        let entry = entry.map_err(io)?;
        let lower = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if lower.starts_with("local_")
            && lower.ends_with(".json")
            && entry.file_type().map_err(io)?.is_file()
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The Claude account a Claude Code profile is signed in to, from `<profile>\.claude.json`
/// (Trayvora runs Claude Code with `CLAUDE_CONFIG_DIR` set to the profile, so that is where it
/// keeps its account). None for an API-key or gateway sign-in, which has no Claude account.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ClaudeAccount {
    account: uuid::Uuid,
    organization: Option<uuid::Uuid>,
}

const CLAUDE_CONFIG_LIMIT: u64 = 64 * 1024 * 1024;

fn claude_account(profile: &Path) -> Result<Option<ClaudeAccount>, String> {
    let file = profile.join(".claude.json");
    let Ok(metadata) = fs::metadata(&file) else {
        return Ok(None);
    };
    if !metadata.is_file() || metadata.len() > CLAUDE_CONFIG_LIMIT {
        return Ok(None);
    }
    let bytes = fs::read(&file).map_err(io)?;
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
    let config: serde_json::Value = serde_json::from_slice(bytes)
        .map_err(|error| format!("The Claude Code profile settings are not valid JSON: {error}"))?;
    let id = |key: &str| {
        config
            .pointer(&format!("/oauthAccount/{key}"))
            .and_then(serde_json::Value::as_str)
            .and_then(|text| uuid::Uuid::parse_str(text).ok())
            .filter(|id| !id.is_nil())
    };
    Ok(id("accountUuid").map(|account| ClaudeAccount {
        account,
        organization: id("organizationUuid"),
    }))
}

fn same_id(folder: &Path, id: uuid::Uuid) -> bool {
    folder
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| uuid::Uuid::parse_str(name).ok())
        == Some(id)
}

/// Claude Desktop keeps session folders as `<profile>\claude-code-sessions\<account>\<org>`. A
/// record is added only to the folder of the account and organization the chat's Claude Code
/// profile is signed in to, and only when exactly one such folder holds sessions. Writing into
/// another account's or organization's folder would show the chat and its project path there,
/// so a profile that does not name a valid organization is never matched to any folder.
enum SessionFolder {
    None,
    One(PathBuf),
    Several(usize),
}

fn claude_session_folder(
    data: &Path,
    account: uuid::Uuid,
    organization: uuid::Uuid,
) -> Result<SessionFolder, String> {
    let mut folders = Vec::new();
    for profile in directories(data)? {
        let sessions = profile.join("claude-code-sessions");
        if !sessions.is_dir() {
            continue;
        }
        for account_folder in directories(&sessions)? {
            if !same_id(&account_folder, account) {
                continue;
            }
            for folder in directories(&account_folder)? {
                if same_id(&folder, organization) && has_records(&folder)? {
                    folders.push(folder);
                }
            }
        }
    }
    Ok(match folders.len() {
        0 => SessionFolder::None,
        1 => SessionFolder::One(folders.remove(0)),
        count => SessionFolder::Several(count),
    })
}

/// Reasons that stay the same for the whole run are logged once.
static CLAUDE_SKIP_LOGGED: Mutex<Option<HashSet<String>>> = Mutex::new(None);
const CLAUDE_SKIPPED: &str = "Not added to Claude Desktop";

/// Adds the Claude Code chat `chat_id` that runs in `workspace` under the Claude Code profile
/// `claude_profile` to Claude Desktop's Code tab unless it is already listed. Returns true if it is
/// listed. Nothing is created without a session folder of the same Claude account and an existing
/// record to copy.
pub(crate) fn register_claude_chat(
    chat_id: uuid::Uuid,
    workspace: &str,
    claude_profile: &Path,
    local_app_data: &Path,
    log_root: &Path,
) -> bool {
    let mut registered = CLAUDE_REGISTERED
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    let registered = registered.get_or_insert_with(HashSet::new);
    if registered.contains(&chat_id) {
        return true;
    }
    match try_register_claude_chat(chat_id, workspace, claude_profile, local_app_data) {
        Ok(true) => {
            registered.insert(chat_id);
            true
        }
        Ok(false) => false,
        Err(error) => {
            let repeat = error.starts_with(CLAUDE_SKIPPED) && {
                let mut logged = CLAUDE_SKIP_LOGGED
                    .lock()
                    .unwrap_or_else(|poison| poison.into_inner());
                !logged.get_or_insert_with(HashSet::new).insert(error.clone())
            };
            if !repeat {
                crate::error_log::write(log_root, CLAUDE_PLACE, None, &error);
            }
            false
        }
    }
}

fn try_register_claude_chat(
    chat_id: uuid::Uuid,
    workspace: &str,
    claude_profile: &Path,
    local_app_data: &Path,
) -> Result<bool, String> {
    let data = local_app_data.join("Claude-Data");
    if !data.is_dir() {
        return Ok(false);
    }
    let Some(signed_in) = claude_account(claude_profile)? else {
        return Err(format!(
            "{CLAUDE_SKIPPED}: the Claude Code profile is not signed in to a Claude account, so Trayvora cannot tell which Claude Desktop account the chat belongs to."
        ));
    };
    let Some(organization) = signed_in.organization else {
        return Err(format!(
            "{CLAUDE_SKIPPED}: the Claude Code profile does not name a valid Claude organization, so Trayvora cannot tell which Claude Desktop organization the chat belongs to."
        ));
    };
    let folder = match claude_session_folder(&data, signed_in.account, organization)? {
        SessionFolder::None => return Ok(false),
        SessionFolder::One(folder) => folder,
        SessionFolder::Several(count) => {
            return Err(format!(
                "{CLAUDE_SKIPPED}: {count} Claude Desktop profiles have sessions for this Claude account, and Trayvora cannot tell which one to use."
            ))
        }
    };    let mut records = Vec::new();
    for entry in fs::read_dir(&folder).map_err(io)? {
        let entry = entry.map_err(io)?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let lower = name.to_ascii_lowercase();
        if lower.starts_with("local_")
            && lower.ends_with(".json")
            && entry.file_type().map_err(io)?.is_file()
        {
            records.push(entry.path());
        }
    }
    records.sort_by_key(|file| std::cmp::Reverse(modified(file)));
    let mut template = None;
    for file in records {
        let record = Json::parse(&fs::read(&file).map_err(io)?)?;
        if !matches!(record, Json::Object(_)) {
            continue;
        }
        match record.get("cliSessionId") {
            Some(Json::String(id)) => {
                if uuid::Uuid::parse_str(id).is_ok_and(|known| known == chat_id) {
                    return Ok(true);
                }
            }
            Some(Json::Null) | None => {}
            Some(_) => return Err("A Claude Desktop session has a non-text cliSessionId.".into()),
        }
        if template.is_none() {
            template = Some(record);
        }
    }
    let Some(template) = template else {
        return Ok(false);
    };
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|time| time.as_millis() as u64)
        .unwrap_or_default();
    let created = claude_record(&template, chat_id, workspace, None, now);
    let Some(Json::String(session_id)) = created.get("sessionId") else {
        unreachable!("the record always gets a session id");
    };
    let target = folder.join(format!("{session_id}.json"));
    let temporary = folder.join(format!("{session_id}.json.trayvora.tmp"));
    let result = fs::write(&temporary, created.compact()?)
        .and_then(|()| {
            if target.exists() {
                Err(std::io::Error::new(
                    std::io::ErrorKind::AlreadyExists,
                    "The Claude Desktop session record already exists.",
                ))
            } else {
                fs::rename(&temporary, &target)
            }
        })
        .map_err(io);
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result.map(|()| true)
}

/// A session record for a chat built from an existing one. A chat without its own title is shown
/// as `Trayvora · <workspace folder>`.
fn claude_record(
    template: &Json,
    chat_id: uuid::Uuid,
    workspace: &str,
    title: Option<&str>,
    now_ms: u64,
) -> Json {
    let mut record = template.clone();
    let name = Path::new(workspace)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "Trayvora".into());
    let stamp = Json::Number(now_ms.into());
    let session_id = format!("local_{}", uuid::Uuid::new_v4());
    record.set("sessionId", Json::String(session_id));
    record.set("cliSessionId", Json::String(chat_id.to_string()));
    record.set("cwd", Json::string(workspace));
    record.set("originCwd", Json::string(workspace));
    record.set(
        "folderPlace",
        Json::Object(vec![
            ("cwd".into(), Json::string(workspace)),
            ("realPath".into(), Json::string(workspace)),
        ]),
    );
    record.set("createdAt", stamp.clone());
    record.set("lastActivityAt", stamp.clone());
    record.set("lastFocusedAt", stamp.clone());
    record.set("lastTurnEdgeAt", stamp);
    record.set("isArchived", Json::Bool(false));
    let title = match title {
        Some(title) if !title.starts_with("New Claude chat") => title.to_owned(),
        _ => format!("Trayvora · {name}"),
    };
    record.set("title", Json::String(title));
    record.set("titleSource", Json::string("user"));
    for key in ["previousTitles", "gitAnchors", "gitAnchorsLookupOnly"]
        .into_iter()
        .chain(TEMPLATE_TURN_KEYS)
    {
        record.remove(key);
    }
    record.set("completedTurns", Json::Number(1.into()));
    record
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(prefix: &str) -> tempfile::TempDir {
        tempfile::Builder::new().prefix(prefix).tempdir().unwrap()
    }

    fn read(file: &Path) -> serde_json::Value {
        serde_json::from_slice(&fs::read(file).unwrap()).unwrap()
    }

    #[test]
    fn codex_chat_is_added_to_projectless_list_keeping_other_state() {
        let root = temp("trayvora-codexstate-");
        let file = root.path().join(".codex-global-state.json");
        let original =
            r#"{"projectless-thread-ids":["a"],"pinned-thread-ids":["p"],"x":{"y":1,"b":2.5}}"#;
        fs::write(&file, original).unwrap();
        assert!(add_to_codex_state(
            &file,
            &["b".into(), "a".into()],
            root.path()
        ));
        let json = read(&file);
        assert_eq!(
            json["projectless-thread-ids"],
            serde_json::json!(["a", "b"])
        );
        assert_eq!(json["pinned-thread-ids"], serde_json::json!(["p"]));
        assert_eq!(json["x"]["y"], 1);
        // Member order, including nested objects, is kept.
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            r#"{"projectless-thread-ids":["a","b"],"pinned-thread-ids":["p"],"x":{"y":1,"b":2.5}}"#
        );
        let backup = suffixed(&file, ".trayvora-backup");
        assert_eq!(fs::read_to_string(&backup).unwrap(), original);
        assert!(!suffixed(&file, ".trayvora.tmp").exists());
        // The first backup is never replaced.
        assert!(add_to_codex_state(&file, &["c".into()], root.path()));
        assert_eq!(fs::read_to_string(&backup).unwrap(), original);
        // Missing state means Codex Desktop is not set up in this profile: nothing is created.
        let missing = root.path().join("missing.json");
        assert!(!add_to_codex_state(&missing, &["c".into()], root.path()));
        assert!(!missing.exists());
        assert!(!crate::error_log::file(root.path()).exists());
    }

    #[test]
    fn codex_state_without_list_gets_one_and_unchanged_state_is_not_rewritten() {
        let root = temp("trayvora-codexstate-");
        let file = root.path().join(".codex-global-state.json");
        fs::write(&file, "\u{feff}{\"z\":true,\"projectless-thread-ids\":7}").unwrap();
        assert!(add_to_codex_state(&file, &["t".into()], root.path()));
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            r#"{"z":true,"projectless-thread-ids":["t"]}"#
        );
        fs::remove_file(suffixed(&file, ".trayvora-backup")).unwrap();
        assert!(add_to_codex_state(&file, &["t".into()], root.path()));
        assert!(!suffixed(&file, ".trayvora-backup").exists());
    }

    fn add_to_codex_state(file: &Path, ids: &[String], root: &Path) -> bool {
        add_to_codex_state_if_closed(file, ids, root, &|| false)
    }

    fn file_with(file: &Path, text: &str) -> PathBuf {
        fs::write(file, text).unwrap();
        file.to_path_buf()
    }

    #[test]
    fn unreadable_codex_state_is_left_alone_and_logged() {
        let root = temp("trayvora-codexstate-");
        let file = root.path().join(".codex-global-state.json");
        assert!(!add_to_codex_state(
            &file_with(&file, "[1,2]"),
            &["t".into()],
            root.path()
        ));
        assert!(!crate::error_log::file(root.path()).exists());
        for broken in [
            "{not json",
            r#"{"projectless-thread-ids":[3]}"#,
            r#"{"a":1,"a":2}"#,
        ] {
            fs::write(&file, broken).unwrap();
            assert!(
                !add_to_codex_state(&file, &["t".into()], root.path()),
                "{broken}"
            );
            assert_eq!(fs::read_to_string(&file).unwrap(), broken);
        }
        assert!(crate::error_log::file(root.path()).exists());
    }

    #[test]
    fn pending_codex_chats_wait_while_codex_desktop_runs() {
        let root = temp("trayvora-codexpending-");
        let profile = root.path().join("profile");
        let data = root.path().join("data");
        fs::create_dir_all(&profile).unwrap();
        let state = codex_state_file(&profile);
        let (old, t1, t2) = (
            uuid::Uuid::new_v4().to_string(),
            uuid::Uuid::new_v4().to_string(),
            uuid::Uuid::new_v4().to_string(),
        );
        fs::write(
            &state,
            format!(r#"{{"projectless-thread-ids":["{old}"],"other":1}}"#),
        )
        .unwrap();

        // Codex Desktop is running: the chat waits and the state is untouched.
        assert!(!register_codex_chat(&profile, &data, &t1, || true).unwrap());
        assert!(!register_codex_chat(&profile, &data, &t1, || true).unwrap());
        assert!(!register_codex_chat(&profile, &data, &t2, || true).unwrap());
        assert_eq!(
            read(&state)["projectless-thread-ids"],
            serde_json::json!([old])
        );
        assert!(!crate::codex_registry::apply_pending(&data, || true).unwrap());

        // Once it is closed, every waiting chat is added once and nothing is left waiting.
        assert!(crate::codex_registry::apply_pending(&data, || false).unwrap());
        assert_eq!(
            read(&state)["projectless-thread-ids"],
            serde_json::json!([old, t1, t2])
        );
        assert_eq!(read(&state)["other"], 1);
        // Other values keep their order in the file.
        assert!(fs::read_to_string(&state)
            .unwrap()
            .starts_with(r#"{"projectless-thread-ids""#));
        assert!(crate::codex_registry::apply_pending(&data, || true).unwrap());

        // Registering again is idempotent.
        assert!(register_codex_chat(&profile, &data, &t1, || false).unwrap());
        assert_eq!(
            read(&state)["projectless-thread-ids"],
            serde_json::json!([old, t1, t2])
        );
    }

    #[test]
    fn pending_codex_chat_waits_while_codex_desktop_is_not_set_up() {
        let root = temp("trayvora-codexpending-");
        let profile = root.path().join("profile");
        let data = root.path().join("data");
        let thread = uuid::Uuid::new_v4().to_string();
        assert!(!register_codex_chat(&profile, &data, &thread, || false).unwrap());
        assert!(!profile.exists());
        // Still waiting: applying again without Codex Desktop's state keeps it.
        assert!(!crate::codex_registry::apply_pending(&data, || false).unwrap());
        fs::create_dir_all(&profile).unwrap();
        fs::write(codex_state_file(&profile), "{}").unwrap();
        assert!(crate::codex_registry::apply_pending(&data, || false).unwrap());
        assert_eq!(
            read(&codex_state_file(&profile))["projectless-thread-ids"],
            serde_json::json!([thread])
        );
        let leftovers: Vec<_> = fs::read_dir(&data)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .filter(|name| name.to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty());
    }

    #[test]
    fn only_a_complete_process_scan_can_report_desktop_closed() {
        assert!(desktop_may_be_running(|| Err(())));
        let mut partial = [Ok(Some(false)), Err(())].into_iter();
        assert!(desktop_may_be_running(|| partial.next().unwrap()));
        let mut complete = [Ok(Some(false)), Ok(None)].into_iter();
        assert!(!desktop_may_be_running(|| complete.next().unwrap()));
        assert!(desktop_may_be_running(|| Ok(Some(true))));
    }

    #[test]
    fn stale_state_is_not_replaced_even_when_desktop_already_exited() {
        let root = temp("trayvora-codexstate-");
        let path = codex_state_file(root.path());
        let original = br#"{"a":1}"#;
        fs::write(&path, original).unwrap();
        let snapshot = fs::read(&path).unwrap();
        // Equal length, different setting. Size and timestamps do not suffice.
        fs::write(&path, br#"{"a":2}"#).unwrap();
        assert!(!commit_state(&path, &snapshot, b"{}", &|| false).unwrap());
        assert_eq!(fs::read(&path).unwrap(), br#"{"a":2}"#);
        assert!(!suffixed(&path, ".trayvora-backup").exists());
    }

    #[cfg(windows)]
    #[test]
    fn state_is_exclusively_held_during_final_process_probe() {
        let root = temp("trayvora-codexstate-");
        let path = codex_state_file(root.path());
        fs::write(&path, "{}").unwrap();
        let other = file_with(&root.path().join("new.json"), r#"{"theme":"new"}"#);
        let checked = std::cell::Cell::new(false);
        let probe = || {
            checked.set(true);
            assert!(fs::write(&path, b"changed").is_err());
            assert!(fs::rename(&other, &path).is_err());
            false
        };
        assert!(try_add_to_codex_state(&path, &["a".into()], &probe).unwrap());
        assert!(checked.get());
        assert_eq!(read(&path)[PROJECTLESS], serde_json::json!(["a"]));
        fs::rename(other, &path).unwrap();
    }

    #[test]
    fn only_the_packaged_codex_desktop_app_counts_as_running() {
        let desktop = || {
            Some(
                r"C:\Program Files\WindowsApps\OpenAI.Codex_1.0_x64__abc\app\Codex.exe".to_string(),
            )
        };
        assert!(is_codex_desktop("Codex.exe", desktop));
        assert!(is_codex_desktop("Codex.EXE", desktop));
        assert!(is_codex_desktop("Codex.exe", || None));
        assert!(!is_codex_desktop("codex.exe", desktop));
        assert!(!is_codex_desktop("Codex.exe", || Some(
            r"C:\tools\Codex.exe".into()
        )));
        assert!(!is_codex_desktop("CodexHelper.exe", desktop));
    }

    const ACCOUNT: &str = "6f1c2a7e-0b3d-4c55-9a10-1d2e3f405162";
    const ORG: &str = "0a9b8c7d-6e5f-4a3b-8c2d-1e0f9a8b7c6d";

    /// A Claude Code profile signed in to `account` (and `org`), as Trayvora runs it.
    fn cli_profile(root: &Path, name: &str, account: Option<&str>, org: &str) -> PathBuf {
        let profile = root.join(name);
        fs::create_dir_all(&profile).unwrap();
        let config = match account {
            Some(account) => serde_json::json!({
                "numStartups": 3,
                "oauthAccount": {"accountUuid": account, "organizationUuid": org}
            }),
            None => serde_json::json!({"numStartups": 3}),
        };
        fs::write(profile.join(".claude.json"), config.to_string()).unwrap();
        profile
    }

    fn signed_in(root: &Path) -> PathBuf {
        cli_profile(root, "cli", Some(ACCOUNT), ORG)
    }

    fn desktop_folder(root: &Path, desktop_profile: &str, account: &str, org: &str) -> PathBuf {
        let folder = root
            .join("Claude-Data")
            .join(desktop_profile)
            .join("claude-code-sessions")
            .join(account)
            .join(org);
        fs::create_dir_all(&folder).unwrap();
        folder
    }

    fn claude_folder(root: &Path) -> PathBuf {
        desktop_folder(root, "claude_x", ACCOUNT, ORG)
    }

    fn with_record(folder: PathBuf) -> PathBuf {
        fs::write(
            folder.join("local_old.json"),
            r#"{"sessionId":"local_old","cwd":"C:\\old"}"#,
        )
        .unwrap();
        folder
    }
    fn local_records(folder: &Path) -> Vec<PathBuf> {
        let mut files: Vec<_> = fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        files.sort();
        files
    }

    #[test]
    fn claude_desktop_record_is_copied_from_an_existing_session() {
        let root = temp("trayvora-claudedesktop-");
        let profile = signed_in(root.path());
        let folder = claude_folder(root.path());
        let old = folder.join("local_old.json");
        let old_text = format!(
            r#"{{"sessionId":"local_old","cliSessionId":"{}","cwd":"C:\\old","model":"m","postTurnSummary":{{}},"title":"Old","previousTitles":["x"],"custom":{{"keep":[1,2]}}}}"#,
            uuid::Uuid::new_v4()
        );
        fs::write(&old, &old_text).unwrap();
        let chat = uuid::Uuid::new_v4();
        let workspace = r"D:\CodexData\workspaces\2026-11-16\new-chat";
        assert!(register_claude_chat(chat, workspace, &profile, root.path(), root.path()));
        assert!(register_claude_chat(chat, workspace, &profile, root.path(), root.path()));
        let files = local_records(&folder);
        assert_eq!(files.len(), 2, "{files:?}");
        assert_eq!(fs::read_to_string(&old).unwrap(), old_text);
        let created_file = files.iter().find(|file| **file != old).unwrap();
        let created = read(created_file);
        assert_eq!(created["cliSessionId"], chat.to_string());
        assert_eq!(created["cwd"], workspace);
        assert_eq!(created["originCwd"], workspace);
        assert_eq!(
            created["folderPlace"],
            serde_json::json!({"cwd": workspace, "realPath": workspace})
        );
        assert_eq!(created["model"], "m");
        assert_eq!(created["custom"], serde_json::json!({"keep": [1, 2]}));
        assert!(created.get("postTurnSummary").is_none());
        assert!(created.get("previousTitles").is_none());
        assert_eq!(created["title"], "Trayvora · new-chat");
        assert_eq!(created["titleSource"], "user");
        assert_eq!(created["isArchived"], false);
        assert_eq!(created["completedTurns"], 1);
        assert!(created["createdAt"].as_u64().unwrap() > 0);
        let session_id = created["sessionId"].as_str().unwrap();
        assert!(session_id.starts_with("local_"));
        assert_eq!(
            created_file.file_name().unwrap().to_string_lossy(),
            format!("{session_id}.json")
        );
        // Template members keep their order; new ones are appended.
        let text = fs::read_to_string(created_file).unwrap();
        assert!(text.starts_with(r#"{"sessionId":"local_"#), "{text}");
        assert!(text.find("\"model\"").unwrap() < text.find("\"custom\"").unwrap());
    }

    #[test]
    fn claude_chat_already_listed_after_a_restart_is_not_added_again() {
        let root = temp("trayvora-claudedesktop-");
        let profile = signed_in(root.path());
        let folder = claude_folder(root.path());
        let chat = uuid::Uuid::new_v4();
        fs::write(
            folder.join("local_known.json"),
            format!(
                r#"{{"sessionId":"local_known","cliSessionId":"{}"}}"#,
                chat.simple()
            ),
        )
        .unwrap();
        assert!(register_claude_chat(chat, r"C:\work", &profile, root.path(), root.path()));
        assert_eq!(local_records(&folder).len(), 1);
    }

    #[test]
    fn claude_registration_is_skipped_without_claude_desktop_sessions() {
        let root = temp("trayvora-claudedesktop-");
        let profile = signed_in(root.path());
        let chat = uuid::Uuid::new_v4();
        // No Claude-Data folder at all.
        assert!(!register_claude_chat(chat, r"C:\work", &profile, root.path(), root.path()));
        assert!(!root.path().join("Claude-Data").exists());
        // A session folder without a record to copy.
        let folder = claude_folder(root.path());
        fs::write(folder.join("other.json"), "{}").unwrap();
        assert!(!register_claude_chat(chat, r"C:\work", &profile, root.path(), root.path()));
        assert_eq!(local_records(&folder).len(), 1);
        assert!(!crate::error_log::file(root.path()).exists());
        // An unreadable record is logged and nothing is written.
        fs::write(folder.join("local_bad.json"), "{broken").unwrap();
        assert!(!register_claude_chat(chat, r"C:\work", &profile, root.path(), root.path()));
        assert_eq!(local_records(&folder).len(), 2);
        assert!(crate::error_log::file(root.path()).exists());
    }

    #[test]
    fn claude_chat_goes_only_to_the_folder_of_the_signed_in_account() {
        let root = temp("trayvora-claudedesktop-");
        let profile = signed_in(root.path());
        let other_account = "11111111-2222-4333-8444-555555555555";
        let other_org = "99999999-8888-4777-8666-555555555555";
        // The newest folders belong to another account and to another organization of this
        // account; only the matching account and organization may be used.
        let mine = with_record(desktop_folder(root.path(), "claude_a", ACCOUNT, ORG));
        let theirs = with_record(desktop_folder(root.path(), "claude_b", other_account, ORG));
        let other_org = with_record(desktop_folder(root.path(), "claude_a", ACCOUNT, other_org));
        let chat = uuid::Uuid::new_v4();
        assert!(register_claude_chat(chat, r"C:\work", &profile, root.path(), root.path()));
        assert_eq!(local_records(&mine).len(), 2);
        assert_eq!(local_records(&theirs).len(), 1);
        assert_eq!(local_records(&other_org).len(), 1);

        // Signed in to an account Claude Desktop has no sessions for: nothing is written.
        let stranger = cli_profile(
            root.path(),
            "stranger",
            Some("abababab-abab-4bab-8bab-abababababab"),
            ORG,
        );
        let next = uuid::Uuid::new_v4();
        assert!(!register_claude_chat(next, r"C:\work", &stranger, root.path(), root.path()));
        assert_eq!(local_records(&mine).len(), 2);
        assert_eq!(local_records(&theirs).len(), 1);
    }

    #[test]
    fn claude_registration_is_skipped_without_a_claude_account_or_when_ambiguous() {
        let root = temp("trayvora-claudedesktop-");
        let only = with_record(desktop_folder(root.path(), "claude_a", ACCOUNT, ORG));
        let chat = uuid::Uuid::new_v4();
        // An API-key profile has no Claude account, even with a single Desktop folder.
        let api_key = cli_profile(root.path(), "api-key", None, ORG);
        assert!(!register_claude_chat(chat, r"C:\work", &api_key, root.path(), root.path()));
        assert!(!register_claude_chat(chat, r"C:\work", &api_key, root.path(), root.path()));
        assert_eq!(local_records(&only).len(), 1);
        let log = fs::read_to_string(crate::error_log::file(root.path())).unwrap();
        assert_eq!(
            log.lines()
                .filter(|line| line.contains("not signed in to a Claude account"))
                .count(),
            1,
            "{log}"
        );

        // The same account in two Claude Desktop profiles: not told which, so skipped.
        let second = with_record(desktop_folder(root.path(), "claude_b", ACCOUNT, ORG));
        let profile = signed_in(root.path());
        assert!(!register_claude_chat(chat, r"C:\work", &profile, root.path(), root.path()));
        assert_eq!(local_records(&only).len(), 1);
        assert_eq!(local_records(&second).len(), 1);
        let log = fs::read_to_string(crate::error_log::file(root.path())).unwrap();
        assert!(log.contains("cannot tell which one to use"), "{log}");
    }

    #[test]
    fn claude_registration_is_skipped_when_the_organization_is_unknown() {
        let root = temp("trayvora-claudedesktop-");
        // The only Desktop folder of this account belongs to another organization.
        let other_org = "99999999-8888-4777-8666-555555555555";
        let only = with_record(desktop_folder(root.path(), "claude_a", ACCOUNT, other_org));
        let chat = uuid::Uuid::new_v4();
        for (name, org) in [("no-org", ""), ("bad-org", "not-an-organization-id")] {
            let profile = cli_profile(root.path(), name, Some(ACCOUNT), org);
            assert!(!register_claude_chat(chat, r"C:\work", &profile, root.path(), root.path()));
            assert_eq!(local_records(&only).len(), 1, "{name}");
        }
        let log = fs::read_to_string(crate::error_log::file(root.path())).unwrap();
        assert_eq!(
            log.lines()
                .filter(|line| line.contains("does not name a valid Claude organization"))
                .count(),
            1,
            "{log}"
        );
    }
    #[test]
    fn claude_record_uses_the_chat_title_or_the_workspace_folder() {
        let template = Json::parse(br#"{"title":"Old","spawnSeed":1}"#).unwrap();
        let chat = uuid::Uuid::new_v4();
        let named = claude_record(&template, chat, r"C:\a\proj", Some("Fix the build"), 5);
        assert_eq!(named.get("title"), Some(&Json::string("Fix the build")));
        assert_eq!(named.get("spawnSeed"), None);
        let fresh = claude_record(
            &template,
            chat,
            r"C:\a\proj",
            Some("New Claude chat · proj"),
            5,
        );
        assert_eq!(fresh.get("title"), Some(&Json::string("Trayvora · proj")));
        let root = claude_record(&template, chat, "", None, 5);
        assert_eq!(
            root.get("title"),
            Some(&Json::string("Trayvora · Trayvora"))
        );
        assert_eq!(root.get("lastTurnEdgeAt"), Some(&Json::Number(5.into())));
    }
}

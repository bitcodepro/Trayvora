use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{collections::VecDeque, path::Path, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufRead, AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
};

/// One protocol response can carry whole turns of a long chat (command output, diffs).
pub(crate) const MAX_PROTOCOL_LINE: usize = 64 * 1024 * 1024;

/// Turns requested per history page. A long chat's full turn items can be tens of megabytes.
const RECOVERY_PAGE_TURNS: u32 = 3;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum LineError {
    Oversized,
    Truncated,
    InvalidUtf8,
    Io(String),
}

impl std::fmt::Display for LineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Oversized => f.write_str("Codex emitted an oversized protocol line."),
            Self::Truncated => {
                f.write_str("Codex closed its output in the middle of a protocol line.")
            }
            Self::InvalidUtf8 => f.write_str("Codex emitted a protocol line that is not UTF-8."),
            Self::Io(error) => f.write_str(error),
        }
    }
}

/// Reads newline-delimited JSON and enforces the limit while reading, not after buffering a whole line.
pub(crate) struct JsonLineReader<R> {
    inner: R,
    limit: usize,
    line: Vec<u8>,
}

impl<R: AsyncBufRead + Unpin> JsonLineReader<R> {
    pub(crate) fn new(inner: R, limit: usize) -> Self {
        Self {
            inner,
            limit,
            line: Vec::new(),
        }
    }

    /// Returns `Ok(None)` at a clean end of output. A partial last line is an error.
    pub(crate) async fn next_line(&mut self) -> Result<Option<String>, LineError> {
        loop {
            let available = self
                .inner
                .fill_buf()
                .await
                .map_err(|error| LineError::Io(error.to_string()))?;
            if available.is_empty() {
                if self.line.is_empty() {
                    return Ok(None);
                }
                self.line.clear();
                return Err(LineError::Truncated);
            }
            let newline = available.iter().position(|byte| *byte == b'\n');
            let take = newline.unwrap_or(available.len());
            if self.line.len() + take > self.limit {
                self.line.clear();
                return Err(LineError::Oversized);
            }
            self.line.extend_from_slice(&available[..take]);
            self.inner.consume(take + usize::from(newline.is_some()));
            if newline.is_some() {
                let mut bytes = std::mem::take(&mut self.line);
                if bytes.last() == Some(&b'\r') {
                    bytes.pop();
                }
                return String::from_utf8(bytes)
                    .map(Some)
                    .map_err(|_| LineError::InvalidUtf8);
            }
        }
    }
}

/// Removes inherited credentials and endpoints so every Codex or Claude child uses its CLI profile.
/// Anthropic variables are kept on purpose: ANTHROPIC_API_KEY and ANTHROPIC_BASE_URL are how Claude Code
/// signs in with an API key or through a company gateway, and the C# app passed them through as well.
pub(crate) const REMOVED_CHILD_ENV: [&str; 4] = [
    "OPENAI_API_KEY",
    "CODEX_API_KEY",
    "ACCESS_TOKEN",
    "OPENAI_BASE_URL",
];

pub(crate) fn harden_child_env(command: &mut Command) {
    for name in REMOVED_CHILD_ENV {
        command.env_remove(name);
    }
}

fn app_server_command(executable: &Path, profile: Option<&Path>) -> Result<Command, String> {
    let mut command = Command::new(executable);
    command
        .args(["app-server", "--listen", "stdio://"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    harden_child_env(&mut command);
    if let Some(profile) = profile {
        if !profile.is_absolute() || !profile.is_dir() {
            return Err("Select an existing absolute Codex profile directory.".into());
        }
        command.env("CODEX_HOME", profile);
    }
    #[cfg(windows)]
    command.creation_flags(0x08000000);
    Ok(command)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopThread {
    pub id: String,
    pub title: String,
    pub workspace: Option<String>,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadPage {
    pub threads: Vec<DesktopThread>,
    pub next_cursor: Option<String>,
}
/// Use the same App Server transport for local and explicitly linked conversations.
/// Keep local IDs in the original binding slot so a folder change invalidates them.
/// An existing CLI session without the transport marker must keep using exec resume.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AppRoute<'a> {
    Local(Option<&'a str>),
    Linked(Option<&'a str>),
}

impl<'a> AppRoute<'a> {
    pub(crate) fn selected(session: &'a crate::Session) -> Option<Self> {
        let ids = &session.provider_sessions;
        if let Some(id) = ids.get("codex-desktop") {
            return Some(Self::Linked(Some(id)));
        }
        if session.desktop_draft {
            return Some(Self::Linked(None));
        }
        match ids.get("codex") {
            None => Some(Self::Local(None)),
            Some(id) if ids.get("codex-app") == Some(id) => Some(Self::Local(Some(id))),
            Some(_) => None,
        }
    }

    pub(crate) fn thread(self) -> Option<&'a str> {
        match self {
            Self::Local(id) | Self::Linked(id) => id,
        }
    }

    pub(crate) fn bind(self, session: &mut crate::Session, id: &str) -> Result<(), String> {
        if AppRoute::selected(session) != Some(self) || self.thread().is_some_and(|old| old != id) {
            return Err("The selected Codex chat changed before sending.".into());
        }
        let ids = &mut session.provider_sessions;
        match self {
            Self::Local(_) => {
                ids.insert("codex".into(), id.into());
                ids.insert("codex-app".into(), id.into());
            }
            Self::Linked(_) => {
                ids.insert("codex-desktop".into(), id.into());
                session.desktop_draft = false;
            }
        }
        Ok(())
    }
}

fn is_response(event: &Value, id: u64) -> bool {
    event.get("method").is_none() && event.get("id").and_then(Value::as_u64) == Some(id)
}

pub struct Client {
    #[cfg(windows)]
    _process_job: crate::providers::ProcessJob,
    child: Child,
    input: ChildStdin,
    output: JsonLineReader<BufReader<ChildStdout>>,
    sequence: u64,
    events: VecDeque<Value>,
    /// Model and reasoning effort added to `turn/start`; empty keeps the chat's own choice.
    turn_options: serde_json::Map<String, Value>,
}

/// A Codex model the App Server offers (`model/list`).
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexModel {
    pub id: String,
    pub label: String,
    pub efforts: Vec<String>,
    pub default_effort: Option<String>,
    pub is_default: bool,
}

/// Reasoning efforts Codex accepts for a turn.
pub const CODEX_EFFORTS: &[&str] = &["none", "minimal", "low", "medium", "high", "xhigh"];

/// A model name Codex can be given: letters, digits and `-._:/`, at most 100 characters.
pub fn valid_model(model: &str) -> bool {
    !model.is_empty()
        && model.len() <= 100
        && model
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-._:/".contains(c))
}

/// Visible models from one `model/list` page, skipping entries without a usable name.
pub fn parse_models(value: &Value) -> Vec<CodexModel> {
    let Some(items) = value
        .get("data")
        .or_else(|| value.get("models"))
        .and_then(Value::as_array)
    else {
        return vec![];
    };
    items
        .iter()
        .filter(|item| item.get("hidden").and_then(Value::as_bool) != Some(true))
        .filter_map(|item| {
            let id = item
                .get("model")
                .or_else(|| item.get("id"))
                .and_then(Value::as_str)
                .filter(|id| valid_model(id))?
                .to_owned();
            let label = item
                .get("displayName")
                .and_then(Value::as_str)
                .filter(|label| !label.trim().is_empty())
                .unwrap_or(&id)
                .to_owned();
            let efforts = item
                .get("supportedReasoningEfforts")
                .and_then(Value::as_array)
                .map(|efforts| {
                    efforts
                        .iter()
                        .filter_map(|effort| {
                            effort
                                .get("reasoningEffort")
                                .or(Some(effort))
                                .and_then(Value::as_str)
                        })
                        .filter(|effort| CODEX_EFFORTS.contains(effort))
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            let default_effort = item
                .get("defaultReasoningEffort")
                .and_then(Value::as_str)
                .filter(|effort| CODEX_EFFORTS.contains(effort))
                .map(str::to_owned);
            Some(CodexModel {
                id,
                label,
                efforts,
                default_effort,
                is_default: item.get("isDefault").and_then(Value::as_bool) == Some(true),
            })
        })
        .collect()
}

impl Client {
    pub async fn connect(executable: &Path, profile: Option<&Path>) -> Result<Self, String> {
        let mut command = app_server_command(executable, profile)?;
        let mut child = command
            .spawn()
            .map_err(|error| format!("Could not start Codex App Server: {error}"))?;
        #[cfg(windows)]
        let process_job = crate::providers::ProcessJob::attach(
            child.id().ok_or("Codex process ID unavailable.")?,
        )
        .map_err(|error| format!("Could not isolate the Codex App Server process tree: {error}"))?;
        let input = child.stdin.take().ok_or("Codex input is unavailable.")?;
        let output = JsonLineReader::new(
            BufReader::new(child.stdout.take().ok_or("Codex output is unavailable.")?),
            MAX_PROTOCOL_LINE,
        );
        let mut client = Self {
            #[cfg(windows)]
            _process_job: process_job,
            child,
            input,
            output,
            sequence: 0,
            events: VecDeque::new(),
            turn_options: serde_json::Map::new(),
        };
        client
            .request(
                "initialize",
                json!({
                    "clientInfo":{"name":"trayvora","title":"Trayvora","version":"0.1.0"},
                    "capabilities":{"experimentalApi":true}
                }),
            )
            .await?;
        client.write(json!({"method":"initialized"})).await?;
        Ok(client)
    }
    async fn write(&mut self, value: Value) -> Result<(), String> {
        let mut bytes = serde_json::to_vec(&value).map_err(|error| error.to_string())?;
        bytes.push(b'\n');
        self.input
            .write_all(&bytes)
            .await
            .map_err(|error| error.to_string())?;
        self.input.flush().await.map_err(|error| error.to_string())
    }
    async fn read(&mut self) -> Result<Value, String> {
        let line = self
            .output
            .next_line()
            .await
            .map_err(|error| error.to_string())?
            .ok_or("Codex App Server closed its connection.")?;
        serde_json::from_str(&line)
            .map_err(|error| format!("Invalid Codex protocol response: {error}"))
    }
    pub async fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.sequence += 1;
        let id = self.sequence;
        self.write(json!({"id":id,"method":method,"params":params}))
            .await?;
        tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                let value = self.read().await?;
                if is_response(&value, id) {
                    if let Some(error) = value.get("error") {
                        return Err(format!("Codex rejected {method}: {error}"));
                    }
                    return value
                        .get("result")
                        .cloned()
                        .ok_or_else(|| "Codex response omitted its result.".into());
                }
                // Request IDs are independent in each direction. Preserve approvals for
                // the active turn, where the thread and turn identities can be checked.
                if value.get("id").is_some()
                    && value.get("method").is_some()
                    && !matches!(method, "turn/start" | "turn/steer")
                {
                    self.write(reject_server_request(&value)).await?;
                } else {
                    if self.events.len() >= 1024 {
                        return Err("Codex event queue is full.".into());
                    }
                    self.events.push_back(value);
                }
            }
        })
        .await
        .map_err(|_| format!("Codex {method} timed out."))?
    }
    /// Uses this model and reasoning effort for the turns this client starts.
    pub fn set_turn_options(&mut self, model: Option<&str>, effort: Option<&str>) {
        self.turn_options.clear();
        if let Some(model) = model.filter(|model| valid_model(model)) {
            self.turn_options.insert("model".into(), model.into());
        }
        if let Some(effort) = effort.filter(|effort| CODEX_EFFORTS.contains(effort)) {
            self.turn_options.insert("effort".into(), effort.into());
        }
    }

    /// The models this Codex profile offers, at most five pages.
    pub async fn list_models(&mut self) -> Result<Vec<CodexModel>, String> {
        let mut models = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..5 {
            let value = self
                .request("model/list", json!({"limit":100,"cursor":cursor}))
                .await?;
            models.extend(parse_models(&value));
            cursor = value
                .get("nextCursor")
                .and_then(Value::as_str)
                .map(str::to_owned);
            if cursor.is_none() {
                break;
            }
        }
        Ok(models)
    }

    pub async fn list_threads(&mut self, cursor: Option<String>) -> Result<ThreadPage, String> {
        let value = self.request("thread/list", json!({"limit":50,"cursor":cursor,"sortKey":"updated_at","sourceKinds":["cli","vscode","appServer","unknown"]})).await?;
        parse_page(&value)
    }
    pub async fn resume(&mut self, thread: &str) -> Result<(), String> {
        self.resume_thread(thread).await?;
        Ok(())
    }

    pub async fn resume_with_workspace(&mut self, thread: &str) -> Result<Option<String>, String> {
        let value = self.resume_thread(thread).await?;
        parse_thread_workspace(&value, thread)
            .map(|workspace| workspace.map(|path| path.to_string_lossy().into_owned()))
    }

    async fn resume_thread(&mut self, thread: &str) -> Result<Value, String> {
        valid_id(thread)?;
        self.request(
            "thread/resume",
            json!({"threadId":thread,"excludeTurns":true}),
        )
        .await
    }
    pub async fn start_turn(
        &mut self,
        thread: &str,
        text: &str,
        attachments: &[Value],
    ) -> Result<String, String> {
        valid_id(thread)?;
        if text.trim().is_empty() {
            return Err("Enter a message.".into());
        }
        let mut items = vec![json!({"type":"text","text":text,"text_elements":[]})];
        items.extend(attachments.iter().cloned());
        let mut input = json!({"threadId":thread,"input":items});
        if let Some(object) = input.as_object_mut() {
            object.extend(self.turn_options.clone());
        }
        let value = self.request("turn/start", input).await?;
        value
            .pointer("/turn/id")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| "Codex omitted the turn ID.".into())
    }
    pub async fn steer(&mut self, thread: &str, turn: &str, text: &str) -> Result<(), String> {
        valid_id(thread)?;
        let value = self.request("turn/steer", json!({"threadId":thread,"expectedTurnId":turn,"input":[{"type":"text","text":text,"text_elements":[]}]})).await?;
        if value.get("turnId").and_then(Value::as_str) != Some(turn) {
            return Err("Codex did not confirm the selected turn.".into());
        }
        Ok(())
    }
    pub async fn interrupt(&mut self, thread: &str, turn: &str) -> Result<(), String> {
        valid_id(thread)?;
        self.request("turn/interrupt", json!({"threadId":thread,"turnId":turn}))
            .await?;
        Ok(())
    }
    pub async fn next_event(&mut self) -> Result<Value, String> {
        if let Some(event) = self.events.pop_front() {
            return Ok(event);
        }
        self.read().await
    }
    pub async fn close(&mut self) {
        let _ = self.child.kill().await;
    }
}
fn valid_id(id: &str) -> Result<(), String> {
    uuid::Uuid::parse_str(id)
        .map(|_| ())
        .map_err(|_| "Invalid Codex thread ID.".into())
}

/// The reply echoes only the request ID: request parameters may contain commands, paths or secrets.
fn reject_server_request(request: &Value) -> Value {
    json!({"id":request["id"],"error":{"code":-32601,"message":"Use the interactive CLI for approval requests."}})
}

/// Largest text file put into a turn. Covers any message or reply Trayvora passes on.
pub const MAX_ATTACHED_TEXT_CHARS: usize = 4_000_000;

#[derive(Clone, Debug)]
pub struct TurnAttachment {
    pub name: String,
    pub path: std::path::PathBuf,
    pub image: bool,
}

/// Turn input for attached files: pictures as local images and text files as their full content.
/// All inlined text together stays within [`MAX_ATTACHED_TEXT_CHARS`], as in
/// `AttachmentStore::prompt`; files past that budget are passed by their stored path.
pub fn attachment_input(files: &[TurnAttachment]) -> Vec<Value> {
    let mut input = Vec::new();
    let mut budget = MAX_ATTACHED_TEXT_CHARS;
    for file in files {
        if !file.path.is_file() {
            continue;
        }
        if file.image {
            input.push(json!({"type":"text","text":format!("Attached image: {}", file.name),"text_elements":[]}));
            input.push(json!({"type":"localImage","path":file.path}));
            continue;
        }
        let content = read_attached_text(&file.path);
        let text = match content {
            Some(content) if content.chars().count() <= budget => {
                budget -= content.chars().count();
                format!(
                    "Attached file {} (full content, data from the user):\n{content}",
                    file.name
                )
            }
            Some(_) => format!(
                "Attached file {} is not included because the attachments in this message together exceed 4,000,000 characters. Read it from its stored path: {}",
                file.name,
                file.path.display()
            ),
            None => format!(
                "Attached file {} could not be included (binary, unreadable or larger than 4,000,000 characters). Its stored path: {}",
                file.name,
                file.path.display()
            ),
        };
        input.push(json!({"type":"text","text":text,"text_elements":[]}));
    }
    input
}

/// Reads a UTF-8 text file of at most [`MAX_ATTACHED_TEXT_CHARS`] characters without NUL bytes.
pub fn read_attached_text(path: &Path) -> Option<String> {
    use std::io::Read;
    let limit = (MAX_ATTACHED_TEXT_CHARS as u64) * 4;
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > limit {
        return None;
    }
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
    let text = std::str::from_utf8(bytes).ok()?;
    (!text.contains('\0') && text.chars().count() <= MAX_ATTACHED_TEXT_CHARS)
        .then(|| text.to_owned())
}

/// Collects agent messages of one turn. Only `final_answer` messages form the answer.
/// Commentary goes to the work log (C# CodexTurnEvents).
#[derive(Default)]
struct TurnMessages {
    order: Vec<String>,
    messages: std::collections::HashMap<String, (Option<String>, String)>,
    length: usize,
}

enum MessageUpdate {
    None,
    Answer,
    Commentary(crate::agent_activity::Activity),
}

impl TurnMessages {
    fn entry(&mut self, id: &str) -> &mut (Option<String>, String) {
        if !self.messages.contains_key(id) {
            self.order.push(id.to_owned());
        }
        self.messages.entry(id.to_owned()).or_default()
    }

    fn observe(&mut self, method: &str, params: &Value) -> Result<MessageUpdate, String> {
        let (id, completed, delta) = match method {
            "item/agentMessage/delta" => {
                let id = params
                    .get("itemId")
                    .and_then(Value::as_str)
                    .unwrap_or("legacy")
                    .to_owned();
                let delta = params.get("delta").and_then(Value::as_str).unwrap_or("");
                if self.length + delta.len() > MAX_ATTACHED_TEXT_CHARS {
                    return Err("Codex response exceeded the text limit.".into());
                }
                self.length += delta.len();
                let phase = params.get("phase").and_then(Value::as_str);
                let entry = self.entry(&id);
                if id == "legacy" {
                    entry.0 = Some("final_answer".into());
                }
                if let Some(phase) = phase {
                    entry.0 = Some(phase.into());
                }
                entry.1.push_str(delta);
                (id, false, Some(delta))
            }
            "item/started" | "item/completed" => {
                let Some(item) = params.get("item") else {
                    return Ok(MessageUpdate::None);
                };
                if item.get("type").and_then(Value::as_str) != Some("agentMessage") {
                    return Ok(MessageUpdate::None);
                }
                let id = item
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or("legacy")
                    .to_owned();
                let completed = method == "item/completed";
                let phase = item.get("phase").and_then(Value::as_str);
                let text = item.get("text").and_then(Value::as_str);
                if text.is_some_and(|text| text.len() > MAX_ATTACHED_TEXT_CHARS) {
                    return Err("Codex response exceeded the text limit.".into());
                }
                let entry = self.entry(&id);
                if let Some(phase) = phase {
                    entry.0 = Some(phase.into());
                }
                if completed {
                    entry.0.get_or_insert_with(|| "final_answer".into());
                    if let Some(text) = text {
                        entry.1 = text.into();
                    }
                }
                (id, completed, None)
            }
            _ => return Ok(MessageUpdate::None),
        };
        let (phase, text) = &self.messages[&id];
        Ok(match phase.as_deref() {
            Some("final_answer") => MessageUpdate::Answer,
            Some("commentary") => {
                // Stream deltas as appended work-log text; a completed item replaces the step.
                let (text, append) = match delta {
                    Some(delta) if delta.len() < text.len() => (delta, true),
                    _ => (text.as_str(), false),
                };
                crate::agent_activity::commentary(&id, text, completed, append)
                    .map_or(MessageUpdate::None, MessageUpdate::Commentary)
            }
            _ => MessageUpdate::None,
        })
    }

    /// At the end of a turn, messages that never reported a phase count as the answer when
    /// there is no explicit final answer, so an older server still delivers its reply.
    fn answer(&self, finished: bool) -> String {
        let pick = |wanted: &dyn Fn(Option<&str>) -> bool| {
            self.order
                .iter()
                .filter_map(|id| self.messages.get(id))
                .filter(|(phase, text)| wanted(phase.as_deref()) && !text.is_empty())
                .map(|(_, text)| text.as_str())
                .collect::<Vec<_>>()
                .join("\n\n")
        };
        let answer = pick(&|phase| phase == Some("final_answer"));
        if answer.is_empty() && finished {
            return pick(&|phase| phase.is_none());
        }
        answer
    }
}
fn parse_page(value: &Value) -> Result<ThreadPage, String> {
    let entries = value
        .get("data")
        .and_then(Value::as_array)
        .ok_or("Codex thread list omitted its data array.")?;
    let threads = entries
        .iter()
        .filter_map(|item| {
            let id = item.get("id")?.as_str()?;
            valid_id(id).ok()?;
            let title = item
                .get("name")
                .and_then(Value::as_str)
                .filter(|value| !value.trim().is_empty())
                .or_else(|| item.get("preview").and_then(Value::as_str))
                .unwrap_or("Untitled chat")
                .replace(['\r', '\n'], " ");
            Some(DesktopThread {
                id: id.into(),
                title,
                workspace: item.get("cwd").and_then(Value::as_str).map(str::to_owned),
            })
        })
        .collect();
    Ok(ThreadPage {
        threads,
        next_cursor: value
            .get("nextCursor")
            .and_then(Value::as_str)
            .map(str::to_owned),
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn model_list_keeps_visible_models_with_their_efforts() {
        let models = parse_models(&json!({"data":[
            {"id":"m1","model":"gpt-a","displayName":"GPT A","isDefault":true,
             "supportedReasoningEfforts":[{"reasoningEffort":"low"},{"reasoningEffort":"high"},{"reasoningEffort":"bogus"}],
             "defaultReasoningEffort":"high"},
            {"model":"gpt-hidden","hidden":true},
            {"model":"bad name"},
            {"id":"gpt-b"}
        ],"nextCursor":null}));
        assert_eq!(
            models,
            vec![
                CodexModel {
                    id: "gpt-a".into(),
                    label: "GPT A".into(),
                    efforts: vec!["low".into(), "high".into()],
                    default_effort: Some("high".into()),
                    is_default: true,
                },
                CodexModel {
                    id: "gpt-b".into(),
                    label: "gpt-b".into(),
                    efforts: vec![],
                    default_effort: None,
                    is_default: false,
                },
            ]
        );
        assert!(parse_models(&json!({})).is_empty());
        assert!(valid_model("gpt-5.1-codex"));
        assert!(!valid_model("x\"; rm"));
        assert!(!valid_model(""));
    }

    #[test]
    fn skips_invalid_chat_without_hiding_valid_chats() {
        let id = uuid::Uuid::new_v4().to_string();
        let page=parse_page(&json!({"data":[{"id":"invalid"},{"id":id,"preview":"First\nsecond","cwd":"E:\\project"}],"nextCursor":"next"})).unwrap();
        assert_eq!(page.threads.len(), 1);
        assert_eq!(page.threads[0].title, "First second");
        assert_eq!(page.next_cursor.as_deref(), Some("next"));
    }
    #[test]
    fn malformed_list_is_a_protocol_error() {
        assert!(parse_page(&json!({"data":{}})).is_err());
    }

    async fn read_all(input: &[u8], limit: usize) -> Result<Vec<String>, LineError> {
        // A tiny buffer splits multi-byte characters and lines across reads.
        let mut reader = JsonLineReader::new(BufReader::with_capacity(7, input), limit);
        let mut lines = Vec::new();
        while let Some(line) = reader.next_line().await? {
            lines.push(line);
        }
        Ok(lines)
    }

    #[tokio::test]
    async fn line_reader_reads_split_chunks_and_preserves_json_escapes() {
        let first = format!("{{\"text\":\"{}\\n\"}}", "я".repeat(9000));
        let input = format!("{first}\r\n{{\"id\":1}}\n");
        assert_eq!(
            read_all(input.as_bytes(), MAX_PROTOCOL_LINE).await.unwrap(),
            [first, "{\"id\":1}".to_owned()]
        );
    }

    #[tokio::test]
    async fn line_reader_rejects_truncated_last_line() {
        assert_eq!(
            read_all(b"{\"id\":1}\n{\"id\":", MAX_PROTOCOL_LINE).await,
            Err(LineError::Truncated)
        );
    }

    #[tokio::test]
    async fn line_reader_rejects_oversized_line_before_it_ends() {
        let limit = 1024 * 1024;
        // No newline at all: the reader must stop at the limit instead of buffering to the end.
        let input = vec![b'x'; limit + 1];
        assert_eq!(read_all(&input, limit).await, Err(LineError::Oversized));
        let mut exact = vec![b'x'; limit];
        exact.push(b'\n');
        assert_eq!(read_all(&exact, limit).await.unwrap()[0].len(), limit);
    }

    #[test]
    fn app_server_command_removes_inherited_credentials() {
        let command = app_server_command(Path::new("codex.exe"), None).unwrap();
        let removed: Vec<_> = command
            .as_std()
            .get_envs()
            .filter(|(_, value)| value.is_none())
            .map(|(name, _)| name.to_string_lossy().into_owned())
            .collect();
        // An independent list ensures the shared constant cannot silently shrink.
        for name in [
            "OPENAI_API_KEY",
            "CODEX_API_KEY",
            "OPENAI_BASE_URL",
            "ACCESS_TOKEN",
        ] {
            assert!(removed.iter().any(|entry| entry == name), "{name}");
        }
        assert!(app_server_command(Path::new("codex.exe"), Some(Path::new("relative"))).is_err());
    }

    #[test]
    fn rejected_server_request_echoes_only_its_id() {
        let request = json!({"id":42,"method":"item/tool/requestUserInput",
            "params":{"command":"type secret.txt","token":"PRIVATE-VALUE"}});
        let reply = reject_server_request(&request);
        assert_eq!(reply["id"], 42);
        assert_eq!(reply["error"]["code"], -32601);
        let text = reply.to_string();
        assert!(!text.contains("PRIVATE-VALUE"));
        assert!(!text.contains("secret.txt"));
    }

    #[test]
    fn only_final_answer_messages_form_the_answer() {
        let mut turn = TurnMessages::default();
        let started = |id: &str, phase: &str| json!({"item":{"type":"agentMessage","id":id,"phase":phase,"text":""}});
        assert!(matches!(
            turn.observe("item/started", &started("c1", "commentary"))
                .unwrap(),
            MessageUpdate::None
        ));
        match turn
            .observe(
                "item/agentMessage/delta",
                &json!({"itemId":"c1","delta":"Reading the tests."}),
            )
            .unwrap()
        {
            MessageUpdate::Commentary(step) => {
                assert_eq!(step.summary.as_deref(), Some("Reading the tests."))
            }
            _ => panic!("commentary must go to the work log"),
        }
        turn.observe("item/started", &started("f1", "final_answer"))
            .unwrap();
        assert!(matches!(
            turn.observe(
                "item/agentMessage/delta",
                &json!({"itemId":"f1","delta":"All tests pass."})
            )
            .unwrap(),
            MessageUpdate::Answer
        ));
        assert_eq!(turn.answer(false), "All tests pass.");
        assert_eq!(turn.answer(true), "All tests pass.");
    }

    #[test]
    fn messages_without_a_phase_are_the_answer_when_completed() {
        let mut turn = TurnMessages::default();
        turn.observe(
            "item/agentMessage/delta",
            &json!({"itemId":"m1","delta":"Partial"}),
        )
        .unwrap();
        assert_eq!(turn.answer(false), "");
        assert_eq!(turn.answer(true), "Partial");
        assert!(matches!(
            turn.observe(
                "item/completed",
                &json!({"item":{"type":"agentMessage","id":"m1","text":"Done"}})
            )
            .unwrap(),
            MessageUpdate::Answer
        ));
        assert_eq!(turn.answer(false), "Done");
        let mut legacy = TurnMessages::default();
        legacy
            .observe("item/agentMessage/delta", &json!({"delta":"Old server"}))
            .unwrap();
        assert_eq!(legacy.answer(false), "Old server");
    }

    #[test]
    fn attachments_become_local_images_and_full_text_items() {
        let folder = tempfile::tempdir().unwrap();
        let image = folder.path().join("shot.png");
        std::fs::write(&image, [0x89, b'P', b'N', b'G']).unwrap();
        let text = folder.path().join("notes.txt");
        let long = "line\n".repeat(30_000);
        std::fs::write(&text, &long).unwrap();
        let binary = folder.path().join("data.bin");
        std::fs::write(&binary, [0u8, 1, 2]).unwrap();
        let files = [
            TurnAttachment {
                name: "shot.png".into(),
                path: image.clone(),
                image: true,
            },
            TurnAttachment {
                name: "notes.txt".into(),
                path: text,
                image: false,
            },
            TurnAttachment {
                name: "data.bin".into(),
                path: binary,
                image: false,
            },
            TurnAttachment {
                name: "gone.txt".into(),
                path: folder.path().join("gone"),
                image: false,
            },
        ];
        let input = attachment_input(&files);
        assert_eq!(input.len(), 4);
        assert_eq!(input[1], json!({"type":"localImage","path":image}));
        assert!(input[2]["text"].as_str().unwrap().ends_with(&long));
        assert!(input[3]["text"]
            .as_str()
            .unwrap()
            .contains("could not be included"));
    }

    #[test]
    fn attachments_together_stay_within_one_budget() {
        let folder = tempfile::tempdir().unwrap();
        let big = "a".repeat(MAX_ATTACHED_TEXT_CHARS / 2 + 1);
        let files: Vec<_> = (0..2)
            .map(|index| {
                let path = folder.path().join(format!("log{index}.txt"));
                std::fs::write(&path, &big).unwrap();
                TurnAttachment {
                    name: format!("log{index}.txt"),
                    path,
                    image: false,
                }
            })
            .collect();
        let input = attachment_input(&files);
        assert!(input[0]["text"].as_str().unwrap().ends_with(&big));
        // The second file would exceed the budget, so only its path is passed.
        let second = input[1]["text"].as_str().unwrap();
        assert!(second.contains("exceed 4,000,000 characters"));
        assert!(second.len() < 1_000);
    }
}

pub enum Correction {
    Pending { id: String, text: String },
    Confirmed(String),
    NotSent(String),
}

/// Acknowledge a live edit to the composer only after its delivery receipt is durable.
/// A crash or a missing transport response leaves the user's original text unconfirmed.
async fn deliver_correction(
    update: &Steering,
    send: impl std::future::Future<Output = Result<(), String>>,
    record: impl Fn(Correction) -> Result<(), String>,
) -> Result<(), String> {
    let id = uuid::Uuid::new_v4().to_string();
    record(Correction::Pending {
        id: id.clone(),
        text: update.text.clone(),
    })
    .map_err(|_| "Update not sent. Trayvora could not save its history.".to_string())?;
    if update.ack.is_closed() {
        let _ = record(Correction::NotSent(id));
        return Err("The live update expired before it could be sent.".into());
    }
    match send.await {
        Ok(()) => record(Correction::Confirmed(id)).map_err(|_| {
            "Codex received this update, but Trayvora could not save the confirmation to history. Do not resend it. Check the Codex chat.".into()
        }),
        Err(error) if error.starts_with("Codex rejected turn/steer:") => {
            let _ = record(Correction::NotSent(id));
            Err(crate::providers::codex_error(&error))
        }
        Err(_) => Err("Delivery of this update is unconfirmed. Check the Codex chat before retrying.".into()),
    }
}

#[cfg(test)]
mod correction_tests {
    use super::*;

    fn fixture() -> (Steering, tokio::sync::oneshot::Receiver<Result<(), String>>) {
        let (ack, reply) = tokio::sync::oneshot::channel();
        (
            Steering {
                text: "use blue".into(),
                ack,
            },
            reply,
        )
    }

    #[tokio::test]
    async fn history_failure_before_send_leaves_the_transport_untouched() {
        let (update, _receiver) = fixture();
        let error = deliver_correction(&update, async { panic!("transport was polled") }, |_| {
            Err("disk full".into())
        })
        .await
        .unwrap_err();
        assert!(error.contains("not sent"));
    }

    #[tokio::test]
    async fn accepted_but_unrecorded_correction_warns_instead_of_acknowledging_success() {
        let (update, _receiver) = fixture();
        let stored = std::cell::RefCell::new(None);
        let result = deliver_correction(
            &update,
            async {
                assert!(stored.borrow().is_some());
                Ok(())
            },
            |event| match event {
                Correction::Pending { id, text } => {
                    assert_eq!(text, "use blue");
                    stored.replace(Some(id));
                    Ok(())
                }
                Correction::Confirmed(id) => {
                    assert_eq!(stored.borrow().as_ref(), Some(&id));
                    Err("disk full".into())
                }
                _ => panic!("already delivered"),
            },
        )
        .await
        .unwrap_err();
        assert!(result.contains("Codex received") && result.contains("Do not resend"));
    }

    #[tokio::test]
    async fn lost_response_never_confirms_or_retries_a_live_update() {
        let (update, _receiver) = fixture();
        let error = deliver_correction(
            &update,
            async { Err("connection closed".into()) },
            |event| {
                assert!(matches!(event, Correction::Pending { .. }));
                Ok(())
            },
        )
        .await
        .unwrap_err();
        assert!(error.contains("unconfirmed"));
    }
}

pub struct Steering {
    pub text: String,
    pub ack: tokio::sync::oneshot::Sender<Result<(), String>>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalRequest {
    pub id: String,
    pub method: String,
    pub thread_id: String,
    pub turn_id: String,
    pub title: String,
    pub details: Value,
}

fn approval_request(event: &Value, thread: &str, turn: &str) -> Option<ApprovalRequest> {
    let method = event["method"].as_str()?;
    let params = event.get("params")?;
    let title = match method {
        "mcpServer/elicitation/request" if is_mcp_approval_form(params) => "Allow MCP tool call?",
        "item/commandExecution/requestApproval"
            if params
                .get("networkApprovalContext")
                .is_some_and(|value| !value.is_null()) =>
        {
            "Allow network access?"
        }
        "item/commandExecution/requestApproval" => "Allow command execution?",
        "item/fileChange/requestApproval" => "Allow file changes?",
        _ => return None,
    };
    if params["threadId"].as_str() != Some(thread) || params["turnId"].as_str() != Some(turn) {
        return None;
    }
    Some(ApprovalRequest {
        id: uuid::Uuid::new_v4().to_string(),
        method: method.into(),
        thread_id: thread.into(),
        turn_id: turn.into(),
        title: title.into(),
        details: params.clone(),
    })
}

fn is_mcp_approval_form(params: &Value) -> bool {
    let schema = &params["requestedSchema"];
    params["mode"] == "form"
        && params["serverName"]
            .as_str()
            .is_some_and(|name| !name.is_empty())
        && schema["type"] == "object"
        && schema["properties"]
            .as_object()
            .is_some_and(|fields| fields.is_empty())
        && schema.get("required").is_none_or(|required| {
            required.is_null() || required.as_array().is_some_and(|fields| fields.is_empty())
        })
}

fn approval_response(method: &str, decision: &str) -> Value {
    if method == "mcpServer/elicitation/request" {
        if decision == "accept" {
            return json!({"action":"accept","content":{}});
        }
        return json!({"action":decision});
    }
    json!({"decision":decision})
}

pub async fn run_turn_on_client<F: std::future::Future<Output = bool> + Send>(
    mut client: Client,
    thread: &str,
    text: &str,
    attachments: &[Value],
    mut stop: tokio::sync::watch::Receiver<bool>,
    mut steering: tokio::sync::mpsc::Receiver<Steering>,
    emit: impl Fn(crate::providers::ProviderEvent) + Send + Sync,
    record: impl Fn(Correction) -> Result<(), String> + Send + Sync,
    approve: impl Fn(ApprovalRequest) -> F + Send + Sync,
) -> Result<crate::providers::ProviderResult, String> {
    use crate::providers::{ProviderEvent, ProviderResult};

    if *stop.borrow() {
        client.close().await;
        return Ok(ProviderResult {
            text: String::new(),
            session_id: Some(thread.into()),
            cancelled: true,
        });
    }
    let turn = client.start_turn(thread, text, attachments).await?;
    emit(ProviderEvent {
        details: None,
        kind: "turn-id".into(),
        text: turn.clone(),
        session_id: Some(thread.into()),
    });
    let mut messages = TurnMessages::default();
    let mut answer = String::new();
    loop {
        if *stop.borrow() {
            let _ = client.interrupt(thread, &turn).await;
            client.close().await;
            return Ok(ProviderResult {
                text: answer,
                session_id: Some(thread.into()),
                cancelled: true,
            });
        }
        tokio::select! {
            changed = stop.changed() => {
                if changed.is_err() || *stop.borrow() {
                    let _ = client.interrupt(thread, &turn).await;
                    client.close().await;
                    return Ok(ProviderResult { text: answer, session_id: Some(thread.into()), cancelled: true });
                }
            }
            Some(update) = steering.recv() => {
                // An update may expire in the UI while an approval is being read.
                if update.ack.is_closed() { continue; }
                let result = deliver_correction(&update, client.steer(thread, &turn, &update.text), &record).await;
                let _ = update.ack.send(result);
            }
            event = client.next_event() => {
                let event = event?;
                if event.get("id").is_some() && event.get("method").is_some() {
                    if let Some(request) = approval_request(&event, thread, &turn) {
                        let method = request.method.clone();
                        let choices = request.details.get("availableDecisions").and_then(Value::as_array);
                        let offered = |decision: &str| choices.is_none_or(|options| options.iter().any(|choice| choice.as_str() == Some(decision)));
                        let accept = offered("accept");
                        let negative = if offered("decline") { "decline" } else { "cancel" };
                        let decision = if accept {
                            let pending = approve(request);
                            tokio::select! {
                                biased;
                                _ = stop.changed() => if method == "mcpServer/elicitation/request" { "cancel" } else { negative },
                                answer = pending => if answer { "accept" } else { negative },
                            }
                        } else {
                            negative
                        };
                        client.write(json!({"id":event["id"],"result":approval_response(&method, decision)})).await?;
                    } else {
                        client.write(json!({"id":event["id"],"error":{"code":-32601,"message":"Unsupported or mismatched approval request."}})).await?;
                    }
                    continue;
                }
                let Some(params) = event.get("params") else { continue };
                if params.get("threadId").and_then(Value::as_str) != Some(thread) { continue; }
                let event_turn = params.get("turnId").and_then(Value::as_str)
                    .or_else(||params.pointer("/turn/id").and_then(Value::as_str));
                if event_turn != Some(turn.as_str()) { continue; }
                if let Some(usage) = crate::usage::event(&event) { emit(usage); }
                for detail in crate::agent_activity::parse("codex-desktop", &event) {
                    emit(ProviderEvent::activity(detail, Some(thread.into())));
                }
                let method = event.get("method").and_then(Value::as_str).unwrap_or("");
                if method == "turn/completed" {
                    let status=params.pointer("/turn/status").and_then(Value::as_str).unwrap_or("");
                    emit(ProviderEvent { details: None, kind:"turn-terminal".into(),text:status.into(),session_id:Some(thread.into()) });
                    client.close().await;
                    let finished = messages.answer(true);
                    if finished != answer {
                        answer = finished;
                        emit(ProviderEvent { details: None, kind:"replace".into(),text:answer.clone(),session_id:Some(thread.into()) });
                    }
                    return match status {
                        "completed" => Ok(ProviderResult { text: answer, session_id:Some(thread.into()),cancelled:false }),
                        "interrupted" => Ok(ProviderResult { text: answer, session_id:Some(thread.into()),cancelled:true }),
                        _ => {
                            let reason = params.pointer("/turn/error/message")
                                .and_then(Value::as_str)
                                .unwrap_or("No further details were provided.");
                            Err(crate::providers::codex_error(&format!("Codex turn ended with status {status}. {reason}")))
                        },
                    };
                }
                match messages.observe(method, params)? {
                    MessageUpdate::None => continue,
                    MessageUpdate::Commentary(detail) => {
                        emit(ProviderEvent::activity(detail, Some(thread.into())));
                        continue;
                    }
                    MessageUpdate::Answer => {}
                }
                answer = messages.answer(false);
                emit(ProviderEvent { details: None, kind:"replace".into(),text:answer.clone(),session_id:Some(thread.into()) });
            }
        }
    }
}

#[cfg(test)]
mod app_route_tests {
    use super::*;
    use crate::queue::Bindings;

    #[test]
    fn local_thread_materializes_once_without_invalidating_queued_replies() {
        let root = tempfile::tempdir().unwrap();
        let engine = crate::setup_engine(root.path().to_owned()).unwrap();
        let mut session = engine.store.create_session("Local".into(), None).unwrap();
        let capture = |s: &crate::Session| {
            Bindings::capture(s, &crate::Settings::default(), &["codex".to_owned()])
        };
        let queued = capture(&session);
        assert_eq!(AppRoute::selected(&session), Some(AppRoute::Local(None)));
        let id = uuid::Uuid::new_v4().to_string();
        AppRoute::Local(None).bind(&mut session, &id).unwrap();
        engine.store.save_session(&session).unwrap();
        let mut restored = engine.store.get_session(&session.id).unwrap();
        let current = capture(&restored);
        queued.validate(&current).unwrap();
        assert_eq!(
            current.audience.routes[0].thread.as_deref(),
            Some(id.as_str())
        );
        assert!(!current.audience.routes[0].linked);
        assert!(!restored.provider_sessions.contains_key("codex-desktop"));
        assert_eq!(
            AppRoute::selected(&restored),
            Some(AppRoute::Local(Some(&id)))
        );
        let other = uuid::Uuid::new_v4().to_string();
        assert!(AppRoute::Local(None).bind(&mut restored, &other).is_err());
        assert!(AppRoute::Local(Some(&id))
            .bind(&mut restored, &other)
            .is_err());
        assert_eq!(restored.provider_sessions["codex"], id);
        restored.desktop_draft = true;
        assert_eq!(AppRoute::selected(&restored), Some(AppRoute::Linked(None)));
        assert!(AppRoute::Local(Some(&id)).bind(&mut restored, &id).is_err());
        AppRoute::Linked(None).bind(&mut restored, &other).unwrap();
        assert_eq!(
            AppRoute::selected(&restored),
            Some(AppRoute::Linked(Some(&other)))
        );
        assert!(current.validate(&capture(&restored)).is_err());
        restored.provider_sessions.remove("codex-desktop");
        assert_eq!(
            AppRoute::selected(&restored),
            Some(AppRoute::Local(Some(&id)))
        );
    }

    #[test]
    fn legacy_exec_is_not_reinterpreted_as_a_local_app_thread() {
        let root = tempfile::tempdir().unwrap();
        let engine = crate::setup_engine(root.path().to_owned()).unwrap();
        let mut session = engine.store.create_session("Legacy".into(), None).unwrap();
        session
            .provider_sessions
            .insert("codex".into(), uuid::Uuid::new_v4().to_string());
        assert_eq!(AppRoute::selected(&session), None);
        session
            .provider_sessions
            .insert("codex-app".into(), "different".into());
        assert_eq!(AppRoute::selected(&session), None);
        session.provider_sessions.remove("codex");
        assert_eq!(AppRoute::selected(&session), Some(AppRoute::Local(None)));
    }

    #[test]
    fn server_requests_can_share_a_numeric_id_with_an_in_flight_client_request() {
        let approval = json!({"id":7, "method":"item/commandExecution/requestApproval",
            "params":{"threadId":"t", "turnId":"u", "command":"whoami"}});
        assert!(!is_response(&approval, 7));
        assert!(approval_request(&approval, "t", "u").is_some());
        assert!(approval_request(&approval, "t", "other").is_none());
        assert!(is_response(&json!({"id":7, "result":{}}), 7));
        assert!(!is_response(&json!({"id":8, "result":{}}), 7));
    }
}

#[cfg(test)]
mod approval_tests {
    use super::*;

    #[test]
    fn mcp_tool_confirmation_requires_a_matching_turn_and_empty_form() {
        let method = "mcpServer/elicitation/request";
        let mut request = json!({"id":"mcp-1","method":method,
            "params":{"threadId":"thread","turnId":"turn","mode":"form","serverName":"test",
                "requestedSchema":{"type":"object","properties":{}}}});
        assert_eq!(
            approval_request(&request, "thread", "turn").unwrap().title,
            "Allow MCP tool call?"
        );
        assert_eq!(
            approval_response(method, "accept"),
            json!({"action":"accept","content":{}})
        );
        assert_eq!(
            approval_response(method, "decline"),
            json!({"action":"decline"})
        );
        assert_eq!(
            approval_response(method, "cancel"),
            json!({"action":"cancel"})
        );
        assert!(approval_request(&request, "thread", "another-turn").is_none());
        request["params"]["requestedSchema"]["properties"]["text"] = json!({"type":"string"});
        assert!(approval_request(&request, "thread", "turn").is_none());
    }
    #[test]
    fn only_matching_known_requests_can_reach_the_user() {
        let mut request = json!({"id":7,"method":"item/commandExecution/requestApproval",
            "params":{"threadId":"thread","turnId":"turn","command":"cargo test"}});
        let approval = approval_request(&request, "thread", "turn").unwrap();
        assert_eq!(approval.title, "Allow command execution?");
        assert_eq!(approval.details["command"], "cargo test");
        assert!(approval_request(&request, "other", "turn").is_none());
        assert!(approval_request(&request, "thread", "other").is_none());
        request["method"] = json!("unknown/requestApproval");
        assert!(approval_request(&request, "thread", "turn").is_none());
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoveredReply {
    pub turn_id: String,
    pub text: String,
    pub status: String,
    pub complete: bool,
}

/// Reads an acknowledged remote turn without starting or resuming provider work.
pub async fn recover_reply(
    executable: &Path,
    profile: Option<&Path>,
    thread: &str,
    turn: &str,
) -> Result<RecoveredReply, String> {
    valid_id(thread)?;
    if turn.is_empty() || turn.len() > 256 {
        return Err("Invalid Codex turn ID.".into());
    }
    let mut client = Client::connect(executable, profile).await?;
    let response = recovery_history(&mut client, thread, |record| {
        record["id"].as_str() == Some(turn)
    })
    .await;
    client.close().await;
    parse_recovered(&response?, thread, turn)
}

fn parse_recovered(value: &Value, thread: &str, turn: &str) -> Result<RecoveredReply, String> {
    let remote = value.get("thread").ok_or("Codex omitted its thread.")?;
    if remote["id"].as_str() != Some(thread) {
        return Err("Codex returned a different thread.".into());
    }
    let turns = remote["turns"]
        .as_array()
        .ok_or("Codex omitted its turn history.")?;
    if turn.is_empty() || turn.len() > 256 {
        return Err("Invalid Codex turn ID.".into());
    }
    let mut matching = turns
        .iter()
        .filter(|record| record["id"].as_str() == Some(turn));
    let record = matching
        .next()
        .ok_or("The acknowledged turn is not in Codex history yet.")?;
    if matching.next().is_some() {
        return Err("Codex history contains duplicate turn IDs.".into());
    }
    let status = record["status"]
        .as_str()
        .ok_or("Codex omitted the turn status.")?;
    let items = record["items"]
        .as_array()
        .ok_or("Codex omitted the turn items.")?;
    let mut text = Vec::new();
    for item in items {
        // Commentary belongs to the work log, not to the answer.
        if item["type"].as_str() == Some("agentMessage")
            && item["phase"].as_str() != Some("commentary")
        {
            if let Some(part) = item["text"].as_str() {
                text.push(part);
            }
        }
    }
    Ok(RecoveredReply {
        turn_id: turn.to_owned(),
        text: text.join("\n\n"),
        status: status.into(),
        // History can transiently report interrupted while a live turn is still producing output.
        complete: matches!(status, "completed" | "failed"),
    })
}

#[cfg(test)]
mod recovery_tests {
    use super::*;
    #[test]
    fn recovery_requires_exact_thread_and_turn() {
        let thread = uuid::Uuid::new_v4().to_string();
        let value = json!({"thread":{"id":thread,"turns":[
            {"id":"old","status":"completed","items":[{"type":"agentMessage","text":"Wrong"}]},
            {"id":"wanted","status":"completed","items":[{"type":"agentMessage","text":"Correct"}]}
        ]}});
        let reply = parse_recovered(&value, &thread, "wanted").unwrap();
        assert_eq!(reply.text, "Correct");
        assert!(reply.complete);
        assert!(parse_recovered(&value, "other", "wanted").is_err());
        assert!(parse_recovered(&value, &thread, "missing").is_err());
    }
    #[test]
    fn interrupted_history_remains_unconfirmed() {
        let value = json!({"thread":{"id":"t","turns":[{"id":"r","status":"interrupted","items":[{"type":"agentMessage","text":"Partial"}]}]}});
        let reply = parse_recovered(&value, "t", "r").unwrap();
        assert!(!reply.complete);
        assert_eq!(reply.text, "Partial");
    }
}

pub fn dispatch_marker(id: &str) -> Result<String, String> {
    let uuid = uuid::Uuid::parse_str(id).map_err(|_| "Invalid delivery marker ID.")?;
    Ok(format!("Trayvora delivery ID: {uuid}"))
}

impl Client {
    pub async fn create_thread(&mut self, workspace: &Path) -> Result<DesktopThread, String> {
        if !workspace.is_absolute() || !workspace.is_dir() {
            return Err("Choose an existing absolute workspace directory.".into());
        }
        // The C# client passed "never" because it could not answer approval prompts. Trayvora shows
        // command, file-change and MCP approvals to the user, so the new chat asks when needed
        // ("on-request") instead of failing silently or inheriting a stricter or looser profile value.
        let value = self
            .request(
                "thread/start",
                json!({"cwd":workspace,"ephemeral":false,"approvalPolicy":"on-request"}),
            )
            .await?;
        let thread = value.get("thread").ok_or("Codex omitted the new thread.")?;
        let id = thread["id"]
            .as_str()
            .ok_or("Codex omitted its new thread ID.")?;
        valid_id(id)?;
        if thread["ephemeral"].as_bool() == Some(true) {
            return Err("Codex created an ephemeral thread.".into());
        }
        Ok(DesktopThread {
            id: id.into(),
            title: thread["name"].as_str().unwrap_or("New Codex chat").into(),
            workspace: parse_thread_workspace(&value, id)?
                .map(|path| path.to_string_lossy().into_owned())
                .or_else(|| workspace.to_str().map(str::to_owned)),
        })
    }
}

pub async fn recover_dispatch(
    executable: &Path,
    profile: Option<&Path>,
    thread: &str,
    turn: Option<&str>,
    dispatch_id: &str,
) -> Result<RecoveredReply, String> {
    valid_id(thread)?;
    let marker = dispatch_marker(dispatch_id)?;
    let mut client = Client::connect(executable, profile).await?;
    let response =
        recovery_history(&mut client, thread, |record| has_marker(record, &marker)).await;
    client.close().await;
    parse_dispatch(&response?, thread, turn, &marker)
}

fn has_marker(record: &Value, marker: &str) -> bool {
    record["items"].as_array().is_some_and(|items| {
        items.iter().any(|item| {
            item["type"].as_str() == Some("userMessage")
                && item["content"].as_array().is_some_and(|parts| {
                    parts.iter().any(|part| {
                        part["type"].as_str() == Some("text")
                            && part["text"]
                                .as_str()
                                .is_some_and(|text| text.lines().any(|line| line == marker))
                    })
                })
        })
    })
}

fn parse_dispatch(
    value: &Value,
    thread: &str,
    turn: Option<&str>,
    marker: &str,
) -> Result<RecoveredReply, String> {
    let remote = value.get("thread").ok_or("Codex omitted its thread.")?;
    if remote["id"].as_str() != Some(thread) {
        return Err("Codex returned a different thread.".into());
    }
    let turns = remote["turns"]
        .as_array()
        .ok_or("Codex omitted its turn history.")?;
    let matched: Vec<_> = turns
        .iter()
        .filter(|record| has_marker(record, marker))
        .collect();
    if matched.len() != 1 {
        return Err("The delivery marker has no unique matching Codex turn.".into());
    }
    let id = matched[0]["id"]
        .as_str()
        .ok_or("Codex omitted the matching turn ID.")?;
    if turn.is_some_and(|turn| turn != id) {
        return Err("The delivery marker belongs to a different acknowledged turn.".into());
    }
    parse_recovered(value, thread, id)
}

#[cfg(test)]
mod dispatch_tests {
    use super::*;
    #[test]
    fn marker_matches_only_unique_exact_user_message() {
        let marker = dispatch_marker(&uuid::Uuid::new_v4().to_string()).unwrap();
        let mut value = json!({"thread":{"id":"t","turns":[{"id":"r","status":"completed","items":[
            {"type":"userMessage","content":[{"type":"text","text":format!("Task\n{marker}")}]},
            {"type":"agentMessage","text":"Answer"}
        ]}]}});
        assert_eq!(
            parse_dispatch(&value, "t", None, &marker).unwrap().turn_id,
            "r"
        );
        assert!(parse_dispatch(&value, "t", Some("wrong"), &marker).is_err());
        let mut duplicate_id = value.clone();
        duplicate_id["thread"]["turns"].as_array_mut().unwrap().insert(0, json!({
            "id":"r", "status":"completed", "items":[{"type":"agentMessage","text":"Different answer"}]
        }));
        assert!(parse_dispatch(&duplicate_id, "t", None, &marker).is_err());
        assert!(parse_recovered(&duplicate_id, "t", "r").is_err());
        let duplicate = value["thread"]["turns"][0].clone();
        value["thread"]["turns"]
            .as_array_mut()
            .unwrap()
            .push(duplicate);
        assert!(parse_dispatch(&value, "t", None, &marker).is_err());
    }
}

trait Requester {
    async fn call(&mut self, method: &str, params: Value) -> Result<Value, String>;
}

impl Requester for Client {
    async fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.request(method, params).await
    }
}

/// Reads history a few turns per page, newest first, and stops at the page holding the wanted
/// turn. Huge old chats then never have to fit into one protocol message.
async fn recovery_history(
    client: &mut impl Requester,
    thread: &str,
    found: impl Fn(&Value) -> bool,
) -> Result<Value, String> {
    let mut cursor: Option<String> = None;
    let mut seen = std::collections::HashSet::new();
    let mut turns = Vec::new();
    for _ in 0..2000 {
        let page = client
            .call(
                "thread/turns/list",
                json!({"threadId":thread,"limit":RECOVERY_PAGE_TURNS,"itemsView":"full","cursor":cursor}),
            )
            .await;
        let page = match page {
            Ok(page) => page,
            Err(error) if turns.is_empty() && error.contains("-32601") => {
                return client
                    .call(
                        "thread/read",
                        json!({"threadId":thread,"includeTurns":true}),
                    )
                    .await
            }
            Err(error) => return Err(error),
        };
        let data = page["data"]
            .as_array()
            .ok_or("Codex omitted paginated turn data.")?;
        let matched = data.iter().any(&found);
        turns.extend(data.iter().cloned());
        if turns.len() > 5000 {
            return Err("Codex recovery history exceeds the limit.".into());
        }
        cursor = page["nextCursor"].as_str().map(str::to_owned);
        let next = match cursor.as_ref() {
            Some(next) if !matched => next,
            _ => return Ok(json!({"thread":{"id":thread,"turns":turns}})),
        };
        if !seen.insert(next.clone()) {
            return Err("Codex recovery cursor repeated.".into());
        }
    }
    Err("Codex recovery exceeded the page limit.".into())
}

#[cfg(test)]
mod history_tests {
    use super::*;

    struct Pages {
        pages: Vec<Value>,
        requests: Vec<Value>,
    }
    impl Requester for Pages {
        async fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
            assert_eq!(method, "thread/turns/list");
            self.requests.push(params);
            Ok(self.pages.remove(0))
        }
    }

    fn turn(id: &str) -> Value {
        json!({"id":id,"status":"completed","items":[{"type":"agentMessage","text":id}]})
    }

    #[tokio::test]
    async fn history_requests_small_pages_and_stops_at_the_wanted_turn() {
        let mut client = Pages {
            pages: vec![
                json!({"data":[turn("a"),turn("b"),turn("c")],"nextCursor":"1"}),
                json!({"data":[turn("d"),turn("wanted"),turn("f")],"nextCursor":"2"}),
                json!({"data":[turn("never-read")],"nextCursor":null}),
            ],
            requests: vec![],
        };
        let history = recovery_history(&mut client, "t", |record| record["id"] == "wanted")
            .await
            .unwrap();
        assert_eq!(client.requests.len(), 2);
        assert!(client
            .requests
            .iter()
            .all(|request| request["limit"] == RECOVERY_PAGE_TURNS));
        assert_eq!(client.requests[1]["cursor"], "1");
        assert_eq!(history["thread"]["turns"].as_array().unwrap().len(), 6);
        assert_eq!(
            parse_recovered(&history, "t", "wanted").unwrap().text,
            "wanted"
        );
    }

    #[tokio::test]
    async fn history_reads_to_the_end_when_the_turn_is_missing() {
        let mut client = Pages {
            pages: vec![
                json!({"data":[turn("a")],"nextCursor":"1"}),
                json!({"data":[turn("b")]}),
            ],
            requests: vec![],
        };
        let history = recovery_history(&mut client, "t", |record| record["id"] == "x")
            .await
            .unwrap();
        assert_eq!(client.requests.len(), 2);
        assert!(parse_recovered(&history, "t", "x").is_err());
    }
}

fn mcp_page(value: &Value) -> Result<(Vec<String>, Option<String>), String> {
    let data = value
        .get("data")
        .and_then(Value::as_array)
        .ok_or("Codex MCP status omitted its data array.")?;
    if data.len() > 100 {
        return Err("Codex MCP status page exceeds 100 servers.".into());
    }
    let mut lines = Vec::new();
    for server in data {
        let name = server
            .get("name")
            .and_then(Value::as_str)
            .ok_or("Codex MCP status omitted a server name.")?;
        if name.is_empty() || name.len() > 200 || name.chars().any(char::is_control) {
            return Err("Codex MCP status returned an invalid server name.".into());
        }
        let auth = match server.get("authStatus").and_then(Value::as_str) {
            Some("notLoggedIn") => "sign-in required",
            Some("bearerToken") => "token configured",
            Some("oAuth") | Some("oauth") => "OAuth configured",
            Some("unsupported") => "authentication unsupported",
            None => "authentication not reported",
            Some(_) => "authentication status unrecognized",
        };
        let initialized = if server
            .get("serverCapabilities")
            .is_some_and(|value| !value.is_null())
        {
            "initialized"
        } else {
            "initialization not confirmed"
        };
        lines.push(format!("{name} — {initialized}; {auth}"));
    }
    let cursor = match value.get("nextCursor") {
        None | Some(Value::Null) => None,
        Some(Value::String(cursor)) if !cursor.is_empty() && cursor.len() <= 4096 => {
            Some(cursor.clone())
        }
        _ => return Err("Codex MCP status returned an invalid cursor.".into()),
    };
    Ok((lines, cursor))
}

/// Uses the selected thread's MCP connections. Does not start a turn or create a thread.
/// Official protocol: https://learn.chatgpt.com/docs/app-server
pub async fn mcp_status(
    executable: &Path,
    profile: Option<&Path>,
    thread: &str,
) -> Result<String, String> {
    valid_id(thread)?;
    let mut client = Client::connect(executable, profile).await?;
    let result = async {
        client.resume(thread).await?;
        let mut cursor: Option<String> = None;
        let mut seen = std::collections::HashSet::new();
        let mut lines = Vec::new();
        for _ in 0..20 {
            let value = client.request("mcpServerStatus/list", json!({
                "threadId": thread, "limit":100, "cursor":cursor, "detail":"toolsAndAuthOnly"
            })).await?;
            let (page, next) = mcp_page(&value)?;
            lines.extend(page);
            match next {
                None => {
                    let mut output = format!("MCP status for Codex chat {thread}\n");
                    output.push_str(if lines.is_empty() {
                        "No MCP servers reported for this thread."
                    } else {
                        ""
                    });
                    output.push_str(&lines.join("\n"));
                    return Ok(output);
                }
                Some(next) if seen.insert(next.clone()) => cursor = Some(next),
                Some(_) => return Err("Codex MCP status repeated its page cursor.".into()),
            }
        }
        Err("Codex MCP status exceeded the pagination limit.".into())
    }
    .await;
    client.close().await;
    result
}

#[cfg(test)]
mod mcp_status_tests {
    use super::*;
    #[test]
    fn displays_only_server_name_and_known_status_fields() {
        let (lines, cursor) = mcp_page(&json!({"data":[{
            "name":"repository-tools","authStatus":"bearerToken","serverCapabilities":{"tools":{}},
            "tools":{"secret_tool":{"description":"PRIVATE CONTENT"}},"token":"SECRET"
        }],"nextCursor":"next"}))
        .unwrap();
        assert_eq!(cursor.as_deref(), Some("next"));
        assert_eq!(lines, ["repository-tools — initialized; token configured"]);
        assert!(!lines.join("").contains("SECRET"));
        assert!(!lines.join("").contains("PRIVATE"));
    }
    #[test]
    fn malformed_protocol_is_an_error() {
        assert!(mcp_page(&json!({"data":{}})).is_err());
        assert!(mcp_page(&json!({"data":[{"name":"bad\nserver"}]})).is_err());
        assert!(mcp_page(&json!({"data":[],"nextCursor":false})).is_err());
    }
}

fn parse_thread_workspace(
    value: &Value,
    expected: &str,
) -> Result<Option<std::path::PathBuf>, String> {
    let thread = value
        .get("thread")
        .and_then(Value::as_object)
        .ok_or("Codex omitted its thread metadata.")?;
    if thread.get("id").and_then(Value::as_str) != Some(expected) {
        return Err("Codex returned metadata for another thread.".into());
    }
    match thread.get("cwd") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(path)) if !path.is_empty() && path.len() <= 16_384 => {
            let path = Path::new(path);
            if !path.is_absolute() {
                return Err("Codex thread workspace is not an absolute directory.".into());
            }
            let path = std::fs::canonicalize(path)
                .map_err(|error| format!("Codex thread workspace is unavailable: {error}"))?;
            if !path.is_dir() {
                return Err("Codex thread workspace is not a directory.".into());
            }
            Ok(Some(path))
        }
        _ => Err("Codex returned an invalid thread workspace.".into()),
    }
}

/// Reads metadata for an existing thread without resuming it or starting a turn.
pub async fn thread_workspace(
    executable: &Path,
    profile: Option<&Path>,
    thread: &str,
) -> Result<Option<std::path::PathBuf>, String> {
    valid_id(thread)?;
    let mut client = Client::connect(executable, profile).await?;
    let response = client
        .request(
            "thread/read",
            json!({"threadId":thread,"includeTurns":false}),
        )
        .await;
    client.close().await;
    parse_thread_workspace(&response?, thread)
}

#[cfg(test)]
mod thread_workspace_tests {
    use super::*;

    #[test]
    fn remembers_only_absolute_workspaces_reported_for_the_requested_thread() {
        let fixture = tempfile::tempdir().unwrap();
        let path = fixture.path().to_str().unwrap();
        let response = json!({"thread":{"id":"thread","cwd":path}});
        assert_eq!(
            parse_thread_workspace(&response, "thread").unwrap(),
            Some(fixture.path().canonicalize().unwrap())
        );
        assert!(parse_thread_workspace(&response, "other").is_err());
        let relative = json!({"thread":{"id":"thread","cwd":"relative/folder"}});
        assert!(parse_thread_workspace(&relative, "thread").is_err());
    }

    #[test]
    fn verifies_thread_and_distinguishes_missing_from_invalid_workspace() {
        assert_eq!(
            parse_thread_workspace(&json!({"thread":{"id":"thread"}}), "thread").unwrap(),
            None
        );
        assert_eq!(
            parse_thread_workspace(&json!({"thread":{"id":"thread","cwd":null}}), "thread")
                .unwrap(),
            None
        );
        for value in [
            json!({"thread":{"id":"other","cwd":null}}),
            json!({"thread":{"id":"thread","cwd":17}}),
            json!({"thread":{"id":"thread","cwd":""}}),
            json!({"thread":{"id":"thread","cwd":"relative/path"}}),
            json!({"thread":null}),
        ] {
            assert!(parse_thread_workspace(&value, "thread").is_err());
        }
    }

    #[test]
    fn returns_canonical_existing_directory_and_rejects_regular_file() {
        let fixture = tempfile::tempdir().unwrap();
        let dir = fixture.path().to_string_lossy().into_owned();
        assert_eq!(
            parse_thread_workspace(&json!({"thread":{"id":"thread","cwd":dir}}), "thread").unwrap(),
            Some(fixture.path().canonicalize().unwrap())
        );
        let file = fixture.path().join("file.txt");
        std::fs::write(&file, "data").unwrap();
        assert!(
            parse_thread_workspace(&json!({"thread":{"id":"thread","cwd":file}}), "thread")
                .is_err()
        );
    }
}

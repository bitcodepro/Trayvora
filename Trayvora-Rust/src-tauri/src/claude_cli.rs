use crate::claude_followup::{Failure, Tracker};
use crate::claude_permissions::{self, PermissionRequest};
use crate::codex_desktop::Steering;
use crate::providers::{self, ProviderEvent, ProviderRequest, ProviderResult};
use serde_json::{json, Value};
use std::{
    collections::{HashSet, VecDeque},
    process::Stdio,
    time::Duration,
};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{ChildStdin, Command};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::{timeout, Instant};
use uuid::Uuid;

const UPDATE_IDLE: Duration = Duration::from_secs(30);
const SHUTDOWN: Duration = Duration::from_secs(8);
const MAX_EVENT_BYTES: usize = 16 * 1024 * 1024;

pub struct Approval {
    pub decision: oneshot::Receiver<bool>,
    pub close: Option<Box<dyn FnOnce() + Send>>,
}
impl Drop for Approval {
    fn drop(&mut self) {
        if let Some(close) = self.close.take() {
            close();
        }
    }
}

pub struct Update {
    pub id: String,
    pub text: String,
}

async fn write(input: &mut ChildStdin, value: Value) -> Result<(), String> {
    let mut bytes = serde_json::to_vec(&value).map_err(|error| error.to_string())?;
    bytes.push(b'\n');
    timeout(Duration::from_secs(5), input.write_all(&bytes))
        .await
        .map_err(|_| "Claude did not read its input in time.")?
        .map_err(|error| format!("Could not write to Claude: {error}"))
}

async fn read_event(
    reader: &mut (impl tokio::io::AsyncBufRead + Unpin),
    bytes: &mut Vec<u8>,
    max_bytes: usize,
) -> Result<bool, String> {
    let remaining = max_bytes.saturating_sub(bytes.len()) + 1;
    reader
        .take(remaining as u64)
        .read_until(b'\n', bytes)
        .await
        .map_err(|error| format!("Could not read Claude output: {error}"))?;
    if bytes.len() > max_bytes {
        return Err("Claude returned a stream event larger than the limit.".into());
    }
    Ok(!bytes.is_empty())
}

async fn until(deadline: Option<Instant>) {
    if let Some(deadline) = deadline {
        tokio::time::sleep_until(deadline).await;
    } else {
        std::future::pending().await
    }
}

async fn decision(active: &mut Option<(PermissionRequest, Approval)>) -> bool {
    match active.as_mut() {
        Some((_, approval)) => (&mut approval.decision).await.unwrap_or(false),
        None => std::future::pending().await,
    }
}

fn user(id: &str, text: &str, update: bool) -> Value {
    let mut value = json!({
        "type": "user", "uuid": id,
        "message": {"role": "user", "content": text},
        "parent_tool_use_id": null, "session_id": ""
    });
    if update {
        value["priority"] = json!("next");
        value["client_composed"] = json!(true);
    }
    value
}

/// Start a new, non-persistent review with built-in and MCP tools denied.
/// An old CLI that rejects these flags must fail, never retry in normal mode.
fn review_flags(command: &mut Command) {
    command.args([
        "--restricted",
        "--tools",
        "",
        "--disallowedTools",
        "mcp__*",
        "--strict-mcp-config",
        "--mcp-config",
        r#"{"mcpServers":{}}"#,
        "--settings",
        r#"{"disableAllHooks":true}"#,
        "--permission-mode",
        "dontAsk",
        "--no-session-persistence",
    ]);
}

/// Per-discussion Claude Code permission choice, stored as the CLI's own mode name.
pub const PERMISSION_MODES: [&str; 3] = ["default", "acceptEdits", "bypassPermissions"];

/// Unknown or missing values fall back to asking.
pub fn permission_mode(value: Option<&str>) -> &'static str {
    PERMISSION_MODES
        .into_iter()
        .find(|mode| Some(*mode) == value)
        .unwrap_or("default")
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Options {
    /// CLI permission mode; see [`permission_mode`].
    pub permission_mode: Option<String>,
    /// The discussion's attachment folder when the request references stored files.
    pub readable_folder: Option<std::path::PathBuf>,
}

/// True when `prompt` refers to a file inside `folder`, either literally or JSON-escaped.
pub fn mentions_folder(prompt: &str, folder: &std::path::Path) -> bool {
    let plain = folder.to_string_lossy();
    let escaped = serde_json::to_string(plain.as_ref()).unwrap_or_default();
    let escaped = escaped.trim_matches('"');
    !plain.is_empty() && (prompt.contains(plain.as_ref()) || prompt.contains(escaped))
}

fn arguments(
    resume: bool,
    session: &str,
    model: Option<&str>,
    effort: Option<&str>,
    options: &Options,
) -> Vec<std::ffi::OsString> {
    let mut args: Vec<std::ffi::OsString> = [
        "--print",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
        "--include-partial-messages",
        "--replay-user-messages",
        "--permission-mode",
        permission_mode(options.permission_mode.as_deref()),
        "--permission-prompt-tool",
        "stdio",
        if resume { "--resume" } else { "--session-id" },
        session,
    ]
    .into_iter()
    .map(Into::into)
    .collect();
    if let Some(model) = model.map(str::trim).filter(|model| !model.is_empty()) {
        args.extend(["--model".into(), model.into()]);
    }
    if let Some(effort) = effort {
        args.extend(["--effort".into(), effort.into()]);
    }
    // Attachments are stored outside the chat folder; let Claude read that folder too.
    if let Some(folder) = options
        .readable_folder
        .as_ref()
        .filter(|path| path.is_dir())
    {
        args.extend(["--add-dir".into(), folder.as_os_str().to_owned()]);
    }
    args
}

/// Short, readable reason from Claude Code's own output, with a sign-in hint for authentication failures.
pub fn failure_message(reported: Option<&str>, stderr: &str) -> String {
    fn clip(text: &str) -> String {
        if text.chars().count() <= 400 {
            text.to_owned()
        } else {
            text.chars().take(400).collect::<String>() + "…"
        }
    }
    let text = match reported.map(str::trim).filter(|text| !text.is_empty()) {
        Some(reported) => format!("Claude Code: {}", clip(reported)),
        None => {
            let lines = stderr
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .collect::<Vec<_>>();
            if lines.is_empty() {
                return "Claude Code exited without an answer. Check the sign-in and the selected chat in Claude Code.".into();
            }
            format!(
                "Claude Code: {}",
                clip(&lines[lines.len().saturating_sub(3)..].join(" "))
            )
        }
    };
    let lower = text.to_lowercase();
    if [
        "authenticat",
        "oauth",
        "not logged in",
        "/login",
        "log in again",
        "sign in again",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
    {
        // The sign-in is shared with Claude Desktop and other Claude Code windows.
        text + "\nSign in again: open a terminal, run claude, then /login (or use Sign in under Accounts). Then send the message again."
    } else {
        text
    }
}

/// Tool names Claude Code refused under the current permission mode, from a result event.
pub fn permission_denials(value: &Value) -> Vec<String> {
    let mut tools = Vec::new();
    for name in value
        .get("permission_denials")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| item.get("tool_name")?.as_str())
    {
        let valid = !name.is_empty()
            && name.len() <= 64
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'));
        if valid && !tools.iter().any(|tool| tool == name) && tools.len() < 8 {
            tools.push(name.to_owned());
        }
    }
    tools
}

fn denial_note(tools: &[String]) -> Option<String> {
    (!tools.is_empty()).then(|| {
        format!(
            "Claude Code was not allowed to use: {}. Change Claude permissions for this discussion if the task needs it.",
            tools.join(", ")
        )
    })
}

pub async fn run(
    request: ProviderRequest,
    isolated: bool,
    profile: &std::path::Path,
    assigned_session: &str,
    options: Options,
    mut stop: watch::Receiver<bool>,
    mut updates: mpsc::Receiver<Steering>,
    emit: impl Fn(ProviderEvent) + Send + Sync,
    register: impl Fn(Update) -> Result<(), String> + Send + Sync,
    prompt: impl Fn(&PermissionRequest) -> Approval + Send + Sync,
) -> Result<ProviderResult, String> {
    let mut session_id = request.session_id;
    let expected_session = assigned_session;
    if *stop.borrow() {
        return Ok(ProviderResult {
            text: String::new(),
            session_id,
            cancelled: true,
        });
    }
    let executable = request
        .executable
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("claude");
    let mut command = providers::cli_command(executable, true)?;
    command.env("CLAUDE_CONFIG_DIR", profile);
    if let Some(workspace) = request.workspace {
        if !std::path::Path::new(&workspace).is_dir() {
            return Err("The selected workspace does not exist.".into());
        }
        command.current_dir(workspace);
    }
    if isolated {
        if session_id.is_some() {
            return Err("A restricted review cannot resume an existing Claude chat.".into());
        }
        command.args([
            "--print",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--verbose",
            "--include-partial-messages",
            "--replay-user-messages",
        ]);
        review_flags(&mut command);
        command.args(["--session-id", assigned_session]);
        if let Some(model) = request
            .model
            .as_deref()
            .filter(|model| !model.trim().is_empty())
        {
            command.args(["--model", model]);
        }
        if let Some(effort) = request.effort.as_deref() {
            command.args(["--effort", effort]);
        }
    } else {
        command.args(arguments(
            session_id.is_some(),
            assigned_session,
            request.model.as_deref(),
            request.effort.as_deref(),
            &options,
        ));
    }
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x08000000);
    let mut child = command
        .spawn()
        .map_err(|error| format!("Could not start Claude Code: {error}."))?;
    #[cfg(windows)]
    let _job = providers::ProcessJob::attach(child.id().ok_or("Claude process ID unavailable.")?)
        .map_err(|error| format!("Could not isolate the Claude process tree: {error}"))?;
    let mut stdin = child.stdin.take().ok_or("Claude input unavailable.")?;
    let stdout = child.stdout.take().ok_or("Claude output unavailable.")?;
    let mut stderr = child
        .stderr
        .take()
        .ok_or("Claude error output unavailable.")?;
    let errors = tokio::spawn(async move {
        let mut bytes = Vec::new();
        let _ = (&mut stderr).take(16 * 1024).read_to_end(&mut bytes).await;
        let _ = tokio::io::copy(&mut stderr, &mut tokio::io::sink()).await;
        String::from_utf8_lossy(&bytes).into_owned()
    });

    let initial_id = Uuid::new_v4().to_string();
    let mut tracker = Tracker::with_initial_id(initial_id.clone());
    let mut output = BufReader::new(stdout);
    let mut event_bytes = Vec::new();
    let mut waiting = VecDeque::new();
    let mut active = None;
    let mut permission_ids = HashSet::new();
    let mut idle = None;
    let mut interrupt = None;
    let mut stop_at = None;
    let mut accepting = true;
    let mut visible = String::new();
    let mut failure = None;
    let mut denied: Vec<String> = Vec::new();
    let stream = async {
        write(&mut stdin, user(&initial_id, &request.prompt, false)).await?;
        loop {
            if active.is_none() {
                if let Some(item) = waiting.pop_front() {
                    let approval = prompt(&item);
                    emit(ProviderEvent { details: None,kind:"activity".into(),text:format!("{} · waiting for permission", item.tool_name),session_id:session_id.clone()});
                    active = Some((item, approval));
                }
            }
            tokio::select! {
                biased;
                _ = stop.changed(), if interrupt.is_none() => {
                    let id = Uuid::new_v4().to_string();
                    idle = None;
                    stop_at = Some(Instant::now() + SHUTDOWN);
                    interrupt = Some(id.clone());
                    if let Some((pending, _approval)) = active.take() {
                        let _ = write(&mut stdin, claude_permissions::answer(&pending, false)).await;
                    }
                    for pending in waiting.drain(..) {
                        let _ = write(&mut stdin, claude_permissions::answer(&pending, false)).await;
                        if stop_at.is_some_and(|deadline| Instant::now() >= deadline) {
                            break;
                        }
                    }
                    let _ = write(&mut stdin, json!({"type":"control_request","request_id":id,"request":{"subtype":"interrupt"}})).await;
                }
                _ = until(stop_at) => break,
                _ = until(idle), if active.is_none() && waiting.is_empty() => {
                    failure = Some(Failure::Timeout);
                    break;
                }
                allowed = decision(&mut active) => {
                    if let Some((pending, _approval)) = active.take() {
                        let allowed = allowed && !*stop.borrow();
                        write(&mut stdin, claude_permissions::answer(&pending, allowed)).await?;
                        let status = if allowed { "permission granted" } else { "permission denied" };
                        emit(ProviderEvent { details: None,kind:"activity".into(),text:format!("{} · {status}", pending.tool_name),session_id:session_id.clone()});
                        if tracker.first_result_seen() && tracker.pending() && waiting.is_empty() {
                            idle = Some(Instant::now() + UPDATE_IDLE);
                        }
                    }
                }
                update = updates.recv(), if interrupt.is_none() && accepting => {
                    let Some(update) = update else { accepting = false; continue };
                    if update.ack.is_closed() {
                        continue;
                    }
                    if tracker.pending_ids().len() >= 16 {
                        let _ = update.ack.send(Err("There are already 16 unanswered updates.".into()));
                        continue;
                    }
                    let id = Uuid::new_v4().to_string();
                    let packet = user(&id, &update.text, true);
                    if let Err(error) = register(Update { id: id.clone(), text: update.text }) {
                        let _ = update.ack.send(Err(format!("The update was not sent because its history could not be saved: {error}")));
                        continue;
                    }
                    if let Err(error) = write(&mut stdin, packet).await {
                        let _ = update.ack.send(Err(error.clone()));
                        return Err(error);
                    }
                    tracker.sent(id)?;
                    let _ = update.ack.send(Ok(()));
                    if tracker.first_result_seen() && idle.is_none() {
                        idle = Some(Instant::now() + UPDATE_IDLE);
                    }
                }
                item = read_event(&mut output, &mut event_bytes, MAX_EVENT_BYTES) => {
                    if !item? { break }
                    let decoded = serde_json::from_slice::<Value>(&event_bytes);
                    event_bytes.clear();
                    let Ok(value) = decoded else { continue };
                    if let Some(id) = value.get("session_id").and_then(Value::as_str)
                        .filter(|id| !id.is_empty() && value.get("parent_tool_use_id").is_none_or(Value::is_null)) {
                        if expected_session != id {
                            return Err("Claude returned a different session than the selected chat.".into());
                        }
                        if session_id.as_deref() != Some(id) {
                            session_id = Some(id.into());
                            emit(ProviderEvent { details: None, kind:"session".into(),text:String::new(),session_id:session_id.clone() });
                        }
                    }
                    let kind = value["type"].as_str().unwrap_or("");
                    match kind {
                        "control_request" => {
                            if let Some(item) = claude_permissions::parse(&value) {
                                if permission_ids.contains(&item.request_id) {
                                    continue;
                                }
                                if isolated || interrupt.is_some() || waiting.len() >= 15 || permission_ids.len() >= 512 {
                                    write(&mut stdin, claude_permissions::answer(&item, false)).await?;
                                } else {
                                    permission_ids.insert(item.request_id.clone());
                                    idle = None;
                                    waiting.push_back(item);
                                }
                            } else if let Some(response) = claude_permissions::reject(&value) {
                                write(&mut stdin, response).await?;
                            }
                            continue;
                        }
                        "control_cancel_request" => {
                            if let Some(id) = value["request_id"].as_str() {
                                waiting.retain(|item| item.request_id != id);
                                if active.as_ref().is_some_and(|(item, _)| item.request_id == id) {
                                    active.take();
                                }
                                if active.is_none() && waiting.is_empty() && tracker.first_result_seen() && tracker.pending() {
                                    idle = Some(Instant::now() + UPDATE_IDLE);
                                }
                            }
                            continue;
                        }
                        "control_response" => {
                            if interrupt.as_deref().is_some_and(|id| value.pointer("/response/request_id").and_then(Value::as_str) == Some(id))
                                && value.pointer("/response/subtype").and_then(Value::as_str) == Some("success") {
                                emit(ProviderEvent { details: None,kind:"activity".into(),text:"Claude confirmed the stop".into(),session_id:session_id.clone()});
                            }
                            continue;
                        }
                        _ => {}
                    }
                    if let Some(usage) = crate::usage::event(&value) { emit(usage); }
                    let details = crate::agent_activity::parse("claude", &value);
                    if details.is_empty() {
                        for summary in providers::activity_summaries(&value) {
                            emit(ProviderEvent { details: None,kind:"activity".into(),text:summary,session_id:session_id.clone()});
                        }
                    } else {
                        for detail in details { emit(ProviderEvent::activity(detail, session_id.clone())); }
                    }
                    if kind == "result" {
                        for tool in permission_denials(&value) {
                            if !denied.contains(&tool) { denied.push(tool); }
                        }
                    }
                    if providers::provider_failed(&value) || kind == "error" {
                        let reported = value["result"].as_str().or_else(|| value.pointer("/error/message").and_then(Value::as_str)).unwrap_or("Claude reported a request error.");
                        let mut message = failure_message(Some(reported), "");
                        if let Some(note) = denial_note(&denied) { message = format!("{message}\n{note}"); }
                        return Err(message);
                    }
                    let event = tracker.ingest(&value);
                    for id in event.received {
                        emit(ProviderEvent { details: None,kind:"steering-confirmed".into(),text:id,session_id:session_id.clone()});
                    }
                    let next = tracker.text();
                    if next.len() > 4_000_000 {
                        return Err("Claude response exceeded the text limit.".into());
                    }
                    if visible != next {
                        visible = next;
                        emit(ProviderEvent { details: None,kind:"replace".into(),text:visible.clone(),session_id:session_id.clone()});
                    }
                    if event.restart_idle && active.is_none() && waiting.is_empty() && tracker.pending() {
                        idle = Some(Instant::now() + UPDATE_IDLE);
                    }
                    if kind == "result" && (interrupt.is_some() || tracker.relay_allowed()) {
                        break;
                    }
                }
            }
        }
        Ok::<(),String>(())
    }.await;

    active.take();
    drop(stdin);
    drop(updates);
    let cancelled = interrupt.is_some() || *stop.borrow();
    if cancelled || stream.is_err() || failure.is_some() {
        providers::terminate(&mut child).await;
    }
    let waited = timeout(SHUTDOWN, child.wait()).await;
    if waited.is_err() {
        providers::terminate(&mut child).await;
    }
    let errors = timeout(Duration::from_secs(1), errors).await;
    let text = tracker.text();
    for id in tracker.pending_ids() {
        emit(ProviderEvent {
            details: None,
            kind: "steering-unanswered".into(),
            text: id,
            session_id: session_id.clone(),
        });
    }
    if tracker.pending() || stream.is_err() || cancelled {
        emit(ProviderEvent {
            details: None,
            kind: "final-partial".into(),
            text: text.clone(),
            session_id: session_id.clone(),
        });
    }
    if cancelled {
        tracker.finish(Failure::Stopped);
        return Ok(ProviderResult {
            text,
            session_id,
            cancelled: true,
        });
    }
    stream?;
    if tracker.pending() {
        let timed_out = matches!(failure, Some(Failure::Timeout));
        tracker.finish(failure.unwrap_or(Failure::Exited));
        return Err(if timed_out {
            "Claude did not finish answering the task updates. The earlier reply and partial text were kept."
        } else {
            "Claude exited before answering all task updates. The earlier reply and partial text were kept."
        }.into());
    }
    let status = waited
        .map_err(|_| "Claude did not exit after finishing the reply.")?
        .map_err(|error| error.to_string())?;
    if !status.success() || !tracker.relay_allowed() || text.trim().is_empty() {
        let detail = errors.ok().and_then(Result::ok).unwrap_or_default();
        let mut message = format!(
            "Claude exited with {status} without a complete reply. {}",
            failure_message(None, &detail)
        );
        if let Some(note) = denial_note(&denied) {
            message = format!("{message}\n{note}");
        }
        return Err(message);
    }
    if let Some(note) = denial_note(&denied) {
        emit(ProviderEvent {
            details: None,
            kind: "activity".into(),
            text: note,
            session_id: session_id.clone(),
        });
    }
    Ok(ProviderResult {
        text,
        session_id,
        cancelled: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn stream_reader_rejects_oversized_events_before_allocating_the_rest() {
        let oversized = b"0123456789\n";
        let mut reader = BufReader::new(&oversized[..]);
        let mut bytes = Vec::new();
        assert!(read_event(&mut reader, &mut bytes, 5).await.is_err());
        assert_eq!(bytes.len(), 6);
    }

    fn text(args: &[std::ffi::OsString]) -> Vec<String> {
        args.iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect()
    }

    fn after<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
        let index = args.iter().position(|arg| arg == flag)?;
        args.get(index + 1).map(String::as_str)
    }

    #[test]
    fn permission_choices_map_to_cli_modes_and_unknown_values_ask() {
        for (stored, expected) in [
            (None, "default"),
            (Some("default"), "default"),
            (Some("acceptEdits"), "acceptEdits"),
            (Some("bypassPermissions"), "bypassPermissions"),
            (Some("dangerously-skip-permissions"), "default"),
            (Some("plan"), "default"),
        ] {
            let options = Options {
                permission_mode: stored.map(str::to_owned),
                readable_folder: None,
            };
            let args = text(&arguments(false, "chat", None, None, &options));
            assert_eq!(after(&args, "--permission-mode"), Some(expected));
            assert_eq!(
                args.iter()
                    .filter(|arg| *arg == "--permission-mode")
                    .count(),
                1
            );
        }
    }

    #[test]
    fn resume_model_effort_and_readable_folder_are_separate_arguments() {
        let folder = tempfile::tempdir().unwrap();
        let options = Options {
            permission_mode: Some("acceptEdits".into()),
            readable_folder: Some(folder.path().to_owned()),
        };
        let args = text(&arguments(
            true,
            "abc",
            Some(" opus "),
            Some("high"),
            &options,
        ));
        assert_eq!(after(&args, "--resume"), Some("abc"));
        assert!(!args.contains(&"--session-id".to_owned()));
        assert_eq!(after(&args, "--model"), Some("opus"));
        assert_eq!(after(&args, "--effort"), Some("high"));
        assert_eq!(
            after(&args, "--add-dir"),
            Some(folder.path().to_string_lossy().as_ref())
        );
        let fresh = text(&arguments(
            false,
            "abc",
            Some(" "),
            None,
            &Options::default(),
        ));
        assert_eq!(after(&fresh, "--session-id"), Some("abc"));
        assert!(!fresh.contains(&"--model".to_owned()));
        assert!(!fresh.contains(&"--add-dir".to_owned()));
        let missing = Options {
            permission_mode: None,
            readable_folder: Some(folder.path().join("missing")),
        };
        assert!(
            !text(&arguments(false, "abc", None, None, &missing)).contains(&"--add-dir".to_owned())
        );
    }

    #[test]
    fn attachment_folder_is_detected_in_plain_or_json_paths() {
        let folder = std::path::Path::new(r"C:\Data\attachments\room");
        let json = serde_json::json!(folder.join("file.txt")).to_string();
        assert!(mentions_folder(&format!("See {json}"), folder));
        assert!(mentions_folder(
            r"See C:\Data\attachments\room\file.txt",
            folder
        ));
        assert!(!mentions_folder("No attachments here", folder));
    }

    #[test]
    fn failures_show_claude_codes_own_reason() {
        assert_eq!(
            failure_message(Some("Invalid model name"), ""),
            "Claude Code: Invalid model name"
        );
        assert_eq!(
            failure_message(None, "line one\r\nline two\n\nline three\nline four\n"),
            "Claude Code: line two line three line four"
        );
        assert!(failure_message(None, " ").starts_with("Claude Code exited without an answer"));
        assert!(failure_message(Some(&"x".repeat(1000)), "").ends_with('…'));
        for reason in [
            "Not logged in · Please run /login",
            "OAuth token has expired",
            "Failed to authenticate. API Error: 401",
        ] {
            let message = failure_message(Some(reason), "");
            assert!(message.starts_with(&format!("Claude Code: {reason}")));
            assert!(message.contains("run claude, then /login"), "{message}");
        }
        assert!(failure_message(None, "Error: not logged in").contains("then /login"));
    }

    #[test]
    fn permission_denials_list_safe_unique_tool_names() {
        let value = serde_json::json!({"type":"result","permission_denials":[
            {"tool_name":"Bash","tool_input":{"command":"secret"}},
            {"tool_name":"Bash"},
            {"tool_name":"Write"},
            {"tool_name":"bad name; rm"},
            {"tool_use_id":"x"}
        ]});
        let tools = permission_denials(&value);
        assert_eq!(tools, ["Bash", "Write"]);
        let note = denial_note(&tools).unwrap();
        assert!(note.contains("Bash, Write"));
        assert!(!note.contains("secret"));
        assert!(denial_note(&[]).is_none());
        assert!(permission_denials(&serde_json::json!({"type":"result"})).is_empty());
    }
}

#[cfg(test)]
mod restricted_review_tests {
    use super::*;

    #[test]
    fn tool_and_mcp_access_are_explicitly_denied() {
        let mut cmd = Command::new("claude");
        review_flags(&mut cmd);
        let args: Vec<_> = cmd
            .as_std()
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert!(args.windows(2).any(|a| a == ["--tools", ""]));
        assert!(args
            .windows(2)
            .any(|a| a == ["--disallowedTools", "mcp__*"]));
        for flag in [
            "--restricted",
            "--strict-mcp-config",
            "--no-session-persistence",
        ] {
            assert!(args.iter().any(|a| a == flag));
        }
    }
}

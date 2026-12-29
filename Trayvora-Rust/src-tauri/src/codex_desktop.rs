use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{collections::VecDeque, path::Path, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
};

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
    output: tokio::io::Lines<BufReader<ChildStdout>>,
    sequence: u64,
    events: VecDeque<Value>,
}
impl Client {
    pub async fn connect(executable: &Path, profile: Option<&Path>) -> Result<Self, String> {
        let mut command = Command::new(executable);
        command
            .args(["app-server", "--listen", "stdio://"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        if let Some(profile) = profile {
            if !profile.is_absolute() || !profile.is_dir() {
                return Err("Select an existing absolute Codex profile directory.".into());
            }
            command.env("CODEX_HOME", profile);
        }
        #[cfg(windows)]
        command.creation_flags(0x08000000);
        let mut child = command
            .spawn()
            .map_err(|error| format!("Could not start Codex App Server: {error}"))?;
        #[cfg(windows)]
        let process_job = crate::providers::ProcessJob::attach(
            child.id().ok_or("Codex process ID unavailable.")?,
        )
        .map_err(|error| format!("Could not isolate the Codex App Server process tree: {error}"))?;
        let input = child.stdin.take().ok_or("Codex input is unavailable.")?;
        let output =
            BufReader::new(child.stdout.take().ok_or("Codex output is unavailable.")?).lines();
        let mut client = Self {
            #[cfg(windows)]
            _process_job: process_job,
            child,
            input,
            output,
            sequence: 0,
            events: VecDeque::new(),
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
        if line.len() > 16 * 1024 * 1024 {
            return Err("Codex protocol message exceeds the limit.".into());
        }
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
                    if let Some(error) = value.get("error") { return Err(format!("Codex rejected {method}: {error}")); }
                    return value.get("result").cloned().ok_or_else(|| "Codex response omitted its result.".into());
                }
                // Each direction has its own ID sequence. A concurrent approval must
                // reach the active turn's handler, where thread and turn IDs are checked.
                if value.get("id").is_some() && value.get("method").is_some()
                    && !matches!(method, "turn/start" | "turn/steer") {
                    self.write(json!({"id":value["id"],"error":{"code":-32601,"message":"Use the interactive CLI for approval requests."}})).await?;
                } else {
                    if self.events.len() >= 1024 { return Err("Codex event queue is full.".into()); }
                    self.events.push_back(value);
                }
            }
        }).await.map_err(|_| format!("Codex {method} timed out."))?
    }
    pub async fn list_models(&mut self) -> Result<Value, String> {
        self.request("model/list", json!({"limit":100})).await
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
        model: Option<&str>,
        effort: Option<&str>,
    ) -> Result<String, String> {
        valid_id(thread)?;
        if text.trim().is_empty() {
            return Err("Enter a message.".into());
        }
        let mut input =
            json!({"threadId":thread,"input":[{"type":"text","text":text,"text_elements":[]}]});
        if let Some(model) = model {
            input["model"] = json!(model);
        }
        if let Some(effort) = effort {
            input["effort"] = json!(effort);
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
    model: Option<&str>,
    effort: Option<&str>,
    mut stop: tokio::sync::watch::Receiver<bool>,
    mut steering: tokio::sync::mpsc::Receiver<Steering>,
    emit: impl Fn(crate::providers::ProviderEvent) + Send + Sync,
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
    let turn = client.start_turn(thread, text, model, effort).await?;
    emit(ProviderEvent {
        details: None,
        kind: "turn-id".into(),
        text: turn.clone(),
        session_id: Some(thread.into()),
    });
    let mut messages = std::collections::BTreeMap::<String, String>::new();
    let mut order = Vec::<String>::new();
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
                let result = client.steer(thread, &turn, &update.text).await;
                if result.is_ok() {
                    emit(ProviderEvent { details: None, kind: "steering".into(), text: update.text, session_id: None });
                }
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
                match event.get("method").and_then(Value::as_str).unwrap_or("") {
                    "item/agentMessage/delta" => {
                        let id = params.get("itemId").and_then(Value::as_str).unwrap_or("legacy").to_owned();
                        if !messages.contains_key(&id) { order.push(id.clone()); }
                        messages.entry(id).or_default().push_str(params.get("delta").and_then(Value::as_str).unwrap_or(""));
                    }
                    "item/completed" => {
                        let Some(item) = params.get("item") else { continue };
                        if item.get("type").and_then(Value::as_str) != Some("agentMessage") {
                            continue;
                        }
                        let id=item.get("id").and_then(Value::as_str).unwrap_or("legacy").to_owned();
                        if !messages.contains_key(&id) { order.push(id.clone()); }
                        if let Some(text)=item.get("text").and_then(Value::as_str) { messages.insert(id,text.into()); }
                    }
                    "turn/completed" => {
                        let status=params.pointer("/turn/status").and_then(Value::as_str).unwrap_or("");
                        emit(ProviderEvent { details: None, kind:"turn-terminal".into(),text:status.into(),session_id:Some(thread.into()) });
                        client.close().await;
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
                    _ => continue,
                }
                answer = order.iter().filter_map(|id|messages.get(id)).cloned().collect::<Vec<_>>().join("\n\n");
                if answer.len()>4_000_000 { return Err("Codex response exceeded the text limit.".into()); }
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
    let response = recovery_history(&mut client, thread).await;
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
        if item["type"].as_str() == Some("agentMessage") {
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
        let value = self
            .request("thread/start", json!({"cwd":workspace,"ephemeral":false}))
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
    let response = recovery_history(&mut client, thread).await;
    client.close().await;
    parse_dispatch(&response?, thread, turn, &marker)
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
        .filter(|record| {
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
        })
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

async fn recovery_history(client: &mut Client, thread: &str) -> Result<Value, String> {
    let mut cursor: Option<String> = None;
    let mut seen = std::collections::HashSet::new();
    let mut turns = Vec::new();
    for _ in 0..100 {
        let page = client
            .request(
                "thread/turns/list",
                json!({"threadId":thread,"limit":50,"itemsView":"full","cursor":cursor}),
            )
            .await;
        let page = match page {
            Ok(page) => page,
            Err(error) if turns.is_empty() && error.contains("-32601") => {
                return client
                    .request(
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
        turns.extend(data.iter().cloned());
        if turns.len() > 5000 {
            return Err("Codex recovery history exceeds the limit.".into());
        }
        cursor = page["nextCursor"].as_str().map(str::to_owned);
        let Some(next) = cursor.as_ref() else {
            return Ok(json!({"thread":{"id":thread,"turns":turns}}));
        };
        if !seen.insert(next.clone()) {
            return Err("Codex recovery cursor repeated.".into());
        }
    }
    Err("Codex recovery exceeded the page limit.".into())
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

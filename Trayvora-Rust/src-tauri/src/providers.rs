use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::watch;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderRequest {
    pub provider: String,
    pub executable: Option<String>,
    pub workspace: Option<String>,
    pub session_id: Option<String>,
    pub prompt: String,
    pub model: Option<String>,
    pub effort: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderEvent {
    pub kind: String,
    pub text: String,
    pub session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<crate::agent_activity::Activity>,
}

impl ProviderEvent {
    pub fn activity(detail: crate::agent_activity::Activity, session_id: Option<String>) -> Self {
        Self {
            kind: "activity-detail".into(),
            text: String::new(),
            session_id,
            details: Some(detail),
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderResult {
    pub text: String,
    pub session_id: Option<String>,
    pub cancelled: bool,
}

/// Apply these flags to a *fresh* local invocation in an empty review directory.
/// The linked App Server thread must never inherit this turn or its permissions.
/// Reject unsupported options instead of falling back to the selected profile.
fn review_flags(command: &mut Command) {
    command.args([
        "--ephemeral",
        "--sandbox",
        "read-only",
        "--ignore-user-config",
        "--ignore-rules",
        "--skip-git-repo-check",
        "-c",
        "approval_policy=\"never\"",
        "-c",
        "project_root_markers=[]",
        "-c",
        "mcp_servers={}",
        "-c",
        "web_search=\"disabled\"",
        "-c",
        "features.apps=false",
        "-c",
        "features.plugins=false",
        "-c",
        "features.shell_tool=false",
        "-c",
        "features.unified_exec=false",
        "-c",
        "features.multi_agent=false",
        "-c",
        "features.hooks=false",
        "-c",
        "features.memories=false",
    ]);
}

/// Runs an existing authenticated CLI. Arguments and UTF-8 stdin never pass through a shell.
pub async fn run(
    request: ProviderRequest,
    isolated: bool,
    mut stop: watch::Receiver<bool>,
    emit: impl Fn(ProviderEvent) + Send + Sync,
) -> Result<ProviderResult, String> {
    if request.provider != "codex" {
        return Err("Choose Codex for this provider runner.".into());
    }
    if request.prompt.trim().is_empty() {
        return Err("Enter a message.".into());
    }
    if *stop.borrow() {
        return Ok(ProviderResult {
            text: String::new(),
            session_id: request.session_id,
            cancelled: true,
        });
    }
    let executable = request
        .executable
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("codex");
    let mut command = cli_command(executable, false)?;
    if let Some(workspace) = request.workspace.as_deref().filter(|s| !s.is_empty()) {
        if !std::path::Path::new(workspace).is_dir() {
            return Err("The selected workspace does not exist.".into());
        }
        command.current_dir(workspace);
    }
    command.arg("exec");
    if isolated {
        if request.session_id.is_some() {
            return Err("An isolated review cannot resume an existing Codex chat.".into());
        }
        review_flags(&mut command);
    }
    if let Some(id) = &request.session_id {
        command.args(["resume", id]);
    }
    command.arg("--json");
    if let Some(model) = request.model.as_deref().filter(|s| !s.is_empty()) {
        command.args(["--model", model]);
    }
    if let Some(effort) = request.effort.as_deref() {
        command.args(["-c", &format!("model_reasoning_effort=\"{effort}\"")]);
    }
    command.arg("-");
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x08000000);
    let mut child = command.spawn().map_err(|e| {
        format!(
            "Could not start {}: {e}. Configure its executable in Settings.",
            request.provider
        )
    })?;
    #[cfg(windows)]
    let _process_job = match ProcessJob::attach(child.id().ok_or("CLI process ID unavailable")?) {
        Ok(job) => job,
        Err(error) => {
            let _ = child.kill().await;
            return Err(format!("Could not isolate the agent process tree: {error}"));
        }
    };
    let mut stdin = child.stdin.take().ok_or("CLI input unavailable")?;
    let stdout = child.stdout.take().ok_or("CLI output unavailable")?;
    let mut stderr = child.stderr.take().ok_or("CLI error output unavailable")?;
    let errors = tokio::spawn(async move {
        let mut output = Vec::new();
        let _ = (&mut stderr)
            .take(128 * 1024)
            .read_to_end(&mut output)
            .await;
        let _ = tokio::io::copy(&mut stderr, &mut tokio::io::sink()).await;
        String::from_utf8_lossy(&output).into_owned()
    });
    let writer = tokio::spawn(async move {
        stdin.write_all(request.prompt.as_bytes()).await?;
        stdin.shutdown().await
    });
    let mut lines = BufReader::new(stdout).lines();
    let mut session_id = request.session_id;
    let mut text = String::new();
    let mut cancelled = *stop.borrow();
    let mut protocol_error = None;
    loop {
        if cancelled {
            break;
        }
        tokio::select! {
            changed = stop.changed() => {
                if changed.is_err() || *stop.borrow() { cancelled = true; }
            }
            line = lines.next_line() => {
                let Some(line) = line.map_err(|e| e.to_string())? else { break };
                let Ok(value) = serde_json::from_str::<Value>(&line) else { continue };
                if let Some(id) = value.get("session_id").or_else(|| value.get("thread_id")).and_then(Value::as_str) {
                    session_id = Some(id.to_owned());
                }
                if let Some(delta) = value.pointer("/event/delta/text").and_then(Value::as_str) {
                    text.push_str(delta);
                    emit(ProviderEvent { details: None, kind: "delta".into(), text: delta.into(), session_id: session_id.clone() });
                }
                if let Some(answer) = completed_codex_message(&value) {
                    if !text.is_empty() { text.push_str("\n\n"); }
                    text.push_str(answer);
                    emit(ProviderEvent { details: None, kind: "replace".into(), text: text.clone(), session_id: session_id.clone() });
                }
                if let Some(usage) = crate::usage::event(&value) { emit(usage); }
                let details = crate::agent_activity::parse("codex", &value);
                if details.is_empty() {
                    for summary in activity_summaries(&value) {
                        emit(ProviderEvent { details: None, kind: "activity".into(), text: summary, session_id: session_id.clone() });
                    }
                } else {
                    for detail in details { emit(ProviderEvent::activity(detail, session_id.clone())); }
                }
                if provider_failed(&value)
                    || matches!(value.get("type").and_then(Value::as_str), Some("error" | "turn.failed"))
                {
                    protocol_error = Some(value.get("result").and_then(Value::as_str).map(str::to_owned).unwrap_or_else(|| value.to_string()));
                }
                if value.get("type").and_then(Value::as_str) == Some("error") {
                    let error = value.get("message").and_then(Value::as_str).unwrap_or("Codex reported an error.");
                    emit(ProviderEvent { details: None, kind: "error".into(), text: crate::agent_activity::sanitize(error, 4096), session_id: session_id.clone() });
                }
            }
        }
    }
    if cancelled {
        // Kill the process tree on Windows so cancelled tools do not keep stdout pipes open.
        #[cfg(windows)]
        if let Some(pid) = child.id() {
            let mut kill = Command::new("taskkill");
            kill.args(["/PID", &pid.to_string(), "/T", "/F"])
                .creation_flags(0x08000000);
            let _ = kill.output().await;
        }
        let _ = child.kill().await;
        errors.abort();
        writer.abort();
        return Ok(ProviderResult {
            text,
            session_id,
            cancelled: true,
        });
    }
    let status = tokio::select! {
        result = child.wait() => result.map_err(|e| e.to_string())?,
        _ = stop.changed() => {
            terminate(&mut child).await;
            errors.abort();
            writer.abort();
            return Ok(ProviderResult { text, session_id, cancelled: true });
        }
    };
    let input_result = writer.await.map_err(|e| e.to_string())?;
    input_result.map_err(|e| format!("Could not send prompt: {e}"))?;
    if let Some(error) = protocol_error {
        return Err(codex_error(&error));
    }
    let error = errors.await.unwrap_or_default();
    if !status.success() {
        return Err(codex_error(&format!(
            "{} exited with {}. {}",
            request.provider,
            status,
            error.trim()
        )));
    }
    if text.is_empty() {
        return Err(format!(
            "{} returned no reply. {}",
            request.provider,
            error.trim()
        ));
    }
    Ok(ProviderResult {
        text,
        session_id,
        cancelled: false,
    })
}

pub(crate) async fn terminate(child: &mut tokio::process::Child) {
    #[cfg(windows)]
    if let Some(pid) = child.id() {
        let mut command = Command::new("taskkill");
        command
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .creation_flags(0x08000000);
        let _ = command.output().await;
    }
    let _ = child.kill().await;
}

pub(crate) fn codex_error(message: &str) -> String {
    let normalized = message.to_ascii_lowercase();
    if normalized.contains("not inside a trusted directory")
        || normalized.contains("not a git repository")
        || normalized.contains("untrusted workspace")
    {
        return "Codex cannot run in this folder. Choose a workspace with a trusted Git repository, then retry.".into();
    }
    crate::agent_activity::sanitize(message, 2048)
}

#[test]
fn legacy_codex_trust_errors_recommend_workspace_selection() {
    let error =
        codex_error("Not inside a trusted directory and --skip-git-repo-check was not specified.");
    assert!(error.contains("Choose a workspace"));
    assert!(!error.contains("--skip"));
    assert!(codex_error("Out of quota").contains("Out of quota"));
}

pub fn native_codex(configured: Option<&str>) -> Result<std::path::PathBuf, String> {
    let configured = configured
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .unwrap_or("codex");
    let command = cli_command(configured, false)?;
    if command.as_std().get_args().next().is_some() {
        return Err("Select the native codex.exe in Settings to connect to Codex Desktop.".into());
    }
    Ok(std::path::PathBuf::from(command.as_std().get_program()))
}

pub(crate) fn cli_command(executable: &str, claude: bool) -> Result<Command, String> {
    use std::path::{Path, PathBuf};
    let specified = Path::new(executable);
    let mut candidates = Vec::new();
    if specified.is_absolute() {
        candidates.push(specified.to_path_buf());
    } else {
        if let Some(path) = std::env::var_os("PATH") {
            for directory in std::env::split_paths(&path).filter(|entry| entry.is_absolute()) {
                candidates.push(directory.join(executable));
                #[cfg(windows)]
                {
                    candidates.push(directory.join(format!("{executable}.exe")));
                    candidates.push(directory.join(format!("{executable}.cmd")));
                }
            }
        }
        if let Some(home) = std::env::var_os("USERPROFILE") {
            candidates.push(PathBuf::from(home).join(".local/bin").join(if claude {
                "claude.exe"
            } else {
                "codex.exe"
            }));
        }
    }
    for candidate in candidates {
        if !candidate.is_file() {
            continue;
        }
        let extension = candidate.extension().and_then(|s| s.to_str()).unwrap_or("");
        if extension.eq_ignore_ascii_case("cmd") || extension.eq_ignore_ascii_case("ps1") {
            let package = if claude {
                "@anthropic-ai/claude-code/cli.js"
            } else {
                "@openai/codex/bin/codex.js"
            };
            let script = candidate
                .parent()
                .unwrap_or(Path::new("."))
                .join("node_modules")
                .join(package);
            if !script.is_file() {
                continue;
            }
            let mut command = Command::new("node");
            command.arg(script);
            return Ok(command);
        }
        if extension.eq_ignore_ascii_case("bat") {
            continue;
        }
        return Ok(Command::new(candidate));
    }
    Err(format!(
        "Could not find {}. Set its executable path in Settings.",
        if claude { "Claude Code" } else { "Codex" }
    ))
}

fn completed_codex_message(value: &Value) -> Option<&str> {
    if value.get("type")?.as_str()? != "item.completed" {
        return None;
    }
    let item = value.get("item")?;
    if item.get("type")?.as_str()? != "agent_message" {
        return None;
    }
    item.get("text")?.as_str()
}

pub(crate) fn provider_failed(value: &Value) -> bool {
    value.get("is_error").and_then(Value::as_bool) == Some(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn codex_ignores_intermediate_snapshots() {
        let mut event =
            json!({"type":"item.started","item":{"type":"agent_message","text":"Partial"}});
        assert_eq!(completed_codex_message(&event), None);
        event["type"] = json!("item.updated");
        assert_eq!(completed_codex_message(&event), None);
        event["type"] = json!("item.completed");
        assert_eq!(completed_codex_message(&event), Some("Partial"));
        event["item"]["type"] = json!("command_execution");
        assert_eq!(completed_codex_message(&event), None);
    }
    #[test]
    fn claude_error_result_is_a_failure_even_with_zero_exit() {
        assert!(provider_failed(
            &json!({"type":"result","is_error":true,"result":"Authentication required"})
        ));
        assert!(!provider_failed(
            &json!({"type":"result","is_error":false,"result":"Done"})
        ));
    }
    #[tokio::test]
    async fn stopped_request_never_starts_a_process() {
        let (_sender, receiver) = watch::channel(true);
        let result = run(
            ProviderRequest {
                provider: "codex".into(),
                executable: Some("missing-executable".into()),
                workspace: None,
                session_id: Some("existing".into()),
                prompt: "hello".into(),
                model: None,
                effort: None,
            },
            false,
            receiver,
            |_| panic!("No event expected before dispatch"),
        )
        .await
        .unwrap();
        assert!(result.cancelled);
        assert_eq!(result.session_id.as_deref(), Some("existing"));
    }
}

/// Keep only tool names, lifecycle status and exit codes. Tool payloads stay outside UI events.
pub(crate) fn activity_summaries(value: &Value) -> Vec<String> {
    let mut summaries = Vec::new();
    if let Some(item) = value.get("item") {
        let kind = item.get("type").and_then(Value::as_str).unwrap_or("");
        let label = match kind {
            "command_execution" => Some("Command"),
            "file_change" => Some("File changes"),
            "mcp_tool_call" => Some("MCP tool"),
            "web_search" => Some("Web search"),
            _ => None,
        };
        if let Some(label) = label {
            let status = item.get("status").and_then(Value::as_str).unwrap_or(
                if value.get("type").and_then(Value::as_str) == Some("item.completed") {
                    "completed"
                } else {
                    "running"
                },
            );
            let exit = item.get("exit_code").and_then(Value::as_i64);
            summaries.push(match exit {
                Some(code) => format!("{label} · {status} · exit {code}"),
                None => format!("{label} · {status}"),
            });
        }
    }
    if value.get("type").and_then(Value::as_str) == Some("assistant") {
        if let Some(blocks) = value.pointer("/message/content").and_then(Value::as_array) {
            for block in blocks {
                if block.get("type").and_then(Value::as_str) == Some("tool_use") {
                    let name = block.get("name").and_then(Value::as_str).unwrap_or("Tool");
                    let name: String = name
                        .chars()
                        .filter(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))
                        .take(80)
                        .collect();
                    summaries.push(format!("{name} · running"));
                }
            }
        }
    }
    summaries
}

#[cfg(windows)]
pub(crate) struct ProcessJob(usize);

#[cfg(windows)]
impl ProcessJob {
    pub(crate) fn attach(pid: u32) -> Result<Self, std::io::Error> {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
            SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        };
        use windows_sys::Win32::System::Threading::{
            OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE,
        };
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                return Err(std::io::Error::last_os_error());
            }
            let guard = Self(job as usize);
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            if SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                &limits as *const _ as *const std::ffi::c_void,
                std::mem::size_of_val(&limits) as u32,
            ) == 0
            {
                return Err(std::io::Error::last_os_error());
            }
            let process = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, pid);
            if process.is_null() {
                return Err(std::io::Error::last_os_error());
            }
            let assigned = AssignProcessToJobObject(job, process);
            let error = std::io::Error::last_os_error();
            CloseHandle(process);
            if assigned == 0 {
                return Err(error);
            }
            Ok(guard)
        }
    }
}

#[cfg(windows)]
impl Drop for ProcessJob {
    fn drop(&mut self) {
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(self.0 as _);
        }
    }
}

#[cfg(test)]
mod activity_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn activity_excludes_tool_payloads_and_private_reasoning() {
        let event = json!({"type":"item.completed","item":{"type":"command_execution","command":"secret","aggregated_output":"private","status":"failed","exit_code":1}});
        assert_eq!(
            activity_summaries(&event),
            vec!["Command · failed · exit 1"]
        );
        assert!(
            activity_summaries(&json!({"item":{"type":"reasoning","text":"private"}})).is_empty()
        );
        assert_eq!(
            activity_summaries(
                &json!({"type":"assistant","message":{"content":[{"type":"tool_use","name":"Read","input":{"path":"private"}},{"type":"thinking","thinking":"private"}]}})
            ),
            vec!["Read · running"]
        );
    }
}

#[cfg(test)]
mod restricted_review_tests {
    use super::*;

    #[test]
    fn ephemeral_codex_cannot_inherit_a_user_config_or_write_sandbox() {
        let mut cmd = Command::new("codex");
        review_flags(&mut cmd);
        let args: Vec<_> = cmd
            .as_std()
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert!(args.windows(2).any(|a| a == ["--sandbox", "read-only"]));
        for flag in [
            "--ephemeral",
            "--ignore-user-config",
            "mcp_servers={}",
            "features.apps=false",
            "features.shell_tool=false",
            "features.plugins=false",
        ] {
            assert!(args.iter().any(|a| a == flag));
        }
    }
}

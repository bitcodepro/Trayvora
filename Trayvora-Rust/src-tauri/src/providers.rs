use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::process::Stdio;
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};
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
    /// Image files passed to `codex exec --image`. Not sent over IPC.
    #[serde(skip)]
    pub images: Vec<std::path::PathBuf>,
}

/// Config overrides for Trayvora's own `codex exec` runs (C# CodexSession and AppServerConnection).
/// Login options are left to the CLI profile, which Trayvora uses for authentication.
const EXEC_CONFIG: [&str; 3] = [
    "web_search=\"disabled\"",
    "approval_policy=\"never\"",
    "model_provider=\"openai\"",
];

/// Codex features turned off for Trayvora's own Codex runs (C# CodexSession.DisabledFeatures).
/// Without `shell_tool` Codex cannot open files by path, so everything it must read is put into
/// the prompt ([`exec_prompt`]). Linked Codex Desktop chats keep their own features.
pub const DISABLED_FEATURES: [&str; 14] = [
    "shell_tool",
    "unified_exec",
    "hooks",
    "apps",
    "plugins",
    "remote_plugin",
    "computer_use",
    "browser_use",
    "in_app_browser",
    "multi_agent",
    "multi_agent_v2",
    "goals",
    "code_mode",
    "memories",
];

/// Arguments after the executable. The run is read-only: Codex may inspect the workspace and
/// attached files, but it cannot change them and never waits for an approval.
fn exec_args(request: &ProviderRequest) -> Vec<std::ffi::OsString> {
    let mut args: Vec<std::ffi::OsString> =
        vec!["exec".into(), "--sandbox".into(), "read-only".into()];
    for value in EXEC_CONFIG {
        args.push("-c".into());
        args.push(value.into());
    }
    for feature in DISABLED_FEATURES {
        args.push("--disable".into());
        args.push(feature.into());
    }
    if let Some(effort) = request
        .effort
        .as_deref()
        .filter(|effort| crate::codex_desktop::CODEX_EFFORTS.contains(effort))
    {
        args.push("-c".into());
        args.push(format!("model_reasoning_effort=\"{effort}\"").into());
    }
    for image in &request.images {
        // `--image` accepts several comma-separated values; the `=` form binds exactly one path.
        let mut arg = std::ffi::OsString::from("--image=");
        arg.push(image);
        args.push(arg);
    }
    if let Some(id) = &request.session_id {
        args.push("resume".into());
        args.push(id.into());
    }
    args.push("--json".into());
    if let Some(model) = request.model.as_deref().filter(|s| !s.is_empty()) {
        args.push("--model".into());
        args.push(model.into());
    }
    args.push("-".into());
    args
}

/// The one prompt `codex exec` reads: the message, then each attached text file in full within
/// the 4,000,000-character budget (C# CodexSession.AttachmentInput). Trayvora's own Codex has no
/// shell to open a file by its path. Images go through `--image` instead.
pub fn exec_prompt(message: &str, files: &[crate::codex_desktop::TurnAttachment]) -> String {
    let texts: Vec<_> = files.iter().filter(|file| !file.image).cloned().collect();
    let mut prompt = message.to_owned();
    for item in crate::codex_desktop::attachment_input(&texts) {
        if let Some(text) = item.get("text").and_then(Value::as_str) {
            prompt.push_str("\n\n");
            prompt.push_str(text);
        }
    }
    prompt
}

/// Image paths that `codex exec --image` can take unambiguously.
pub fn exec_image(path: &std::path::Path) -> bool {
    path.is_absolute() && !path.to_string_lossy().contains(',')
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
    if isolated {
        if request.session_id.is_some() {
            return Err("An isolated review cannot resume an existing Codex chat.".into());
        }
        command.arg("exec");
        review_flags(&mut command);
        command.arg("--json");
        if let Some(model) = request.model.as_deref().filter(|s| !s.is_empty()) {
            command.args(["--model", model]);
        }
        if let Some(effort) = request
            .effort
            .as_deref()
            .filter(|effort| crate::codex_desktop::CODEX_EFFORTS.contains(effort))
        {
            command.args(["-c", &format!("model_reasoning_effort=\"{effort}\"")]);
        }
        command.arg("-");
    } else {
        command.args(exec_args(&request));
    }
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
    let mut lines = crate::codex_desktop::JsonLineReader::new(
        BufReader::new(stdout),
        crate::codex_desktop::MAX_PROTOCOL_LINE,
    );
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
                let line = match line {
                    Ok(Some(line)) => line,
                    Ok(None) => break,
                    // An unfinished last line carries no complete event; the exit status decides.
                    Err(crate::codex_desktop::LineError::Truncated) => break,
                    Err(error) => {
                        terminate(&mut child).await;
                        errors.abort();
                        writer.abort();
                        return Err(error.to_string());
                    }
                };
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
    native_candidate(cli_candidates(configured, false))
        .ok_or_else(|| "Select the native codex.exe in Settings to connect to Codex.".into())
}

// App Server must run directly. Never stop at npm's launcher if a native
// installation follows it on PATH or in a bundled app.
fn native_candidate(candidates: Vec<std::path::PathBuf>) -> Option<std::path::PathBuf> {
    candidates.into_iter().find(|path| {
        let extension = path.extension().and_then(|name| name.to_str());
        let native = extension.is_some_and(|name| name.eq_ignore_ascii_case("exe"))
            || (!cfg!(windows) && extension.is_none());
        native && path.is_absolute() && path.is_file()
    })
}

fn cli_candidates(executable: &str, claude: bool) -> Vec<std::path::PathBuf> {
    use std::path::{Path, PathBuf};
    let specified = Path::new(executable);
    let mut candidates = Vec::new();
    if specified.is_absolute() {
        candidates.push(specified.to_path_buf());
    } else {
        // As in Trayvora Classic, VOICEAGENT_CODEX_EXE names codex.exe ahead of PATH.
        if !claude {
            if let Some(configured) = std::env::var_os("VOICEAGENT_CODEX_EXE")
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
            {
                candidates.push(configured);
            }
        }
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
            let home = PathBuf::from(home);
            candidates.push(home.join(".local/bin").join(if claude {
                "claude.exe"
            } else {
                "codex.exe"
            }));
            if claude && home.is_absolute() {
                // Claude Desktop bundles Claude Code under its own app data folder.
                candidates.extend(desktop_bundled_claude(
                    &home.join("AppData").join("Local").join("Claude-Data"),
                ));
            }
            if !claude && home.is_absolute() {
                // Like Trayvora Classic: the Codex app's own codex.exe, then the VS Code extension's.
                candidates.extend(codex_app_executables(installed_codex_apps()));
                candidates.extend(vscode_codex_executables(
                    &home.join(".vscode").join("extensions"),
                ));
            }
        }
    }
    candidates
}

pub(crate) fn cli_command(executable: &str, claude: bool) -> Result<Command, String> {
    use std::path::Path;
    for candidate in cli_candidates(executable, claude) {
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
            crate::codex_desktop::harden_child_env(&mut command);
            return Ok(command);
        }
        if extension.eq_ignore_ascii_case("bat") {
            continue;
        }
        let mut command = Command::new(candidate);
        crate::codex_desktop::harden_child_env(&mut command);
        return Ok(command);
    }
    Err(format!(
        "Could not find {}. Set its executable path in Settings.",
        if claude { "Claude Code" } else { "Codex" }
    ))
}

fn bundled_version(name: &str) -> Option<Vec<u32>> {
    let parts = name
        .split('.')
        .map(|part| part.parse::<u32>().ok())
        .collect::<Option<Vec<_>>>()?;
    (2..=4).contains(&parts.len()).then_some(parts)
}

/// Claude Code copies bundled with Claude Desktop:
/// `Claude-Data\<package>\claude-code\<version>\<build>\claude.exe`, newest version first.
pub(crate) fn desktop_bundled_claude(root: &std::path::Path) -> Vec<std::path::PathBuf> {
    let folders = |path: &std::path::Path| {
        std::fs::read_dir(path)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
            .map(|entry| entry.path())
            .collect::<Vec<_>>()
    };
    let mut versions = folders(root)
        .into_iter()
        .map(|package| package.join("claude-code"))
        .filter(|folder| folder.is_dir())
        .flat_map(|folder| folders(&folder))
        .filter_map(|folder| {
            let version = bundled_version(folder.file_name()?.to_str()?)?;
            Some((version, folder))
        })
        .collect::<Vec<_>>();
    versions.sort_by(|a, b| b.0.cmp(&a.0));
    versions
        .into_iter()
        .flat_map(|(_, folder)| {
            let mut builds = folders(&folder);
            builds.sort();
            builds
        })
        .map(|build| build.join("claude.exe"))
        .filter(|path| path.is_file())
        .collect()
}

/// codex.exe inside installed Codex app packages (`OpenAI.Codex_<version>_…`), newest first.
fn codex_app_executables(packages: Vec<(String, std::path::PathBuf)>) -> Vec<std::path::PathBuf> {
    let mut versions = packages
        .into_iter()
        .filter_map(|(name, folder)| {
            let version = bundled_version(name.split('_').nth(1)?)?;
            Some((version, folder))
        })
        .collect::<Vec<_>>();
    versions.sort_by(|a, b| b.0.cmp(&a.0));
    versions
        .into_iter()
        .map(|(_, folder)| folder.join("app").join("resources").join("codex.exe"))
        .collect()
}

/// codex.exe bundled with the Codex extension for VS Code (`openai.chatgpt-<version>-…`), newest
/// first.
fn vscode_codex_executables(extensions: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut versions = std::fs::read_dir(extensions)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let version = name
                .strip_prefix("openai.chatgpt-")
                .and_then(|rest| rest.split('-').next())
                .and_then(bundled_version)?;
            Some((version, entry.path()))
        })
        .collect::<Vec<_>>();
    versions.sort_by(|a, b| b.0.cmp(&a.0));
    versions
        .into_iter()
        .map(|(_, folder)| folder.join("bin").join("windows-x86_64").join("codex.exe"))
        .collect()
}

/// Installed Codex app packages and their folders, from the current user's package repository
/// (C# PortableEnvironment.CodexAppCandidates).
#[cfg(windows)]
fn installed_codex_apps() -> Vec<(String, std::path::PathBuf)> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
        RRF_RT_REG_SZ,
    };
    const PACKAGES: &str = r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\Repository\Packages";
    let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let mut key: HKEY = null_mut();
    let path = wide(PACKAGES);
    if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, path.as_ptr(), 0, KEY_READ, &mut key) } != 0 {
        return Vec::new();
    }
    let value = wide("PackageRootFolder");
    let mut packages = Vec::new();
    for index in 0.. {
        let mut name = [0u16; 512];
        let mut length = name.len() as u32;
        let listed = unsafe {
            RegEnumKeyExW(
                key,
                index,
                name.as_mut_ptr(),
                &mut length,
                null(),
                null_mut(),
                null_mut(),
                null_mut(),
            )
        };
        if listed != 0 {
            break;
        }
        let name = String::from_utf16_lossy(&name[..length as usize]);
        if !name.to_ascii_lowercase().starts_with("openai.codex_") {
            continue;
        }
        let mut folder = [0u16; 1024];
        let mut bytes = std::mem::size_of_val(&folder) as u32;
        let subkey = wide(&name);
        let read = unsafe {
            RegGetValueW(
                key,
                subkey.as_ptr(),
                value.as_ptr(),
                RRF_RT_REG_SZ,
                null_mut(),
                folder.as_mut_ptr().cast(),
                &mut bytes,
            )
        };
        if read == 0 {
            let size = (bytes as usize / 2).saturating_sub(1);
            packages.push((
                name,
                std::path::PathBuf::from(String::from_utf16_lossy(&folder[..size])),
            ));
        }
    }
    unsafe { RegCloseKey(key) };
    packages
}

#[cfg(not(windows))]
fn installed_codex_apps() -> Vec<(String, std::path::PathBuf)> {
    Vec::new()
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
    #[test]
    fn native_search_skips_npm_wrappers_even_if_they_are_first() {
        let folder = tempfile::tempdir().unwrap();
        let shim = folder.path().join("codex.cmd");
        let script = folder.path().join("codex.ps1");
        let exe = folder.path().join("codex.EXE");
        for path in [&shim, &script, &exe] {
            std::fs::write(path, b"fixture").unwrap();
        }
        let mut candidates = vec![shim, script, folder.path().join("absent.exe")];
        assert!(native_candidate(candidates.clone()).is_none());
        candidates.push(exe.clone());
        assert_eq!(native_candidate(candidates), Some(exe));
    }

    #[test]
    fn finds_codex_in_the_codex_app_and_the_vs_code_extension_newest_first() {
        let apps = super::codex_app_executables(vec![
            ("OpenAI.Codex_26.1111.5.0_x64__abc".into(), "old".into()),
            ("OpenAI.Codex_26.1209.2770.0_x64__abc".into(), "new".into()),
            ("OpenAI.Codex_broken".into(), "broken".into()),
        ]);
        let resources = std::path::Path::new("app")
            .join("resources")
            .join("codex.exe");
        assert_eq!(
            apps,
            vec![
                std::path::Path::new("new").join(&resources),
                std::path::Path::new("old").join(&resources)
            ]
        );
        let extensions = tempfile::tempdir().unwrap();
        for name in [
            "openai.chatgpt-26.1106.51428-win32-x64",
            "openai.chatgpt-26.212.1-win32-x64",
            "openai.chatgpt-latest",
            "other.extension-99.0.0",
        ] {
            std::fs::create_dir(extensions.path().join(name)).unwrap();
        }
        let found = super::vscode_codex_executables(extensions.path());
        let bundled = std::path::Path::new("bin")
            .join("windows-x86_64")
            .join("codex.exe");
        assert_eq!(
            found,
            vec![
                extensions
                    .path()
                    .join("openai.chatgpt-26.1106.51428-win32-x64")
                    .join(&bundled),
                extensions
                    .path()
                    .join("openai.chatgpt-26.212.1-win32-x64")
                    .join(&bundled)
            ]
        );
    }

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
    #[test]
    fn desktop_bundled_claude_prefers_the_newest_numeric_version() {
        let root = tempfile::tempdir().unwrap();
        let place = |package: &str, version: &str, build: &str| {
            let folder = root
                .path()
                .join(package)
                .join("claude-code")
                .join(version)
                .join(build);
            std::fs::create_dir_all(&folder).unwrap();
            // Placeholder file only; it is never started.
            std::fs::write(folder.join("claude.exe"), b"").unwrap();
            folder.join("claude.exe")
        };
        let old = place("package-a", "2.9.1", "build");
        let newest = place("package-b", "2.10.0", "build");
        place("package-a", "latest", "build");
        std::fs::create_dir_all(
            root.path()
                .join("package-c")
                .join("claude-code")
                .join("3.0.0")
                .join("empty"),
        )
        .unwrap();
        assert_eq!(desktop_bundled_claude(root.path()), vec![newest, old]);
        assert!(desktop_bundled_claude(&root.path().join("missing")).is_empty());
        assert_eq!(bundled_version("1.2.3.4"), Some(vec![1, 2, 3, 4]));
        assert_eq!(bundled_version("1"), None);
        assert_eq!(bundled_version("1.2-beta"), None);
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
                images: vec![],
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

    fn request(session: Option<&str>, images: Vec<std::path::PathBuf>) -> ProviderRequest {
        ProviderRequest {
            provider: "codex".into(),
            executable: None,
            workspace: None,
            session_id: session.map(str::to_owned),
            prompt: "hello".into(),
            model: Some("gpt-test".into()),
            effort: None,
            images,
        }
    }

    fn strings(args: Vec<std::ffi::OsString>) -> Vec<String> {
        args.into_iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn exec_runs_read_only_with_trayvora_config_and_images() {
        let image = std::env::temp_dir().join("shot.png");
        let args = strings(exec_args(&request(None, vec![image.clone()])));
        let mut expected = vec![
            "exec".to_owned(),
            "--sandbox".into(),
            "read-only".into(),
            "-c".into(),
            "web_search=\"disabled\"".into(),
            "-c".into(),
            "approval_policy=\"never\"".into(),
            "-c".into(),
            "model_provider=\"openai\"".into(),
        ];
        for feature in DISABLED_FEATURES {
            expected.extend(["--disable".to_owned(), feature.to_owned()]);
        }
        expected.extend([
            format!("--image={}", image.display()),
            "--json".into(),
            "--model".into(),
            "gpt-test".into(),
            "-".into(),
        ]);
        assert_eq!(args, expected);
        let resumed = strings(exec_args(&request(Some("thread-1"), vec![])));
        let resume = resumed.iter().position(|arg| arg == "resume").unwrap();
        assert_eq!(resumed[resume + 1], "thread-1");
        // Options of `exec` precede the `resume` subcommand; the prompt is read from stdin.
        assert!(resumed.iter().position(|arg| arg == "--sandbox").unwrap() < resume);
        assert_eq!(resumed.last().map(String::as_str), Some("-"));
        assert!(exec_image(&image));
        assert!(!exec_image(std::path::Path::new("relative.png")));
        assert!(!exec_image(&std::env::temp_dir().join("a,b.png")));
    }

    #[test]
    fn exec_passes_the_chosen_codex_reasoning_effort_as_config() {
        let mut chosen = request(Some("thread-1"), vec![]);
        chosen.effort = Some("high".into());
        let args = strings(exec_args(&chosen));
        let config = args
            .iter()
            .position(|arg| arg == "model_reasoning_effort=\"high\"")
            .unwrap();
        assert_eq!(args[config - 1], "-c");
        assert!(config < args.iter().position(|arg| arg == "resume").unwrap());
        chosen.effort = Some("extreme\"".into());
        assert!(!strings(exec_args(&chosen))
            .iter()
            .any(|arg| arg.starts_with("model_reasoning_effort")));
    }

    #[test]
    fn exec_disables_every_codex_feature_trayvora_turns_off() {
        // The same list as C# CodexSession.DisabledFeatures.
        let expected = [
            "shell_tool",
            "unified_exec",
            "hooks",
            "apps",
            "plugins",
            "remote_plugin",
            "computer_use",
            "browser_use",
            "in_app_browser",
            "multi_agent",
            "multi_agent_v2",
            "goals",
            "code_mode",
            "memories",
        ];
        assert_eq!(DISABLED_FEATURES, expected);
        for session in [None, Some("thread-1")] {
            let args = strings(exec_args(&request(session, vec![])));
            for feature in expected {
                assert!(
                    args.windows(2)
                        .any(|pair| pair[0] == "--disable" && pair[1] == feature),
                    "{feature}"
                );
            }
            let resume = args.iter().position(|arg| arg == "resume");
            let last_disable = args.iter().rposition(|arg| arg == "--disable").unwrap();
            assert!(resume.is_none_or(|resume| last_disable < resume));
        }
    }

    #[test]
    fn exec_prompt_includes_text_files_whole_and_leaves_images_to_image_arguments() {
        let folder = tempfile::tempdir().unwrap();
        let notes = folder.path().join("notes.txt");
        std::fs::write(&notes, "First line\nLAST LINE").unwrap();
        let image = folder.path().join("shot.png");
        std::fs::write(&image, b"\x89PNG").unwrap();
        let files = [
            crate::codex_desktop::TurnAttachment {
                name: "notes.txt".into(),
                path: notes,
                image: false,
            },
            crate::codex_desktop::TurnAttachment {
                name: "shot.png".into(),
                path: image,
                image: true,
            },
        ];
        let prompt = exec_prompt("Check this", &files);
        assert!(prompt.starts_with("Check this\n\nAttached file notes.txt (full content"));
        assert!(prompt.ends_with("First line\nLAST LINE"));
        assert!(!prompt.contains("shot.png"));
        assert_eq!(exec_prompt("Plain", &[]), "Plain");
    }

    #[test]
    fn cli_children_do_not_inherit_api_credentials() {
        let folder = tempfile::tempdir().unwrap();
        let executable = folder.path().join("codex.exe");
        std::fs::write(&executable, b"fixture").unwrap();
        let command = cli_command(executable.to_str().unwrap(), false).unwrap();
        let removed: Vec<_> = command
            .as_std()
            .get_envs()
            .filter(|(_, value)| value.is_none())
            .map(|(name, _)| name.to_string_lossy().into_owned())
            .collect();
        for name in crate::codex_desktop::REMOVED_CHILD_ENV {
            assert!(removed.iter().any(|entry| entry == name), "{name}");
        }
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

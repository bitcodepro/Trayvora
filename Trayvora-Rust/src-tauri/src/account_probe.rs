use serde::Serialize;
use serde_json::{json, Value};
use std::{
    path::Path,
    process::Stdio,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::io::AsyncReadExt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AccountState {
    Checking,
    SignedIn,
    SignInRequired,
    Unavailable,
    Unknown,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountStatus {
    pub state: AccountState,
    pub summary: String,
}
fn status(state: AccountState, summary: &str) -> AccountStatus {
    AccountStatus {
        state,
        summary: summary.into(),
    }
}
fn unknown() -> AccountStatus {
    status(
        AccountState::Unknown,
        "Could not verify sign-in. Try checking again.",
    )
}
pub async fn probe(
    agent: &str,
    transport: &str,
    executable: Option<&str>,
    profile: Option<&Path>,
    workspace: &Path,
) -> AccountStatus {
    if !matches!(agent, "codex" | "claude") || !matches!(transport, "local" | "desktop") {
        return unknown();
    }
    if !workspace.is_absolute()
        || !workspace.is_dir()
        || profile.is_some_and(|path| !path.is_absolute())
    {
        return status(
            AccountState::Unknown,
            "Choose an existing workspace and absolute profile directory.",
        );
    }
    if transport == "desktop" {
        if agent != "codex" {
            return unknown();
        }
        let executable = match crate::providers::native_codex(executable) {
            Ok(path) => path,
            Err(_) => return status(AccountState::Unavailable, "Codex executable was not found."),
        };
        return match tokio::time::timeout(Duration::from_secs(12), async {
            let mut client = crate::codex_desktop::Client::connect(&executable, profile).await?;
            let result = client
                .request("account/read", json!({"refreshToken":false}))
                .await;
            client.close().await;
            result
        })
        .await
        {
            Ok(Ok(value)) => parse_codex_response(&value),
            _ => unknown(),
        };
    }
    let mut command = match crate::providers::cli_command(
        executable
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or(agent),
        agent == "claude",
    ) {
        Ok(command) => command,
        Err(_) => return status(AccountState::Unavailable, "Agent executable was not found."),
    };
    if agent == "claude" {
        command.args(["auth", "status", "--json"]);
    } else {
        command.args(["login", "status"]);
    }
    command
        .current_dir(workspace)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(profile) = profile {
        command.env(
            if agent == "claude" {
                "CLAUDE_CONFIG_DIR"
            } else {
                "CODEX_HOME"
            },
            profile,
        );
    }
    #[cfg(windows)]
    command.creation_flags(0x08000000);
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            return if error.kind() == std::io::ErrorKind::NotFound {
                status(AccountState::Unavailable, "Agent executable was not found.")
            } else {
                unknown()
            };
        }
    };
    let Some(stdout) = child.stdout.take() else {
        return unknown();
    };
    let Some(stderr) = child.stderr.take() else {
        return unknown();
    };
    let operation = async {
        let mut out = Vec::new();
        let mut err = Vec::new();
        let mut out_reader = stdout.take(65_537);
        let mut err_reader = stderr.take(65_537);
        tokio::try_join!(
            out_reader.read_to_end(&mut out),
            err_reader.read_to_end(&mut err)
        )
        .map_err(|_| ())?;
        if out.len() > 65_536 || err.len() > 65_536 {
            return Err(());
        }
        let code = child.wait().await.map_err(|_| ())?.code().ok_or(())?;
        Ok((code, out, err))
    };
    let result = tokio::time::timeout(Duration::from_secs(10), operation).await;
    match result {
        Ok(Ok((code, out, err))) => {
            if agent == "claude" {
                parse_claude(
                    code,
                    &String::from_utf8_lossy(&out),
                    SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map_or(0, |time| time.as_secs()),
                )
            } else {
                let output = format!(
                    "{}\n{}",
                    String::from_utf8_lossy(&out),
                    String::from_utf8_lossy(&err)
                );
                parse_codex_cli(code, &output)
            }
        }
        _ => {
            #[cfg(windows)]
            if let Some(pid) = child.id() {
                let mut kill = tokio::process::Command::new("taskkill");
                kill.args(["/PID", &pid.to_string(), "/T", "/F"])
                    .creation_flags(0x08000000);
                let _ = tokio::time::timeout(Duration::from_secs(2), kill.output()).await;
            }
            let _ = child.kill().await;
            unknown()
        }
    }
}
pub fn parse_codex_cli(code: i32, output: &str) -> AccountStatus {
    if output.len() > 131_073 {
        return unknown();
    }
    let lines: Vec<&str> = output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    if code == 0
        && lines.iter().any(|line| {
            *line == "Logged in using ChatGPT"
                || *line == "Logged in using an API key"
                || line
                    .strip_prefix("Logged in using an API key - ")
                    .is_some_and(|key| !key.is_empty() && !key.chars().any(char::is_whitespace))
        })
    {
        return status(AccountState::SignedIn, "Codex is signed in.");
    }
    if code != 0
        && lines.iter().any(|line| {
            line.eq_ignore_ascii_case("Not logged in") || line.eq_ignore_ascii_case("Not signed in")
        })
    {
        status(
            AccountState::SignInRequired,
            "Sign in to the selected Codex profile.",
        )
    } else {
        unknown()
    }
}
pub fn parse_codex_response(value: &Value) -> AccountStatus {
    if value
        .get("requiresOpenaiAuth")
        .and_then(Value::as_bool)
        .is_none()
    {
        return unknown();
    }
    match value.get("account") {
        Some(Value::Object(account)) => {
            if matches!(
                account.get("type").and_then(Value::as_str),
                Some("chatgpt" | "apiKey")
            ) {
                status(
                    AccountState::SignedIn,
                    "The selected Codex profile is signed in.",
                )
            } else {
                unknown()
            }
        }
        Some(Value::Null) => match value.get("requiresOpenaiAuth").and_then(Value::as_bool) {
            Some(true) => status(
                AccountState::SignInRequired,
                "Sign in to the selected Codex Desktop profile.",
            ),
            Some(false) => status(
                AccountState::SignedIn,
                "This Codex provider does not require OpenAI sign-in.",
            ),
            None => unknown(),
        },
        _ => unknown(),
    }
}
pub fn parse_claude(code: i32, output: &str, now: u64) -> AccountStatus {
    if output.len() > 65_536 {
        return unknown();
    }
    let Some(start) = output.find('{') else {
        return unknown();
    };
    let Ok(value) = serde_json::from_str::<Value>(&output[start..]) else {
        return unknown();
    };
    match value.get("loggedIn").and_then(Value::as_bool) {
        Some(false) => status(
            AccountState::SignInRequired,
            "Sign in to the selected Claude profile.",
        ),
        Some(true) if code == 0 => {
            if let Some(expiry) = value.get("loginExpiresAt") {
                let until = expiry.as_str().and_then(timestamp);
                match until {
                    Some(until) if until <= now => {
                        return status(
                            AccountState::SignInRequired,
                            "Claude sign-in expired. Sign in again.",
                        )
                    }
                    None if !expiry.is_null() => return unknown(),
                    _ => {}
                }
            }
            status(
                AccountState::SignedIn,
                "The selected Claude profile is signed in.",
            )
        }
        _ => unknown(),
    }
}
fn timestamp(value: &str) -> Option<u64> {
    let (date, time) = value.split_once('T')?;
    let date: Vec<i64> = date
        .split('-')
        .map(str::parse)
        .collect::<Result<_, _>>()
        .ok()?;
    if date.len() != 3 {
        return None;
    }
    let (mut year, month, day) = (date[0], date[1], date[2]);
    if !(1..=9999).contains(&year) || !(1..=12).contains(&month) {
        return None;
    }
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        2 => {
            if leap {
                29
            } else {
                28
            }
        }
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    if !(1..=days).contains(&day) {
        return None;
    }
    let zone = time.find(['Z', '+', '-'])?;
    let clock: Vec<i64> = time[..zone]
        .split(':')
        .map(|part| part.split('.').next()?.parse().ok())
        .collect::<Option<_>>()?;
    if clock.len() != 3
        || !(0..=23).contains(&clock[0])
        || !(0..=59).contains(&clock[1])
        || !(0..=59).contains(&clock[2])
    {
        return None;
    }
    let offset = if &time[zone..] == "Z" {
        0
    } else {
        let parts: Vec<i64> = time[zone + 1..]
            .split(':')
            .map(str::parse)
            .collect::<Result<_, _>>()
            .ok()?;
        if parts.len() != 2 || !(0..=23).contains(&parts[0]) || !(0..=59).contains(&parts[1]) {
            return None;
        }
        (parts[0] * 3600 + parts[1] * 60) * if time.as_bytes()[zone] == b'-' { -1 } else { 1 }
    };
    year -= if month <= 2 { 1 } else { 0 };
    let era = year.div_euclid(400);
    let y = year - era * 400;
    let m = month + if month > 2 { -3 } else { 9 };
    let days = era * 146097 + y * 365 + y / 4 - y / 100 + (153 * m + 2) / 5 + day - 1 - 719468;
    u64::try_from(days * 86400 + clock[0] * 3600 + clock[1] * 60 + clock[2] - offset).ok()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn claude_explicit_false_prefixed_json_and_expiry() {
        assert_eq!(
            parse_claude(0, r#"{"loggedIn":false}"#, 0).state,
            AccountState::SignInRequired
        );
        assert_eq!(
            parse_claude(0, "CLI notice\n{\"loggedIn\":true}", 0).state,
            AccountState::SignedIn
        );
        let output =
            r#"{"loggedIn":true,"email":"secret","loginExpiresAt":"2026-01-01T00:00:00Z"}"#;
        let state = parse_claude(0, output, timestamp("2026-02-01T00:00:00Z").unwrap());
        assert_eq!(state.state, AccountState::SignInRequired);
        assert!(!state.summary.contains("secret"));
        assert_eq!(
            parse_claude(0, r#"{"loggedIn":true,"loginExpiresAt":"nonsense"}"#, 0).state,
            AccountState::Unknown
        );
        assert_eq!(parse_claude(0, "broken", 0).state, AccountState::Unknown);
    }
    #[test]
    fn codex_account_read_requires_authoritative_fields() {
        assert_eq!(
            parse_codex_response(
                &json!({"account":{"type":"chatgpt","email":"secret"},"requiresOpenaiAuth":true})
            )
            .state,
            AccountState::SignedIn
        );
        assert_eq!(
            parse_codex_response(&json!({"account":null,"requiresOpenaiAuth":true})).state,
            AccountState::SignInRequired
        );
        assert_eq!(
            parse_codex_response(&json!({"account":null,"requiresOpenaiAuth":false})).state,
            AccountState::SignedIn
        );
        assert_eq!(
            parse_codex_response(&json!({"account":null})).state,
            AccountState::Unknown
        );
        assert_eq!(
            parse_codex_response(&json!({"account":{"type":"unknown"},"requiresOpenaiAuth":true}))
                .state,
            AccountState::Unknown
        );
    }
    #[test]
    fn timestamps_validate_calendar_and_zone() {
        assert_eq!(
            timestamp("2026-01-01T01:30:00+01:30"),
            timestamp("2026-01-01T00:00:00Z")
        );
        assert!(timestamp("2026-02-30T00:00:00Z").is_none());
        assert_eq!(
            parse_codex_cli(1, "Not logged in").state,
            AccountState::SignInRequired
        );
        assert_eq!(
            parse_codex_cli(1, "unrelated failure").state,
            AccountState::Unknown
        );
    }
}

#[cfg(test)]
mod truthful_cli_tests {
    use super::*;
    #[test]
    fn codex_exit_zero_requires_an_official_authentication_summary() {
        assert_eq!(parse_codex_cli(0, "").state, AccountState::Unknown);
        assert_eq!(
            parse_codex_cli(0, "Some unrelated success").state,
            AccountState::Unknown
        );
        assert_eq!(
            parse_codex_cli(0, "Not logged in").state,
            AccountState::Unknown
        );
        assert_eq!(
            parse_codex_cli(0, "Logged in using ChatGPT").state,
            AccountState::SignedIn
        );
        assert_eq!(
            parse_codex_cli(1, "Logged in using ChatGPT").state,
            AccountState::Unknown
        );
        let result = parse_codex_cli(0, "Logged in using an API key - sk-secret");
        assert_eq!(result.state, AccountState::SignedIn);
        assert!(!result.summary.contains("sk-secret"));
        assert_eq!(
            parse_codex_cli(1, "Error message quoting Not logged in").state,
            AccountState::Unknown
        );
    }
    #[test]
    fn malformed_app_server_response_is_unknown() {
        assert_eq!(
            parse_codex_response(&json!({"account":{"type":"apiKey"}})).state,
            AccountState::Unknown
        );
        assert_eq!(
            parse_codex_response(&json!({"account":{"type":"apiKey"},"requiresOpenaiAuth":true}))
                .state,
            AccountState::SignedIn
        );
        assert_eq!(
            parse_codex_response(&json!({"account":null,"requiresOpenaiAuth":"false"})).state,
            AccountState::Unknown
        );
    }
}

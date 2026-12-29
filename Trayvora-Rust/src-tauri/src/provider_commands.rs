use serde::Serialize;
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{io::AsyncReadExt, process::Command as Process};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Suggestion {
    pub command: String,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Help,
    Resume,
    Choices(&'static str),
    SetModel(Option<String>),
    SetEffort(Option<String>),
    Mcp,
    Status,
    Plugins,
    Version,
    CliHelp,
}
pub(crate) const EFFORT: &[&str] = &["auto", "low", "medium", "high", "xhigh", "max"];
pub const CODEX_EFFORT: &[&str] = &["auto", "none", "minimal", "low", "medium", "high", "xhigh"];
pub(crate) const CLAUDE_MODELS: &[&str] = &["auto", "haiku", "sonnet", "opus"];

fn known(agent: &str) -> bool {
    matches!(agent, "codex" | "claude")
}
fn menu(agent: &str) -> Vec<(&'static str, &'static str)> {
    if !known(agent) {
        return vec![];
    }
    let mut items = vec![
        ("/mcp", "MCP servers for this profile and workspace"),
        ("/resume", "Choose an existing chat"),
        ("/status", "Check sign-in"),
        ("/version", "Installed CLI version"),
        ("/help", "Trayvora command help"),
        ("/cli-help", "Installed CLI help"),
    ];
    items.extend([
        ("/effort", "Choose reasoning effort"),
        ("/model", "Choose a model"),
    ]);
    if agent == "claude" {
        items.push(("/plugins", "List installed plugins"));
    }
    items
}
pub fn suggestions(agent: &str, input: &str) -> Vec<Suggestion> {
    if !known(agent) {
        return vec![];
    }
    let input = input.trim_start().to_ascii_lowercase();
    let choices = if input.starts_with("/effort ") {
        Some(("/effort", EFFORT))
    } else if input.starts_with("/model ") {
        Some(("/model", CLAUDE_MODELS))
    } else {
        None
    };
    if let Some((command, values)) = choices {
        let values = match (agent, command) {
            ("codex", "/effort") => CODEX_EFFORT,
            ("codex", "/model") => &["auto"][..],
            _ => values,
        };
        return values
            .iter()
            .map(|value| Suggestion {
                command: format!("{command} {value}"),
                description: if *value == "auto" {
                    "CLI default".into()
                } else {
                    value.to_string()
                },
            })
            .filter(|item| item.command.starts_with(&input))
            .collect();
    }
    menu(agent)
        .into_iter()
        .filter(|(command, _)| input.is_empty() || command.starts_with(&input))
        .map(|(command, description)| Suggestion {
            command: command.into(),
            description: description.into(),
        })
        .collect()
}
pub fn parse(agent: &str, input: &str) -> Result<Command, String> {
    if !known(agent) {
        return Err("Choose Codex or Claude.".into());
    }
    let words: Vec<&str> = input.split_whitespace().collect();
    if words.is_empty() || words.len() > 2 {
        return Err("Choose a supported slash command.".into());
    }
    if words.len() == 2 {
        let value = if agent == "codex" && words[0] == "/model" {
            words[1].to_owned()
        } else {
            words[1].to_ascii_lowercase()
        };
        return match (agent, words[0]) {
            (_, "/effort")
                if (if agent == "claude" {
                    EFFORT
                } else {
                    CODEX_EFFORT
                })
                .contains(&value.as_str()) =>
            {
                Ok(Command::SetEffort((value != "auto").then_some(value)))
            }
            ("claude", "/model") if CLAUDE_MODELS.contains(&value.as_str()) => {
                Ok(Command::SetModel((value != "auto").then_some(value)))
            }
            ("codex", "/model")
                if value == "auto"
                    || (value.len() <= 128
                        && !value.starts_with('-')
                        && value
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"-_.:/".contains(&b))) =>
            {
                Ok(Command::SetModel((value != "auto").then_some(value)))
            }
            _ => Err("Choose one of the offered command values.".into()),
        };
    }
    match words[0] {
        "/help" => Ok(Command::Help),
        "/resume" => Ok(Command::Resume),
        "/mcp" => Ok(Command::Mcp),
        "/status" => Ok(Command::Status),
        "/version" => Ok(Command::Version),
        "/cli-help" => Ok(Command::CliHelp),
        "/plugins" if agent == "claude" => Ok(Command::Plugins),
        "/effort" => Ok(Command::Choices("effort")),
        "/model" => Ok(Command::Choices("model")),
        _ => Err("Unknown command. Use /help.".into()),
    }
}
pub fn help(agent: &str) -> String {
    if !known(agent) {
        return "Choose Codex or Claude.".into();
    }
    menu(agent)
        .iter()
        .map(|(command, description)| format!("{command} — {description}"))
        .collect::<Vec<_>>()
        .join("\n")
}
pub async fn run(
    agent: &str,
    command: &Command,
    executable: Option<&str>,
    workspace: &Path,
    profile: Option<&Path>,
) -> Result<String, String> {
    if !known(agent) {
        return Err("Choose Codex or Claude.".into());
    }
    let args: &[&str] = match command {
        Command::Help => return Ok(help(agent)),
        Command::Mcp if agent == "codex" => &["mcp", "list", "--json"],
        Command::Mcp => &["mcp", "list"],
        Command::Status if agent == "codex" => &["login", "status"],
        Command::Status => &["auth", "status", "--json"],
        Command::Plugins if agent == "claude" => &["plugin", "list"],
        Command::Version => &["--version"],
        Command::CliHelp => &["--help"],
        _ => return Err("This command is handled by the chat or session settings.".into()),
    };
    if !workspace.is_absolute() || !workspace.is_dir() {
        return Err("Choose an existing absolute workspace.".into());
    }
    if profile.is_some_and(|path| !path.is_absolute()) {
        return Err("Choose an absolute profile directory.".into());
    }
    let mut child_command = crate::providers::cli_command(
        executable
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or(agent),
        agent == "claude",
    )?;
    child_command
        .args(args)
        .current_dir(workspace)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(profile) = profile {
        child_command.env(
            if agent == "claude" {
                "CLAUDE_CONFIG_DIR"
            } else {
                "CODEX_HOME"
            },
            profile,
        );
    }
    #[cfg(windows)]
    child_command.creation_flags(0x08000000);
    let mut child = child_command
        .spawn()
        .map_err(|error| format!("Could not start {agent}: {error}"))?;
    let mut stdout = child.stdout.take().ok_or("CLI stdout unavailable")?;
    let mut stderr = child.stderr.take().ok_or("CLI stderr unavailable")?;
    let operation = async {
        let mut out = Vec::new();
        let mut err = Vec::new();
        let mut limited_stdout = (&mut stdout).take(128 * 1024 + 1);
        let mut limited_stderr = (&mut stderr).take(128 * 1024 + 1);
        tokio::try_join!(
            limited_stdout.read_to_end(&mut out),
            limited_stderr.read_to_end(&mut err)
        )
        .map_err(|error| error.to_string())?;
        if out.len() > 128 * 1024 || err.len() > 128 * 1024 {
            return Err("CLI output exceeds the 128 KiB limit.".into());
        }
        let status = child.wait().await.map_err(|error| error.to_string())?;
        Ok((
            status,
            String::from_utf8_lossy(&out).into_owned(),
            String::from_utf8_lossy(&err).into_owned(),
        ))
    };
    let result = tokio::time::timeout(Duration::from_secs(15), operation).await;
    let (status, out, err) = match result {
        Ok(Ok(value)) => value,
        error => {
            #[cfg(windows)]
            if let Some(pid) = child.id() {
                let mut kill = Process::new("taskkill");
                kill.args(["/PID", &pid.to_string(), "/T", "/F"])
                    .creation_flags(0x08000000);
                let _ = kill.output().await;
            }
            let _ = child.kill().await;
            return Err(match error {
                Ok(Err(error)) => error,
                _ => "CLI command timed out after 15 seconds.".into(),
            });
        }
    };
    if *command == Command::Status {
        let logged_in = if agent == "claude" {
            serde_json::from_str::<serde_json::Value>(&out)
                .ok()
                .and_then(|value| value.get("loggedIn").and_then(serde_json::Value::as_bool))
                .unwrap_or(false)
        } else {
            status.success()
        };
        return Ok(if status.success() && logged_in {
            format!("{agent} is signed in.")
        } else {
            format!(
                "{agent} could not confirm sign-in (exit {}).",
                status.code().unwrap_or(-1)
            )
        });
    }
    if *command == Command::Mcp {
        return Ok(mcp_output(agent, &out, status.success()));
    }
    if !status.success() {
        return Err(format!("CLI command failed: {}", redact(&err)));
    }
    Ok(redact(&out))
}
fn redact(text: &str) -> String {
    text.lines()
        .map(|line| {
            let lower = line.to_ascii_lowercase();
            if [
                "token",
                "secret",
                "password",
                "authorization",
                "api_key",
                "api-key",
                "sk-",
            ]
            .iter()
            .any(|key| lower.contains(key))
            {
                "[Sensitive line hidden]".into()
            } else {
                line.split_whitespace()
                    .map(|word| {
                        if word.contains("://") {
                            "[URL hidden]"
                        } else {
                            word
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(" ")
            }
        })
        .collect::<Vec<String>>()
        .join("\n")
}
fn mcp_output(agent: &str, output: &str, success: bool) -> String {
    let mut rows = Vec::new();
    if agent == "codex" {
        if let Ok(serde_json::Value::Array(servers)) = serde_json::from_str(output) {
            for server in servers {
                if let (Some(name), Some(enabled)) =
                    (server["name"].as_str(), server["enabled"].as_bool())
                {
                    rows.push(format!(
                        "{} · {}",
                        redact(name),
                        if enabled { "enabled" } else { "disabled" }
                    ));
                }
            }
        }
        let detail = if rows.is_empty() {
            if success {
                "No MCP servers configured."
            } else {
                "Could not read MCP configuration."
            }
            .to_owned()
        } else {
            rows.join("\n")
        };
        return format!("Codex profile/workspace MCP configuration\n{detail}");
    }
    for line in output.lines() {
        if let (Some((name, _)), Some((_, status))) =
            (line.split_once(": "), line.rsplit_once(" - "))
        {
            rows.push(format!("{} · {}", redact(name), redact(status)));
        }
    }
    if rows.is_empty() {
        if output.contains("No MCP servers") {
            "No MCP servers configured.".into()
        } else {
            "Claude returned no MCP server statuses.".into()
        }
    } else {
        rows.join("\n")
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn commands_cannot_execute_arbitrary_arguments() {
        for input in [
            "/mcp --config evil",
            "/status ; whoami",
            "/effort extreme",
            "/resume id",
            "/model --dangerous",
        ] {
            assert!(parse("claude", input).is_err());
        }
        assert!(parse("other", "/version").is_err());
        assert!(suggestions("other", "/").is_empty());
        assert_eq!(
            parse("claude", "/effort low").unwrap(),
            Command::SetEffort(Some("low".into()))
        );
        assert_eq!(
            parse("claude", "/model auto").unwrap(),
            Command::SetModel(None)
        );
        assert_eq!(
            parse("codex", "/effort low").unwrap(),
            Command::SetEffort(Some("low".into()))
        );
        assert!(parse("codex", "/effort max").is_err());
        assert_eq!(
            parse("codex", "/model auto").unwrap(),
            Command::SetModel(None)
        );
        assert!(parse("codex", "/model --dangerous").is_err());
    }
    #[test]
    fn suggestions_filter_and_keep_argument_choices() {
        assert_eq!(suggestions("claude", "/effort l")[0].command, "/effort low");
        assert_eq!(suggestions("claude", "/effort ").len(), EFFORT.len());
        assert_eq!(suggestions("claude", "/model ").len(), CLAUDE_MODELS.len());
        assert_eq!(suggestions("codex", "/stat")[0].command, "/status");
    }
    #[test]
    fn mcp_hides_config_urls_and_headers() {
        let text = mcp_output(
            "codex",
            r#"[{"name":"repo","enabled":true,"url":"https://secret","bearer_token":"credential"}]"#,
            true,
        );
        assert_eq!(
            text,
            "Codex profile/workspace MCP configuration\nrepo · enabled"
        );
        assert!(!redact("Authorization: Bearer abc\nurl https://private").contains("abc"));
    }
}

//! Normalization of provider-published tool events and public summaries.
use serde::{Deserialize, Serialize};
use serde_json::Value;
const DETAIL: usize = 4096;
const SUMMARY: usize = 8192;
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Activity {
    pub id: String,
    pub kind: String,
    pub label: String,
    pub status: String,
    pub command: Option<String>,
    pub output: Option<String>,
    pub error: Option<String>,
    pub exit_code: Option<i32>,
    pub summary: Option<String>,
    #[serde(default)]
    pub append: bool,
}
fn id(value: Option<&str>) -> Option<String> {
    value
        .filter(|value| {
            !value.is_empty()
                && value.len() <= 256
                && value
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ':' | '/'))
        })
        .map(str::to_owned)
}
fn string<'a>(value: &'a Value, field: &str) -> Option<&'a str> {
    value.get(field).and_then(Value::as_str)
}
fn state(value: Option<&str>) -> String {
    match value {
        Some("running" | "in_progress" | "inProgress") => "running",
        Some("completed" | "success") => "completed",
        Some("failed" | "error") => "failed",
        Some("cancelled" | "canceled" | "interrupted") => "cancelled",
        Some("declined" | "denied") => "declined",
        Some("pending" | "queued") => "pending",
        _ => "unknown",
    }
    .into()
}
fn basic(id: String, kind: &str, label: &str, status: String) -> Activity {
    Activity {
        id,
        kind: kind.into(),
        label: sanitize(label, 128),
        status,
        command: None,
        output: None,
        error: None,
        exit_code: None,
        summary: None,
        append: false,
    }
}
fn text_content(value: &Value) -> Option<String> {
    if let Some(text) = value.as_str() {
        return Some(sanitize(text, DETAIL));
    }
    let blocks = value.as_array()?;
    let mut text = String::new();
    for block in blocks.iter().take(8) {
        if string(block, "type") == Some("text") {
            if let Some(part) = string(block, "text") {
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(&sanitize(part, DETAIL));
            }
        }
    }
    (!text.is_empty()).then(|| sanitize(&text, DETAIL))
}
/// Remove terminal escapes and conservative credential-bearing lines before UI or persistence.
pub fn sanitize(text: &str, limit: usize) -> String {
    let mut cleaned = String::new();
    let mut chars = text.chars().take(65_536).peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            match chars.next() {
                Some('[') => {
                    for c in chars.by_ref() {
                        if ('\u{40}'..='\u{7e}').contains(&c) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    while let Some(c) = chars.next() {
                        if c == '\u{7}' {
                            break;
                        }
                        if c == '\u{1b}' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                _ => {}
            }
        } else if !c.is_control() || matches!(c, '\n' | '\t') {
            cleaned.push(c);
        }
    }
    let mut output = String::new();
    for (line_index, line) in cleaned.split('\n').enumerate() {
        if line_index > 0 {
            output.push('\n');
        }
        let lower = line.to_ascii_lowercase();
        let secret = [
            "authorization",
            "bearer ",
            "api_key",
            "api-key",
            "apikey",
            "access_token",
            "refresh_token",
            "password",
            "passwd",
            "client_secret",
            "private key",
            "signature",
            "sk-",
            "ghp_",
            "github_pat_",
            "akia",
            "credential",
            "token=",
            "token:",
        ]
        .iter()
        .any(|marker| lower.contains(marker));
        if secret || line.contains("://") {
            output.push_str("[Sensitive details hidden]");
        } else {
            for chunk in line.split_inclusive(char::is_whitespace) {
                let word = chunk.trim_end_matches(char::is_whitespace);
                let whitespace = &chunk[word.len()..];
                if word.len() > 48
                    && word.chars().all(|c| {
                        c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '/' | '+' | '=')
                    })
                {
                    output.push_str("[Long value hidden]");
                } else {
                    output.push_str(word);
                }
                output.push_str(whitespace);
            }
        }
        if output.len() > limit {
            break;
        }
    }
    if output.len() > limit {
        let mut end = limit.saturating_sub(3).min(output.len());
        while !output.is_char_boundary(end) {
            end -= 1;
        }
        output.truncate(end);
        if limit >= 3 {
            output.push('…');
        }
    }
    output
}
pub fn parse(provider: &str, event: &Value) -> Vec<Activity> {
    match provider {
        "codex" | "codex-desktop" => codex(event),
        "claude" => claude(event),
        _ => vec![],
    }
}
/// Commentary is an agent message outside the final answer. It is shown as a work-log step.
/// With `append`, `text` is a streamed delta that extends the step instead of replacing it.
pub fn commentary(item_id: &str, text: &str, completed: bool, append: bool) -> Option<Activity> {
    let item = id(Some(item_id))?;
    if text.is_empty() || (!append && text.trim().is_empty()) {
        return None;
    }
    let status = if completed { "completed" } else { "running" };
    let mut entry = basic(
        format!("commentary:{item}"),
        "summary",
        "Commentary",
        status.into(),
    );
    entry.summary = Some(sanitize(text, SUMMARY));
    entry.append = append;
    Some(entry)
}
fn plan(method: &str, params: &Value) -> Vec<Activity> {
    if method == "item/plan/delta" {
        let (Some(item), Some(delta)) = (id(string(params, "itemId")), string(params, "delta"))
        else {
            return vec![];
        };
        let mut entry = basic(format!("plan:{item}"), "plan", "Plan", "unknown".into());
        entry.summary = Some(sanitize(delta, SUMMARY));
        entry.append = true;
        return vec![entry];
    }
    let mut result = Vec::new();
    if let Some(explanation) = string(params, "explanation").filter(|text| !text.trim().is_empty())
    {
        let mut entry = basic(
            "plan:explanation".into(),
            "plan",
            "Plan update",
            "unknown".into(),
        );
        entry.summary = Some(sanitize(explanation, SUMMARY));
        result.push(entry);
    }
    if let Some(steps) = params.get("plan").and_then(Value::as_array) {
        for (position, step) in steps.iter().take(30).enumerate() {
            if let Some(task) = string(step, "step") {
                result.push(basic(
                    format!("plan:{position}"),
                    "plan",
                    &format!("Plan · {task}"),
                    state(string(step, "status")),
                ));
            }
        }
    }
    result
}
fn codex(event: &Value) -> Vec<Activity> {
    let method = string(event, "method").unwrap_or("");
    let params = event.get("params").unwrap_or(event);
    if matches!(method, "turn/plan/updated" | "item/plan/delta") {
        return plan(method, params);
    }
    if method == "item/reasoning/summaryTextDelta" {
        let Some(item) = id(string(params, "itemId")) else {
            return vec![];
        };
        let index = params
            .get("summaryIndex")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let Some(delta) = string(params, "delta") else {
            return vec![];
        };
        let mut entry = basic(
            format!("summary:{item}:{index}"),
            "summary",
            "Reasoning summary",
            "unknown".into(),
        );
        entry.summary = Some(sanitize(delta, SUMMARY));
        entry.append = true;
        return vec![entry];
    }
    if method == "item/commandExecution/outputDelta" {
        let Some(item) = id(string(params, "itemId")) else {
            return vec![];
        };
        let Some(delta) = string(params, "delta") else {
            return vec![];
        };
        let mut entry = basic(item, "command", "Command execution", "unknown".into());
        entry.output = Some(sanitize(delta, DETAIL));
        entry.append = true;
        return vec![entry];
    }
    if !matches!(method, "item/started" | "item/completed" | "") {
        return vec![];
    }
    let event_type = string(event, "type").unwrap_or("");
    if method.is_empty()
        && !matches!(
            event_type,
            "item.started" | "item.updated" | "item.completed"
        )
    {
        return vec![];
    }
    let Some(item) = params.get("item").or_else(|| event.get("item")) else {
        return vec![];
    };
    let Some(item_id) = id(string(item, "id")) else {
        return vec![];
    };
    let kind = string(item, "type").unwrap_or("");
    if kind == "reasoning" {
        let Some(summary) = item.get("summary").and_then(Value::as_array) else {
            return vec![];
        };
        return summary
            .iter()
            .take(16)
            .enumerate()
            .filter_map(|(index, part)| {
                let text = part.as_str().or_else(|| {
                    (string(part, "type") == Some("summary_text")
                        || string(part, "type") == Some("summaryText"))
                    .then(|| string(part, "text"))
                    .flatten()
                })?;
                let mut entry = basic(
                    format!("summary:{item_id}:{index}"),
                    "summary",
                    "Reasoning summary",
                    state(string(item, "status")),
                );
                entry.summary = Some(sanitize(text, SUMMARY));
                Some(entry)
            })
            .collect();
    }
    if kind == "plan" {
        let Some(text) = string(item, "text").filter(|text| !text.trim().is_empty()) else {
            return vec![];
        };
        let mut entry = basic(
            format!("plan:{item_id}"),
            "plan",
            "Plan",
            state(string(item, "status")),
        );
        entry.summary = Some(sanitize(text, SUMMARY));
        return vec![entry];
    }
    let (category, label) = match kind {
        "command_execution" | "commandExecution" => ("command", "Command execution"),
        "file_change" | "fileChange" => ("file", "File changes"),
        "mcp_tool_call" | "mcpToolCall" => ("tool", "MCP tool"),
        "dynamicToolCall" => ("tool", "Tool call"),
        "web_search" | "webSearch" => ("search", "Web search"),
        "imageView" => ("image", "Image view"),
        "imageGeneration" => ("image", "Image generation"),
        "collabAgentToolCall" => ("agent", "Agent tool"),
        _ => return vec![],
    };
    let mut entry = basic(item_id, category, label, state(string(item, "status")));
    if category == "command" {
        entry.command = item
            .get("command")
            .and_then(|command| {
                command
                    .as_str()
                    .map(|text| sanitize(text, DETAIL))
                    .or_else(|| {
                        command.as_array().map(|parts| {
                            parts
                                .iter()
                                .take(64)
                                .filter_map(Value::as_str)
                                .map(|part| sanitize(part, 256))
                                .collect::<Vec<_>>()
                                .join(" ")
                        })
                    })
            })
            .map(|text| sanitize(&text, DETAIL));
        entry.output = string(item, "aggregated_output")
            .or_else(|| string(item, "aggregatedOutput"))
            .map(|text| sanitize(text, DETAIL));
        entry.exit_code = item
            .get("exit_code")
            .or_else(|| item.get("exitCode"))
            .and_then(Value::as_i64)
            .and_then(|number| i32::try_from(number).ok());
    }
    if let Some(error) = item.get("error") {
        entry.error = error
            .as_str()
            .or_else(|| string(error, "message"))
            .map(|text| sanitize(text, DETAIL));
    }
    if category == "tool" {
        if let Some(tool) = string(item, "tool") {
            entry.label = sanitize(&format!("{label} · {tool}"), 128);
        }
    }
    vec![entry]
}
fn claude(event: &Value) -> Vec<Activity> {
    let kind = string(event, "type").unwrap_or("");
    let mut result = Vec::new();
    if matches!(kind, "assistant" | "user") {
        if let Some(blocks) = event.pointer("/message/content").and_then(Value::as_array) {
            for block in blocks.iter().take(32) {
                match string(block, "type") {
                    Some("tool_use" | "server_tool_use") => {
                        let Some(tool_id) = id(string(block, "id")) else {
                            continue;
                        };
                        let label = string(block, "name").unwrap_or("Tool");
                        let mut entry = basic(tool_id, "tool", label, "running".into());
                        if matches!(label, "Bash" | "PowerShell") {
                            entry.command = block
                                .pointer("/input/command")
                                .and_then(Value::as_str)
                                .map(|text| sanitize(text, DETAIL));
                        }
                        result.push(entry);
                    }
                    Some("tool_result") => {
                        let Some(tool_id) = id(string(block, "tool_use_id")) else {
                            continue;
                        };
                        let status = match block.get("is_error").and_then(Value::as_bool) {
                            Some(true) => "failed",
                            Some(false) => "completed",
                            None => "unknown",
                        };
                        let mut entry = basic(tool_id, "tool", "Tool result", status.into());
                        entry.output = block.get("content").and_then(text_content);
                        if status == "failed" {
                            entry.error = entry.output.clone();
                        }
                        result.push(entry);
                    }
                    _ => {}
                }
            }
        }
    }
    if kind == "tool_progress" {
        if let Some(tool_id) = id(string(event, "tool_use_id")) {
            result.push(basic(
                tool_id,
                "tool",
                string(event, "tool_name").unwrap_or("Tool"),
                "running".into(),
            ));
        }
    }
    if kind == "stream_event" {
        if let Some(block) = event.pointer("/event/content_block") {
            if string(block, "type") == Some("tool_use") {
                if let Some(tool_id) = id(string(block, "id")) {
                    result.push(basic(
                        tool_id,
                        "tool",
                        string(block, "name").unwrap_or("Tool"),
                        "running".into(),
                    ));
                }
            }
        }
    }
    result
}
/// Merge per reply before rendering. Re-sanitize after joining deltas to catch split secrets.
pub fn merge(entries: &mut Vec<Activity>, incoming: Activity) {
    if let Some(current) = entries.iter_mut().find(|entry| entry.id == incoming.id) {
        if current.label == "Tool result" || incoming.label != "Tool result" {
            current.label = incoming.label;
        }
        if incoming.status != "unknown"
            && (!matches!(
                current.status.as_str(),
                "completed" | "failed" | "cancelled" | "declined"
            ) || incoming.status != "running")
        {
            current.status = incoming.status;
        }
        if incoming.command.is_some() {
            current.command = incoming.command;
        }
        if let Some(value) = incoming.output {
            current.output = Some(if incoming.append {
                sanitize(
                    &format!("{}{value}", current.output.as_deref().unwrap_or("")),
                    DETAIL,
                )
            } else {
                sanitize(&value, DETAIL)
            });
        }
        if let Some(value) = incoming.summary {
            current.summary = Some(if incoming.append {
                sanitize(
                    &format!("{}{value}", current.summary.as_deref().unwrap_or("")),
                    SUMMARY,
                )
            } else {
                sanitize(&value, SUMMARY)
            });
        }
        if incoming.error.is_some() {
            current.error = incoming.error;
        }
        if incoming.exit_code.is_some() {
            current.exit_code = incoming.exit_code;
        }
        current.append = false;
    } else if entries.len() < 128 {
        let mut incoming = incoming;
        incoming.append = false;
        entries.push(incoming);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn command_failure_retains_safe_command_and_exit() {
        let result = parse(
            "codex",
            &json!({"type":"item.completed","item":{"id":"x","type":"command_execution","status":"failed","command":"cargo check","aggregated_output":"Compilation failed","exit_code":1}}),
        );
        assert_eq!(result[0].command.as_deref(), Some("cargo check"));
        assert_eq!(result[0].exit_code, Some(1));
        assert_eq!(result[0].status, "failed");
        assert_eq!(
            parse(
                "codex",
                &json!({"type":"item.started","item":{"id":"x","type":"command_execution"}})
            )[0]
            .status,
            "unknown"
        );
    }
    #[test]
    fn claude_tool_result_correlates_and_preserves_input_command() {
        let mut entries = vec![];
        for event in [
            json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"tool1","name":"Bash","input":{"command":"git status"}}]}}),
            json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"tool1","is_error":true,"content":"permission denied"}]}}),
        ] {
            for entry in parse("claude", &event) {
                merge(&mut entries, entry);
            }
        }
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].label, "Bash");
        assert_eq!(entries[0].command.as_deref(), Some("git status"));
        assert_eq!(entries[0].error.as_deref(), Some("permission denied"));
    }
    #[test]
    fn summary_deltas_append_by_item_and_summary_index() {
        let mut entries = vec![];
        for delta in ["Checking ", "the repository."] {
            for entry in parse(
                "codex",
                &json!({"method":"item/reasoning/summaryTextDelta","params":{"itemId":"a","summaryIndex":0,"delta":delta}}),
            ) {
                merge(&mut entries, entry);
            }
        }
        assert_eq!(
            entries[0].summary.as_deref(),
            Some("Checking the repository.")
        );
        assert!(parse(
            "codex",
            &json!({"method":"item/reasoning/textDelta","params":{"itemId":"a","delta":"private"}})
        )
        .is_empty());
        assert!(parse("claude",&json!({"type":"assistant","message":{"content":[{"type":"thinking","thinking":"private","signature":"private"}]}})).is_empty());
    }
    #[test]
    fn plan_updates_and_deltas_become_work_log_steps() {
        let steps = parse(
            "codex-desktop",
            &json!({"method":"turn/plan/updated","params":{"threadId":"t","turnId":"r",
                "explanation":"Order of work","plan":[
                    {"step":"Read the code","status":"completed"},
                    {"step":"Write tests","status":"inProgress"}]}}),
        );
        assert_eq!(steps.len(), 3);
        assert_eq!(steps[0].summary.as_deref(), Some("Order of work"));
        assert_eq!(steps[1].label, "Plan · Read the code");
        assert_eq!(steps[1].status, "completed");
        assert_eq!(steps[2].status, "running");
        let mut entries = vec![];
        for delta in ["1. Check ", "inputs"] {
            for entry in parse(
                "codex-desktop",
                &json!({"method":"item/plan/delta","params":{"itemId":"p1","delta":delta}}),
            ) {
                merge(&mut entries, entry);
            }
        }
        assert_eq!(entries[0].summary.as_deref(), Some("1. Check inputs"));
        let note = commentary("msg_1", "Looking at the tests first.", false, false).unwrap();
        assert_eq!(note.id, "commentary:msg_1");
        assert_eq!(note.status, "running");
        assert!(commentary("msg_1", "  ", true, false).is_none());
        assert!(commentary("msg_1", " ", false, true).unwrap().append);
    }
    #[test]
    fn secrets_urls_escapes_and_unicode_are_bounded() {
        let value=sanitize("\u{1b}[31mAuthorization: Bearer secret\u{1b}[0m\nhttps://host?token=secret\nNormal result",100);
        assert!(!value.contains("secret"));
        assert!(value.contains("Normal result"));
        assert!(!value.contains('\u{1b}'));
        assert!(sanitize(&"🦀".repeat(1000), 99).len() <= 99);
    }
}

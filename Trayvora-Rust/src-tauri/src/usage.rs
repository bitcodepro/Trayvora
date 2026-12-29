//! Store only usage reported by the provider. Never infer a bill from a model alias.
use crate::{providers::ProviderEvent, AppState};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Usage {
    pub input: u64,
    pub output: u64,
    pub cached: u64,
    pub cost_usd: Option<f64>,
    #[serde(default)]
    pub last_call_only: bool,
}

fn parse(event: &Value) -> Option<Usage> {
    let desktop = event["method"] == "thread/tokenUsage/updated";
    let claude = event["type"] == "result";
    if !claude && !desktop && event["type"] != "turn.completed" {
        return None;
    }
    // App Server's total includes previous turns, so only show last-call counts.
    let fields = if desktop {
        event.pointer("/params/tokenUsage/last")?
    } else {
        &event["usage"]
    };
    let input = fields[if desktop {
        "inputTokens"
    } else {
        "input_tokens"
    }]
    .as_u64();
    let output = fields[if desktop {
        "outputTokens"
    } else {
        "output_tokens"
    }]
    .as_u64();
    let cached = fields[if desktop {
        "cachedInputTokens"
    } else if claude {
        "cache_read_input_tokens"
    } else {
        "cached_input_tokens"
    }]
    .as_u64()
    .unwrap_or(0);
    let cost_usd = event["total_cost_usd"]
        .as_f64()
        .filter(|x| x.is_finite() && *x >= 0.);
    if input.is_none() && output.is_none() && cost_usd.is_none() {
        return None;
    }
    let mut input = input.unwrap_or(0);
    if claude {
        input = input
            .saturating_add(cached)
            .saturating_add(fields["cache_creation_input_tokens"].as_u64().unwrap_or(0));
    }
    Some(Usage {
        input,
        output: output.unwrap_or(0),
        cached,
        cost_usd,
        last_call_only: desktop,
    })
}
pub fn event(raw: &Value) -> Option<ProviderEvent> {
    Some(ProviderEvent {
        kind: "usage".into(),
        text: serde_json::to_string(&parse(raw)?).ok()?,
        details: None,
        session_id: None,
    })
}
pub fn record(target: &mut Option<Usage>, text: &str) {
    // Later snapshots replace earlier ones, including replayed notifications.
    if let Ok(value) = serde_json::from_str(text) {
        *target = Some(value);
    }
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Summary {
    agent: String,
    replies: usize,
    measured: usize,
    input: u64,
    output: u64,
    cached: u64,
    priced: usize,
    cost_usd: f64,
    partial: bool,
}
#[tauri::command]
pub(crate) async fn discussion_usage(
    engine: AppState<'_>,
    id: String,
) -> Result<Vec<Summary>, String> {
    let engine = engine.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let chat = engine.store.get_session(&id)?;
        let mut rows = Vec::new();
        for agent in ["codex", "claude"] {
            let mut row = Summary {
                agent: agent.into(),
                ..Summary::default()
            };
            for m in chat
                .messages
                .iter()
                .filter(|m| m.role == "assistant" && m.agent == agent)
            {
                row.replies += 1;
                if let Some(u) = &m.usage {
                    row.measured += 1;
                    row.input = row.input.saturating_add(u.input);
                    row.output = row.output.saturating_add(u.output);
                    row.cached = row.cached.saturating_add(u.cached);
                    row.partial |= u.last_call_only;
                    if let Some(c) = u.cost_usd {
                        row.priced += 1;
                        row.cost_usd += c;
                    }
                }
            }
            if row.replies > 0 {
                rows.push(row)
            }
        }
        Ok(rows)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn does_not_count_thread_history_or_duplicate_cache() {
        let raw = json!({"method":"thread/tokenUsage/updated","params":{"tokenUsage":{"total":{"inputTokens":999},"last":{"inputTokens":31,"cachedInputTokens":15,"outputTokens":8}}}});
        let mut value = None;
        for _ in 0..2 {
            record(&mut value, &event(&raw).unwrap().text);
        }
        let u = value.unwrap();
        assert_eq!((u.input, u.output, u.cached, u.cost_usd), (31, 8, 15, None));
        assert!(u.last_call_only);
    }
    #[test]
    fn claude_counts_cache_and_reports_actual_cost() {
        let u=parse(&json!({"type":"result","usage":{"input_tokens":3,"cache_read_input_tokens":5,"cache_creation_input_tokens":2,"output_tokens":9},"total_cost_usd":0.007})).unwrap();
        assert_eq!((u.input, u.output, u.cost_usd), (10, 9, Some(0.007)));
        assert!(event(&json!({"type":"result"})).is_none());
    }
}

use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    Timeout,
    Exited,
    Stopped,
}

#[derive(Debug, Clone)]
struct Update {
    id: String,
    replayed: bool,
    received: bool,
}

#[derive(Debug, Default)]
pub struct EventOutcome {
    pub received: Vec<String>,
    pub answered: Vec<String>,
    pub restart_idle: bool,
}

/// Protocol bookkeeping only. The async driver owns deadlines, permission dialogs and I/O.
#[derive(Debug, Default)]
pub struct Tracker {
    updates: Vec<Update>,
    initial_id: Option<String>,
    first_result_seen: bool,
    completed: Vec<String>,
    partial: String,
    failure: Option<Failure>,
}

impl Tracker {
    #[cfg(test)]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_initial_id(initial_id: String) -> Self {
        Self {
            initial_id: Some(initial_id),
            ..Self::default()
        }
    }

    /// Call only after writing the entire synthetic user message successfully.
    pub fn sent(&mut self, id: String) -> Result<(), String> {
        if self.failure.is_some() {
            return Err("Claude turn has ended".into());
        }
        if id.is_empty() || self.updates.iter().any(|update| update.id == id) {
            return Err("Each update must have a unique nonempty ID".into());
        }
        self.updates.push(Update {
            id,
            replayed: false,
            received: false,
        });
        Ok(())
    }

    pub fn pending(&self) -> bool {
        !self.updates.is_empty()
    }

    pub fn first_result_seen(&self) -> bool {
        self.first_result_seen
    }

    pub fn pending_ids(&self) -> Vec<String> {
        self.updates
            .iter()
            .map(|update| update.id.clone())
            .collect()
    }

    pub fn finish(&mut self, failure: Failure) {
        self.failure = Some(failure);
    }

    pub fn relay_allowed(&self) -> bool {
        self.failure.is_none() && self.first_result_seen && !self.pending()
    }

    pub fn text(&self) -> String {
        self.completed
            .iter()
            .chain(std::iter::once(&self.partial))
            .filter(|text| !text.is_empty())
            .cloned()
            .collect::<Vec<_>>()
            .join("\n\n")
    }

    pub fn ingest(&mut self, value: &Value) -> EventOutcome {
        let mut outcome = EventOutcome::default();
        if self.failure.is_some() {
            return outcome;
        }
        let kind = value.get("type").and_then(Value::as_str).unwrap_or("");
        if kind == "user" {
            if let Some(id) = value.get("uuid").and_then(Value::as_str) {
                if let Some(update) = self.updates.iter_mut().find(|update| update.id == id) {
                    update.replayed = true;
                    if !update.received {
                        update.received = true;
                        outcome.received.push(id.to_owned());
                    }
                }
            }
            return outcome;
        }
        let relevant = matches!(kind, "assistant" | "stream_event" | "result");
        if !relevant {
            return outcome;
        }
        let correlated =
            value.get("user_message_uuids").is_some() || value.get("user_message_uuid").is_some();
        let ids: Vec<&str> =
            if let Some(ids) = value.get("user_message_uuids").and_then(Value::as_array) {
                ids.iter().filter_map(Value::as_str).collect()
            } else {
                value
                    .get("user_message_uuid")
                    .and_then(Value::as_str)
                    .into_iter()
                    .collect()
            };
        let mut matched = false;
        for update in &mut self.updates {
            if ids.contains(&update.id.as_str()) {
                matched = true;
                if !update.received {
                    update.received = true;
                    outcome.received.push(update.id.clone());
                }
                if kind == "result" {
                    outcome.answered.push(update.id.clone());
                }
            }
        }
        // Correlation to another request must not mutate text or initial-turn completion.
        let initial_match = self
            .initial_id
            .as_deref()
            .is_some_and(|id| ids.contains(&id));
        if correlated && !matched && !initial_match {
            return outcome;
        }
        let original_result = kind == "result"
            && (!correlated || initial_match)
            && !self.first_result_seen
            && value.get("parent_tool_use_id").is_none_or(Value::is_null);
        let legacy = !correlated
            && self.first_result_seen
            && self.updates.first().is_some_and(|update| update.replayed)
            && value.get("parent_tool_use_id").is_none_or(Value::is_null);
        if kind == "result" {
            if !original_result && !matched && !legacy {
                return outcome;
            }
            let successful = value.get("is_error").and_then(Value::as_bool) != Some(true);
            if successful && legacy {
                outcome.answered.push(self.updates[0].id.clone());
            }
            if successful {
                self.updates
                    .retain(|update| !outcome.answered.contains(&update.id));
            } else {
                outcome.answered.clear();
                self.failure = Some(Failure::Exited);
            }
            // The first uncorrelated result always belongs to the original request.
            if successful {
                if let Some(result) = value.get("result").and_then(Value::as_str) {
                    if !result.is_empty() {
                        self.completed.push(result.to_owned());
                    }
                    if original_result || self.first_result_seen {
                        self.partial.clear();
                    }
                } else if !self.partial.is_empty() {
                    self.completed.push(std::mem::take(&mut self.partial));
                }
            }
            outcome.restart_idle = original_result || matched || legacy;
            self.first_result_seen |= original_result;
        } else if matched || legacy && meaningful_activity(value) || !self.first_result_seen {
            if let Some(delta) = value.pointer("/event/delta/text").and_then(Value::as_str) {
                self.partial.push_str(delta);
            }
            // Assistant snapshots replace a partial snapshot rather than duplicating deltas.
            if kind == "assistant" {
                if let Some(blocks) = value.pointer("/message/content").and_then(Value::as_array) {
                    let snapshot: String = blocks
                        .iter()
                        .filter(|block| block.get("type").and_then(Value::as_str) == Some("text"))
                        .filter_map(|block| block.get("text").and_then(Value::as_str))
                        .collect();
                    if !snapshot.is_empty() {
                        self.partial = snapshot;
                    }
                }
            }
            outcome.restart_idle =
                self.first_result_seen && (matched || legacy && meaningful_activity(value));
        }
        outcome
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn replay_does_not_answer_update_or_consume_first_result() {
        let mut tracker = Tracker::new();
        tracker.sent("a".into()).unwrap();
        let ack = tracker.ingest(&json!({"type":"user","uuid":"a"}));
        assert_eq!(ack.received, vec!["a"]);
        assert!(ack.answered.is_empty());
        assert!(tracker
            .ingest(&json!({"type":"result","result":"Done."}))
            .answered
            .is_empty());
        assert!(tracker.pending());
        assert!(!tracker.relay_allowed());
        let result = tracker.ingest(&json!({"type":"result","result":"Done."}));
        assert_eq!(result.answered, vec!["a"]);
        assert_eq!(tracker.text(), "Done.\n\nDone.");
        assert!(tracker.relay_allowed());
    }

    #[test]
    fn unrelated_activity_cannot_refresh_update_deadline() {
        let mut tracker = Tracker::new();
        tracker.ingest(&json!({"type":"result","result":"Original"}));
        tracker.sent("a".into()).unwrap();
        assert!(!tracker.ingest(&json!({"type":"assistant","message":{"content":[{"type":"text","text":"Unrelated"}]}})).restart_idle);
        assert!(!tracker.ingest(&json!({"type":"stream_event","user_message_uuid":"other","event":{"delta":{"text":"Ignored"}}})).restart_idle);
        assert_eq!(tracker.text(), "Original");
    }

    #[test]
    fn correlated_result_answers_only_matching_updates() {
        let mut tracker = Tracker::new();
        tracker.ingest(&json!({"type":"result","result":"Original"}));
        tracker.sent("a".into()).unwrap();
        tracker.sent("b".into()).unwrap();
        let event =
            tracker.ingest(&json!({"type":"result","user_message_uuids":["a"],"result":"First"}));
        assert_eq!(event.received, vec!["a"]);
        assert_eq!(event.answered, vec!["a"]);
        assert!(tracker.pending());
        let event =
            tracker.ingest(&json!({"type":"result","user_message_uuid":"b","result":"Second"}));
        assert_eq!(event.answered, vec!["b"]);
        assert!(tracker.relay_allowed());
    }

    #[test]
    fn timeout_exit_and_stop_preserve_partial_and_prevent_relay() {
        for failure in [Failure::Timeout, Failure::Exited, Failure::Stopped] {
            let mut tracker = Tracker::new();
            tracker.ingest(&json!({"type":"result","result":"Original"}));
            tracker.sent("a".into()).unwrap();
            let event = tracker.ingest(&json!({"type":"stream_event","user_message_uuid":"a","event":{"delta":{"text":"Partial"}}}));
            assert_eq!(event.received, vec!["a"]);
            tracker.finish(failure);
            assert_eq!(tracker.text(), "Original\n\nPartial");
            assert!(!tracker.relay_allowed());
            assert!(tracker.pending());
        }
    }

    #[test]
    fn error_result_never_acknowledges_completion() {
        let mut tracker = Tracker::new();
        tracker.sent("a".into()).unwrap();
        let event = tracker.ingest(
            &json!({"type":"result","user_message_uuid":"a","is_error":true,"result":"Denied"}),
        );
        assert!(event.answered.is_empty());
        assert!(tracker.pending());
        assert!(!tracker.relay_allowed());
    }
}

fn meaningful_activity(value: &Value) -> bool {
    if !value.get("parent_tool_use_id").is_none_or(Value::is_null) {
        return false;
    }
    if value
        .pointer("/event/delta/text")
        .and_then(Value::as_str)
        .is_some_and(|text| !text.is_empty())
    {
        return true;
    }
    if let Some(blocks) = value.pointer("/message/content").and_then(Value::as_array) {
        return blocks
            .iter()
            .any(|block| match block.get("type").and_then(Value::as_str) {
                Some("text") => block
                    .get("text")
                    .and_then(Value::as_str)
                    .is_some_and(|text| !text.is_empty()),
                Some("tool_use") => block
                    .get("id")
                    .and_then(Value::as_str)
                    .is_some_and(|id| !id.is_empty()),
                _ => false,
            });
    }
    value
        .pointer("/event/content_block/type")
        .and_then(Value::as_str)
        == Some("tool_use")
        && value
            .pointer("/event/content_block/id")
            .and_then(Value::as_str)
            .is_some_and(|id| !id.is_empty())
}

#[cfg(test)]
mod correlation_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn empty_replayed_activity_does_not_renew_deadline() {
        let mut tracker = Tracker::new();
        tracker.ingest(&json!({"type":"result","result":"Original"}));
        tracker.sent("a".into()).unwrap();
        tracker.ingest(&json!({"type":"user","uuid":"a"}));
        for event in [
            json!({"type":"assistant","message":{"content":[]}}),
            json!({"type":"stream_event","event":{"type":"message_start"}}),
            json!({"type":"stream_event","event":{"delta":{"text":""}}}),
        ] {
            assert!(!tracker.ingest(&event).restart_idle);
        }
        assert!(
            tracker
                .ingest(&json!({"type":"stream_event","event":{"delta":{"text":"Progress"}}}))
                .restart_idle
        );
    }

    #[test]
    fn unrelated_correlated_result_keeps_partial_and_original_state() {
        let mut tracker = Tracker::new();
        tracker
            .ingest(&json!({"type":"stream_event","event":{"delta":{"text":"Original partial"}}}));
        tracker.sent("a".into()).unwrap();
        tracker.ingest(&json!({"type":"result","user_message_uuid":"other","result":"Unrelated"}));
        assert_eq!(tracker.text(), "Original partial");
        assert!(!tracker.first_result_seen());
        tracker
            .ingest(&json!({"type":"result","user_message_uuid":"a","result":"Update answered"}));
        assert!(!tracker.first_result_seen());
        assert!(!tracker.relay_allowed());
        assert!(tracker.pending_ids().is_empty());
        tracker.ingest(&json!({"type":"result","result":"Original final"}));
        assert!(tracker.first_result_seen());
        assert!(tracker.relay_allowed());
    }
}

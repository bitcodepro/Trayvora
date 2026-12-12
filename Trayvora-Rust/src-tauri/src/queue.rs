use crate::collaboration::{self, Delivery};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Longest typed or forwarded message (C# DiscussionWindow.MaxTypedLength). Longer text would make
/// the discussion file too large to keep. Agents receive long messages as files.
pub const MAX_TYPED_CHARS: usize = 2_000_000;
pub const TYPED_LIMIT_ERROR: &str = "Enter a message of up to 2,000,000 characters.";

pub fn within_typed_limit(text: &str) -> bool {
    text.len() <= MAX_TYPED_CHARS * 4 && text.chars().count() <= MAX_TYPED_CHARS
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Status {
    #[default]
    Queued,
    Running,
    NotSent,
    Unconfirmed,
    Complete,
    Cancelled,
    Failed,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Draft {
    pub text: String,
    pub recipient: String,
    #[serde(default)]
    pub delivery: Delivery,
    #[serde(default)]
    pub attachment_ids: Vec<String>,
}

impl Draft {
    pub(crate) fn consume(&mut self, entry: &Entry) {
        if self.text.trim() == entry.text || entry.typed.as_deref() == Some(self.text.trim()) {
            self.text.clear();
            self.attachment_ids.retain(|id| !entry.attachment_ids.contains(id));
        }
    }
}

impl From<&Entry> for Draft {
    fn from(entry: &Entry) -> Self {
        Self {
            text: entry.text.clone(),
            recipient: entry.recipient.clone(),
            delivery: entry.delivery.clone(),
            attachment_ids: entry.attachment_ids.clone(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub id: String,
    pub post_id: String,
    pub recipient: String,
    pub text: String,
    #[serde(default)]
    pub attachment_ids: Vec<String>,
    #[serde(default)]
    pub delivery: Delivery,
    #[serde(default)]
    pub status: Status,
    /// Captured when queued, including any later relay recipient.
    pub touches: Vec<String>,
    #[serde(default)]
    pub decision_route: Option<crate::decisions::Route>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice_route: Option<crate::voice_routes::Route>,
    /// The text as typed when a routing phrase was removed from `text`; clears the composer draft.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub typed: Option<String>,
}

impl Entry {
    pub fn new(
        recipient: String,
        text: String,
        attachment_ids: Vec<String>,
        delivery: Delivery,
    ) -> Result<Self, String> {
        if text.trim().is_empty() || !within_typed_limit(&text) {
            return Err(TYPED_LIMIT_ERROR.into());
        }
        let plan = collaboration::plan(&recipient, Some(delivery.clone()))?;
        let mut touches = Vec::new();
        for step in plan.initial.iter().chain(plan.follow.iter()) {
            let agent = step.agent.id().to_string();
            if !touches.contains(&agent) {
                touches.push(agent);
            }
        }
        Ok(Self {
            id: Uuid::new_v4().to_string(),
            post_id: Uuid::new_v4().to_string(),
            recipient,
            text,
            attachment_ids,
            delivery,
            status: Status::Queued,
            touches,
            decision_route: None,
            voice_route: None,
            typed: None,
        })
    }

    pub fn validate(&self) -> Result<(), String> {
        Uuid::parse_str(&self.id).map_err(|_| "Invalid queued request ID.")?;
        Uuid::parse_str(&self.post_id).map_err(|_| "Invalid queued message ID.")?;
        let plan = collaboration::plan(&self.recipient, Some(self.delivery.clone()))?;
        let mut expected = Vec::new();
        for step in plan.initial.iter().chain(plan.follow.iter()) {
            let agent = step.agent.id().to_string();
            if !expected.contains(&agent) {
                expected.push(agent);
            }
        }
        if let Some(route) = &self.decision_route {
            if self.touches.as_slice() != [route.agent.as_str()] || !plan.follow.is_empty() {
                return Err("A decision delivery must target its original agent.".into());
            }
        }
        if self.touches != expected {
            return Err("Queued recipient bindings do not match the delivery plan.".into());
        }
        if self.text.trim().is_empty() || !within_typed_limit(&self.text) {
            return Err("Queued text is empty or too large.".into());
        }
        if self.delivery.held_for_removed_route() {
            return Err(collaboration::LEGACY_ROUTE_HELD.into());
        }
        Ok(())
    }
}

/// Choose runnable entries in persisted insertion order. An older blocked entry
/// reserves its lanes so later work cannot overtake it, while unrelated lanes run.
pub fn select_ready(entries: &[Entry], busy_agents: &[String]) -> Vec<usize> {
    let mut occupied = busy_agents.to_vec();
    let mut selected = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        if !matches!(
            entry.status,
            Status::Queued | Status::Running | Status::Unconfirmed
        ) {
            continue;
        }
        let valid = entry.validate().is_ok();
        let blocked = entry.touches.iter().any(|agent| occupied.contains(agent));
        if valid && entry.status == Status::Queued && !blocked {
            selected.push(index);
        }
        // Running and uncertain deliveries block their original lanes until
        // the caller explicitly resolves them. Never infer that they were unsent.
        for agent in &entry.touches {
            if !occupied.contains(agent) {
                occupied.push(agent.clone());
            }
        }
    }
    selected
}

/// Called on startup. A process may have accepted a Running request immediately
/// before shutdown, so it must be resolved rather than automatically re-sent.
pub fn recover_interrupted(entries: &mut [Entry]) -> bool {
    let mut changed = false;
    for entry in entries {
        if entry.status == Status::Running {
            entry.status = Status::Unconfirmed;
            changed = true;
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    fn entry(agent: &str) -> Entry {
        Entry::new(agent.into(), "question".into(), vec![], Delivery::default()).unwrap()
    }
    #[test]
    fn blocked_codex_does_not_hold_an_unrelated_claude_queue() {
        let entries = [
            entry("codex"),
            entry("claude"),
            entry("codex"),
            entry("claude"),
        ];
        assert_eq!(select_ready(&entries, &["codex".into()]), vec![1]);
    }
    #[test]
    fn both_reserves_both_lanes_and_cannot_be_overtaken() {
        let entries = [entry("both"), entry("claude")];
        assert!(select_ready(&entries, &["codex".into()]).is_empty());
        assert_eq!(select_ready(&entries, &[]), vec![0]);
    }
    #[test]
    fn restart_marks_dispatch_uncertain_and_never_replays_it() {
        let mut entries = [entry("codex"), entry("claude")];
        entries[0].status = Status::Running;
        assert!(recover_interrupted(&mut entries));
        assert_eq!(entries[0].status, Status::Unconfirmed);
        assert_eq!(select_ready(&entries, &[]), vec![1]);
        assert!(!recover_interrupted(&mut entries));
    }
    #[test]
    fn long_typed_messages_are_accepted_up_to_the_character_limit() {
        let long = "я".repeat(MAX_TYPED_CHARS);
        let entry = Entry::new("codex".into(), long, vec![], Delivery::default()).unwrap();
        assert!(entry.validate().is_ok());
        let over = "x".repeat(MAX_TYPED_CHARS + 1);
        assert_eq!(
            Entry::new("codex".into(), over, vec![], Delivery::default()).unwrap_err(),
            TYPED_LIMIT_ERROR
        );
    }
    #[test]
    fn invalid_persisted_lane_cannot_dispatch_to_a_different_agent() {
        let mut entries = [entry("codex")];
        entries[0].touches = vec!["claude".into()];
        assert!(entries[0].validate().is_err());
        assert!(select_ready(&entries, &[]).is_empty());
    }

    #[test]
    fn a_message_queued_for_direct_git_by_an_older_build_is_not_dispatched() {
        let mut saved = serde_json::to_value(entry("codex")).unwrap();
        saved["delivery"] = serde_json::json!({"next":"reply","route":"local-git"});
        let entries = [serde_json::from_value::<Entry>(saved).unwrap()];
        assert_eq!(
            entries[0].validate().unwrap_err(),
            collaboration::LEGACY_ROUTE_HELD
        );
        assert!(select_ready(&entries, &[]).is_empty());
        // Restored to the composer, the user's new choice is sent normally.
        let mut draft = Draft::from(&entries[0]);
        draft.delivery = draft.delivery.without_removed_route();
        assert!(!draft.delivery.held_for_removed_route());
    }

    #[test]
    fn draft_consumes_only_the_sent_attachment_ids_and_keeps_new_edits() {
        let mut sent = entry("codex");
        sent.attachment_ids.push("sent".into());
        let mut draft = Draft {
            text: "A different draft".into(),
            recipient: "codex".into(),
            delivery: Default::default(),
            attachment_ids: vec!["sent".into(), "later".into()],
        };
        draft.consume(&sent);
        assert_eq!(draft.attachment_ids, ["sent", "later"]);

        draft.text = format!("  {}", sent.text);
        draft.consume(&sent);
        assert!(draft.text.is_empty());
        assert_eq!(draft.attachment_ids, ["later"]);
    }
}

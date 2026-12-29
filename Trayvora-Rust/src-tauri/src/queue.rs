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
            if self.delivery.verify_entry_id.is_some() {
                self.delivery = Delivery::default();
            }
            self.attachment_ids
                .retain(|id| !entry.attachment_ids.contains(id));
        }
    }
}

impl From<&Entry> for Draft {
    fn from(entry: &Entry) -> Self {
        Self {
            text: entry.text.clone(),
            recipient: entry.recipient.clone(),
            // A restored draft must obtain a fresh preview stamp before its next send.
            delivery: Delivery {
                plan_id: None,
                ..entry.delivery.clone()
            },
            attachment_ids: entry.attachment_ids.clone(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Participant {
    pub agent: String,
    pub chat: Option<String>,
    pub linked: bool,
    pub profile: Option<String>,
    pub workspace: String,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub permissions: String,
}

/// Immutable route constraints captured when the user queues a request.
/// A new thread may be bound once, but an existing one must never be replaced.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Bindings {
    pub audience: crate::decisions::Audience,
    pub brief: Option<String>,
    pub models: Vec<(Option<String>, Option<String>)>,
    pub workspace: Option<String>,
}

impl Bindings {
    pub fn capture(
        session: &crate::Session,
        settings: &crate::Settings,
        agents: &[String],
    ) -> Self {
        let audience = crate::decision_runtime::capture(session, settings, agents);
        let models = agents
            .iter()
            .map(|agent| match agent.as_str() {
                "claude" => (session.claude_model.clone(), session.claude_effort.clone()),
                _ => (session.codex_model.clone(), session.codex_effort.clone()),
            })
            .collect();
        Self {
            audience,
            models,
            brief: session.shared_brief.clone(),
            workspace: session.effective_workspace().map(str::to_owned),
        }
    }

    pub fn validate(&self, current: &Self) -> Result<(), String> {
        let changed = |name: &str| {
            format!("The {name} changed after this request was prepared. Review the route and send again.")
        };
        if self.brief != current.brief {
            return Err(changed("shared brief"));
        }
        if self.workspace != current.workspace {
            return Err(changed("workspace"));
        }
        if self.models != current.models {
            return Err(changed("model or reasoning level"));
        }
        if self.audience.routes.len() != current.audience.routes.len() {
            return Err(changed("recipient list"));
        }
        for (saved, actual) in self.audience.routes.iter().zip(&current.audience.routes) {
            if saved.workspace != actual.workspace {
                return Err(changed("agent workspace"));
            }
            if saved.profile != actual.profile || saved.executable != actual.executable {
                return Err(changed("agent profile or executable"));
            }
            if saved.agent != actual.agent
                || saved.binding != actual.binding
                || saved.linked != actual.linked
                || saved.thread.is_some() && saved.thread != actual.thread
            {
                return Err(changed("selected chat"));
            }
        }
        Ok(())
    }

    pub fn participant(
        &self,
        agent: &str,
        isolated: bool,
        fallback: &std::path::Path,
    ) -> Option<Participant> {
        let (route, model) = self
            .audience
            .routes
            .iter()
            .zip(&self.models)
            .find(|(r, _)| r.agent == agent)?;
        let permissions = match (isolated, agent) {
            (true, "claude") => "Fresh Claude review, built-in and MCP tools denied",
            (true, _) => "Ephemeral Codex CLI, read-only sandbox without user configuration",
            (false, _) => "Existing agent permissions, including configured tools",
        };
        let folder = if isolated {
            "Temporary review folder".into()
        } else {
            route
                .workspace
                .clone()
                .unwrap_or_else(|| fallback.to_string_lossy().into_owned())
        };
        Some(Participant {
            agent: route.agent.clone(),
            chat: if isolated { None } else { route.thread.clone() },
            linked: !isolated && route.linked,
            profile: route.profile.clone(),
            workspace: folder,
            model: model.0.clone(),
            effort: model.1.clone(),
            permissions: permissions.into(),
        })
    }

    pub fn workspace_conflict(
        &self,
        fallback: &std::path::Path,
        recipient: &str,
        delivery: &Delivery,
    ) -> Result<bool, String> {
        let local = self
            .workspace
            .as_deref()
            .map(std::path::Path::new)
            .unwrap_or(fallback);
        let plan = collaboration::plan(recipient, Some(delivery.clone()))?;
        // A restricted reviewer never resumes the selected chat or uses that
        // chat's folder, even if a normal review by the same agent preceded it.
        let conflict = self.audience.routes.iter().any(|route| {
            plan.initial
                .iter()
                .chain(&plan.follow)
                .any(|step| step.agent.id() == route.agent && !step.isolated(delivery))
                && route
                    .workspace
                    .as_deref()
                    .is_some_and(|path| !same_workspace(local, std::path::Path::new(path)))
        });
        Ok(conflict)
    }
}

pub fn same_workspace(left: &std::path::Path, right: &std::path::Path) -> bool {
    if left == right {
        return true;
    }
    let (Ok(a), Ok(b)) = (left.canonicalize(), right.canonicalize()) else {
        return false;
    };
    a == b || cfg!(windows) && a.as_os_str().eq_ignore_ascii_case(b.as_os_str())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingHandoff {
    pub from: String,
    pub to: String,
    pub step: usize,
    pub kind: collaboration::StepKind,
    pub reason: String,
    pub task: String,
    pub answer: String,
    pub brief: Option<String>,
    pub patch: Option<String>,
    #[serde(default)]
    pub revision: Option<String>,
    #[serde(default)]
    pub participant: Option<Participant>,
    #[serde(default)]
    pub approved: bool,
}

impl PendingHandoff {
    pub fn validate(&self, plan: &collaboration::Plan) -> Result<(), String> {
        let valid = self.step.checked_sub(2).and_then(|i| {
            let previous = plan.initial.iter().chain(&plan.follow).nth(i)?;
            let next = plan.follow.get(i)?;
            Some(
                previous.agent.id() == self.from
                    && next.agent.id() == self.to
                    && next.kind == self.kind,
            )
        });
        if plan.initial.len() != 1 || valid != Some(true) {
            return Err("This handoff no longer matches the original route.".into());
        }
        Ok(())
    }

    pub fn resume(&self, plan: &mut collaboration::Plan) -> Result<(), String> {
        self.validate(plan)?;
        if !self.approved {
            return Err("Review the handoff before continuing.".into());
        }
        // Never repeat an already completed turn, even after a restart.
        let next = plan.follow[self.step - 2];
        plan.follow.drain(..self.step - 1);
        plan.initial = vec![next];
        Ok(())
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bindings: Option<Bindings>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_handoff: Option<PendingHandoff>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default)]
    pub elapsed_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_started_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_review: Option<String>,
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
        delivery.check_task(&text)?;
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
            bindings: None,
            pending_handoff: None,
            elapsed_ms: 0,
            resume_started_at: None,
            last_review: None,
            error: None,
            typed: None,
        })
    }

    pub fn validate(&self) -> Result<(), String> {
        Uuid::parse_str(&self.id).map_err(|_| "Invalid queued request ID.")?;
        Uuid::parse_str(&self.post_id).map_err(|_| "Invalid queued message ID.")?;
        let plan = collaboration::plan(&self.recipient, Some(self.delivery.clone()))?;
        if let Some(pending) = &self.pending_handoff {
            pending.validate(&plan)?;
            if self.bindings.is_none() {
                return Err("The original handoff bindings are missing.".into());
            }
        }
        self.delivery.check_task(&self.text)?;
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
        let released = entry
            .pending_handoff
            .as_ref()
            .is_none_or(|pending| pending.approved);
        if valid && entry.status == Status::Queued && !blocked && released {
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
            entry.resume_started_at = None;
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
    fn paused_handoff_survives_restart_and_starts_at_reviewer_not_the_lead() {
        let delivery: Delivery =
            serde_json::from_str(r#"{"next":"discuss","pauseBeforeHandoff":true}"#).unwrap();
        let mut held =
            Entry::new("codex".into(), "question".into(), vec![], delivery.clone()).unwrap();
        held.bindings = Some(Bindings {
            audience: crate::decisions::Audience { routes: vec![] },
            brief: None,
            models: vec![],
            workspace: None,
        });
        held.pending_handoff = Some(PendingHandoff {
            from: "codex".into(),
            to: "claude".into(),
            step: 2,
            kind: collaboration::StepKind::Review,
            reason: "pause".into(),
            task: held.text.clone(),
            answer: "done".into(),
            brief: None,
            patch: None,
            revision: None,
            participant: None,
            approved: false,
        });
        let mut entries: Vec<Entry> =
            serde_json::from_str(&serde_json::to_string(&[held, entry("codex")]).unwrap()).unwrap();
        assert!(!recover_interrupted(&mut entries));
        assert!(select_ready(&entries, &[]).is_empty());
        entries[0].pending_handoff.as_mut().unwrap().approved = true;
        assert_eq!(select_ready(&entries, &[]), [0]);
        let mut plan = collaboration::plan("codex", Some(delivery)).unwrap();
        entries[0]
            .pending_handoff
            .as_ref()
            .unwrap()
            .resume(&mut plan)
            .unwrap();
        assert_eq!(plan.initial[0].agent.id(), "claude");
        assert_eq!(plan.follow.len(), 1);
        assert_eq!(plan.follow[0].kind, collaboration::StepKind::Final);
        entries[0].pending_handoff.as_mut().unwrap().step = 0;
        assert!(entries[0].validate().is_err());
    }

    #[test]
    fn bindings_only_materialize_a_new_thread_under_the_same_identity() {
        let route = crate::decisions::Route {
            agent: "claude".into(),
            binding: "generation".into(),
            profile: None,
            thread: None,
            linked: false,
            workspace: None,
            executable: None,
        };
        let saved = Bindings {
            audience: crate::decisions::Audience {
                routes: vec![route],
            },
            brief: None,
            models: vec![(None, None)],
            workspace: None,
        };
        let mut current = saved.clone();
        current.audience.routes[0].thread = Some("new chat".into());
        assert!(saved.validate(&current).is_ok());
        assert!(current.validate(&saved).is_err());
        current.models[0].1 = Some("high".into());
        assert!(saved.validate(&current).unwrap_err().contains("reasoning"));
        current.models = saved.models.clone();
        current.brief = Some("new brief".into());
        assert!(saved.validate(&current).unwrap_err().contains("brief"));
        current.brief = None;
        current.audience.routes[0].profile = Some("other".into());
        assert!(saved.validate(&current).unwrap_err().contains("profile"));
    }

    #[test]
    fn permissions_and_workspace_conflict_are_checked_per_step() {
        let route = crate::decisions::Route {
            agent: "claude".into(),
            binding: "generation".into(),
            profile: None,
            thread: Some("existing".into()),
            linked: true,
            workspace: Some("other".into()),
            executable: None,
        };
        let binding = Bindings {
            audience: crate::decisions::Audience {
                routes: vec![route],
            },
            brief: None,
            models: vec![(None, None)],
            workspace: Some("selected".into()),
        };
        let path = std::path::Path::new("fallback");
        let mut d = Delivery {
            next: collaboration::Next::Discuss,
            verify_latest: true,
            ..Default::default()
        };
        assert!(binding.workspace_conflict(path, "codex", &d).unwrap());
        let standard = binding.participant("claude", false, path).unwrap();
        assert_eq!(standard.workspace, "other");
        assert_eq!(standard.chat.as_deref(), Some("existing"));
        let restricted = binding.participant("claude", true, path).unwrap();
        assert!(!restricted.linked && restricted.chat.is_none());
        assert_ne!(standard.permissions, restricted.permissions);
        d.review_mode = collaboration::ReviewMode::Independent;
        assert!(!binding.workspace_conflict(path, "codex", &d).unwrap());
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

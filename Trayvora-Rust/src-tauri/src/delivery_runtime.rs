use super::{
    claude_binding, claude_cli, codex_desktop, collaboration, current_settings, decision_runtime,
    decisions, lock, message, providers, publish_session, Engine, Settings,
};
use crate::storage::{self, Session};
use serde::Serialize;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::{mpsc, oneshot, watch};

/// Least time between two writes of a streaming reply.
const STREAM_WRITE_INTERVAL: Duration = Duration::from_secs(1);
const STREAM_PREVIEW_INTERVAL: Duration = Duration::from_millis(50);

pub struct PendingApproval {
    session_id: String,
    agent: String,
    reply: oneshot::Sender<bool>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ApprovalEvent {
    id: String,
    session_id: String,
    agent: String,
    title: String,
    method: String,
    details: serde_json::Value,
}

fn request_approval(
    app: &AppHandle,
    engine: &Engine,
    session_id: &str,
    agent: &str,
    title: String,
    method: String,
    details: serde_json::Value,
) -> (String, oneshot::Receiver<bool>) {
    let (reply, receive) = oneshot::channel();
    let id = uuid::Uuid::new_v4().to_string();
    if let Ok(mut pending) = engine.approvals.lock() {
        pending.insert(
            id.clone(),
            PendingApproval {
                session_id: session_id.into(),
                agent: agent.into(),
                reply,
            },
        );
        if app
            .emit(
                "provider-approval",
                ApprovalEvent {
                    id: id.clone(),
                    session_id: session_id.into(),
                    agent: agent.into(),
                    title,
                    method,
                    details,
                },
            )
            .is_err()
        {
            pending.remove(&id);
        }
    }
    (id, receive)
}

/// A refusal when the chat's folder is not the one the discussion shows: Codex reports another
/// folder, or reports none, so it is unknown where Codex would work. Without a selected folder the
/// discussion shows the chat's own folder, and there is nothing to compare.
fn workspace_mismatch(selected: Option<&str>, reported: Option<&str>) -> Option<String> {
    let selected = selected?;
    let Some(reported) = reported.filter(|path| !path.trim().is_empty()) else {
        return Some(format!(
            "Not sent: Codex Desktop did not report the working folder of this chat, so it may not work in the discussion's folder “{selected}”. Start a new Codex Desktop chat for this discussion."
        ));
    };
    let key = |path: &str| {
        let path = std::path::Path::new(path);
        let resolved = path.canonicalize().unwrap_or_else(|_| path.to_owned());
        let text = crate::explorer_runtime::display(&resolved);
        let text = text.trim_end_matches(['\\', '/']).to_owned();
        if cfg!(windows) {
            text.to_lowercase()
        } else {
            text
        }
    };
    (key(selected) != key(reported)).then(|| {
        format!(
            "Not sent: this Codex Desktop chat works in “{reported}”, but the discussion's working folder is “{selected}”. Choose the chat's folder for this discussion, or start a new Codex Desktop chat."
        )
    })
}

fn resolved(app: &AppHandle, request_id: &str, session_id: &str) {
    let _ = app.emit(
        "provider-approval-resolved",
        serde_json::json!({"id":request_id,"sessionId":session_id}),
    );
}

fn close_approval(app: &AppHandle, engine: &Engine, id: &str) {
    if let Ok(mut pending) = engine.approvals.lock() {
        if let Some(entry) = pending.remove(id) {
            resolved(app, id, &entry.session_id);
        }
    }
}

pub fn answer(app: &AppHandle, engine: &Engine, id: &str, approved: bool) -> Result<(), String> {
    let entry = lock(&engine.approvals)?
        .remove(id)
        .ok_or("The approval request is no longer active.")?;
    let outcome = entry.reply.send(approved);
    resolved(app, id, &entry.session_id);
    outcome.map_err(|_| "The approval request expired.".into())
}

pub fn cancel_approvals(app: &AppHandle, engine: &Engine, session_id: &str, agent: Option<&str>) {
    if let Ok(mut pending) = engine.approvals.lock() {
        pending.retain(|id, entry| {
            if entry.session_id != session_id || agent.is_some_and(|agent| entry.agent != agent) {
                return true;
            }
            resolved(app, id, session_id);
            false
        });
    }
}

pub struct Scheduled {
    step: collaboration::Step,
    reply_id: String,
}
impl Scheduled {
    pub fn add_to(
        session: &mut Session,
        step: collaboration::Step,
        entry_id: &str,
        post_id: Option<&str>,
        audience: Option<decisions::Audience>,
    ) -> Self {
        let mut reply = message("assistant", step.agent.id(), String::new(), "running");
        reply.delivery_id = Some(entry_id.into());
        reply.decision_audience = audience;
        if let Some(label) = step.label() {
            reply.activity.push(label.into());
        }
        let reply_id = reply.id.clone();
        if let Some(index) = post_id.and_then(|id| {
            session.messages.iter().rposition(|message| {
                message.id == id || message.delivery_id.as_deref() == Some(entry_id)
            })
        }) {
            session.messages.insert(index + 1, reply);
        } else {
            session.messages.push(reply);
        }
        Self { step, reply_id }
    }
}

enum SteeringChange {
    Codex(codex_desktop::Correction),
    Sent(claude_cli::Update),
    Confirmed(String),
    Unanswered(String),
}

struct Progress {
    reply: crate::storage::Message,
    provider_id: Option<String>,
    claude_profile: Option<std::path::PathBuf>,
    not_sent: bool,
    remote_terminal: bool,
    last_write: Instant,
    last_preview: Instant,
    preview_pending: bool,
    /// A change received inside the write interval and not written yet.
    unwritten: bool,
}

fn review_stamp(answer: &str, patch: Option<&str>) -> String {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    hash.update(answer.trim().as_bytes());
    hash.update([0]);
    if let Some(patch) = patch {
        hash.update(patch.as_bytes());
    }
    format!("{:x}", hash.finalize())
}

fn remaining_time(max_minutes: Option<u16>, elapsed_ms: u64) -> Option<Duration> {
    max_minutes
        .filter(|n| *n > 0)
        .map(|n| Duration::from_millis((u64::from(n) * 60_000).saturating_sub(elapsed_ms)))
}

pub struct Run {
    app: AppHandle,
    engine: Arc<Engine>,
    id: String,
    entry: String,
    request: crate::queue::Entry,
    settings: Settings,
    original: String,
    brief: Option<String>,
    stops: std::collections::HashMap<String, watch::Receiver<bool>>,
    /// The message with an attachment listing but no inlined text, and the attached files.
    /// Codex receives them as turn inputs instead of text in the prompt.
    codex_files: Option<(String, Vec<codex_desktop::TurnAttachment>)>,
}

impl Run {
    pub fn with_codex_files(
        mut self,
        files: Option<(String, Vec<codex_desktop::TurnAttachment>)>,
    ) -> Self {
        self.codex_files = files;
        self
    }

    /// A message over 12,000 characters is saved as a file in the discussion's folder. Claude gets
    /// its path; Codex gets the file's whole content with the attachments as turn files.
    fn for_agent(
        &self,
        agent: collaboration::Agent,
        prompt: String,
        name: &str,
        attachments: &[codex_desktop::TurnAttachment],
    ) -> Result<(String, Vec<codex_desktop::TurnAttachment>), String> {
        collaboration::for_agent_run(
            agent,
            &prompt,
            || self.engine.attachments.message_folder(&self.id),
            name,
            attachments,
        )
    }

    pub fn new(
        app: AppHandle,
        engine: Arc<Engine>,
        settings: Settings,
        original: String,
        id: String,
        request: crate::queue::Entry,
        brief: Option<String>,
        stops: std::collections::HashMap<String, watch::Receiver<bool>>,
    ) -> Self {
        Self {
            app,
            engine,
            id,
            entry: request.id.clone(),
            request,
            settings,
            original,
            brief,
            stops,
            codex_files: None,
        }
    }

    fn stop_at_limit(&self) {
        if let Ok(jobs) = self.engine.jobs.lock() {
            if let Some(job) = jobs.get(&self.id).and_then(|j| j.get(&self.entry)) {
                job.stop_all();
            }
        }
        for agent in self.stops.keys() {
            cancel_approvals(&self.app, &self.engine, &self.id, Some(agent));
        }
    }

    async fn review_patch(&self) -> Result<String, String> {
        let source = self
            .request
            .delivery
            .verify_entry_id
            .as_deref()
            .unwrap_or(&self.entry);
        crate::session_changes::review_patch(&self.engine, &self.id, source).await
    }

    async fn dispatch(
        &self,
        lead: &Scheduled,
        second: Option<&Scheduled>,
        follow: Vec<collaboration::Step>,
    ) -> (
        crate::queue::Status,
        crate::queue_runtime::Outcome,
        Vec<String>,
    ) {
        use crate::queue::Status;
        let delivery = &self.request.delivery;
        let pending = self.request.pending_handoff.as_ref();
        let mut outcome = crate::queue_runtime::Outcome {
            last_review: self.request.last_review.clone(),
            ..Default::default()
        };
        let mut spoken = Vec::new();
        if let Some(second) = second {
            let (first, second) =
                tokio::join!(self.step(lead, None, None), self.step(second, None, None));
            spoken.extend([first.1, second.1].into_iter().flatten());
            let status = [
                Status::Unconfirmed,
                Status::Failed,
                Status::NotSent,
                Status::Cancelled,
                Status::Complete,
            ]
            .into_iter()
            .find(|s| *s == first.0 || *s == second.0)
            .unwrap_or(Status::Failed);
            return (status, outcome, spoken);
        }

        let resumed = pending.map(|p| (lead.step.agent.other(), p.answer.as_str()));
        let mut step_no = pending.map_or(1, |p| p.step);
        let (mut status, mut previous) = self.step(lead, resumed, pending).await;
        let mut current = lead.step;
        let mut delivered = follow.is_empty();
        for next in follow {
            let Some(answer) = previous.take() else { break };
            if self.stopped(current.agent) || self.stopped(next.agent) {
                status = Status::Cancelled;
                break;
            }

            // Compare both findings and the task snapshot. Never drop a final
            // user-facing response simply because its wording happens to repeat.
            let mut duplicate = false;
            let mut checkpoint = None;
            if current.kind == collaboration::StepKind::Review && delivery.rounds.unwrap_or(1) > 1 {
                let patch = self.review_patch().await;
                let stamp = review_stamp(&answer, patch.as_deref().ok());
                checkpoint = Some(patch);
                duplicate = outcome.last_review.as_ref() == Some(&stamp);
                outcome.last_review = Some(stamp);
            }
            if delivery.pause_before_handoff || duplicate {
                let snapshot = match checkpoint {
                    Some(snapshot) => snapshot,
                    None => self.review_patch().await,
                };
                let revision = snapshot.as_ref().ok().map(|s| review_stamp("", Some(s)));
                let patch = if next.needs_patch(delivery) {
                    match snapshot {
                        Ok(text) => Some(text),
                        Err(error) => {
                            outcome.error = Some(error);
                            status = Status::Failed;
                            break;
                        }
                    }
                } else {
                    None
                };
                if let Err(error) = next.prompt(
                    delivery,
                    &self.original,
                    self.brief.as_deref(),
                    Some((current.agent, &answer)),
                    patch.as_deref(),
                ) {
                    outcome.error = Some(error);
                    status = Status::Failed;
                    break;
                }
                let pinned = self
                    .engine
                    .store
                    .get_session(&self.id)
                    .and_then(|s| self.check_bindings(&s));
                match pinned {
                    Ok(bindings) => outcome.bindings = Some(bindings),
                    Err(error) => {
                        outcome.error = Some(error);
                        status = Status::Failed;
                        break;
                    }
                }
                outcome.pending = Some(crate::queue::PendingHandoff {
                    from: current.agent.id().into(),
                    to: next.agent.id().into(),
                    step: step_no + 1,
                    kind: next.kind,
                    reason: if duplicate {
                        "The reviewer repeated the same findings without new evidence. Continue this discussion?".into()
                    } else {
                        "Confirm the recipient and shared context before continuing.".into()
                    },
                    task: self.original.clone(),
                    brief: self.brief.clone(),
                    answer: if next.shares_answer(delivery) {
                        answer
                    } else {
                        String::new()
                    },
                    patch,
                    revision,
                    participant: outcome.bindings.as_ref().and_then(|b| {
                        b.participant(
                            next.agent.id(),
                            next.isolated(delivery),
                            &self.engine.working_directory,
                        )
                    }),
                    approved: false,
                });
                status = Status::Queued;
                break;
            }
            match self.append(next) {
                Ok(turn) => {
                    step_no += 1;
                    (status, previous) =
                        self.step(&turn, Some((current.agent, &answer)), None).await;
                    delivered = matches!(
                        next.kind,
                        collaboration::StepKind::Final
                            | collaboration::StepKind::Review
                            | collaboration::StepKind::Verify
                    );
                    current = next;
                }
                Err(error) => {
                    outcome.error = Some(error);
                    status = Status::Failed;
                    break;
                }
            }
        }
        if step_no > 1 && status == Status::NotSent {
            // Only the follow-up failed. Re-sending the entire task could duplicate work.
            status = Status::Failed;
        }
        if status == Status::Complete && delivered {
            spoken.extend(previous);
        }
        (status, outcome, spoken)
    }

    fn check_bindings(&self, session: &Session) -> Result<crate::queue::Bindings, String> {
        let current = crate::queue::Bindings::capture(
            session,
            &current_settings(&self.engine)?,
            &self.request.touches,
        );
        if let Some(expected) = &self.request.bindings {
            expected.validate(&current)?;
        }
        Ok(current)
    }

    pub async fn finish(self, initial: Vec<Scheduled>, follow: Vec<collaboration::Step>) {
        use crate::queue::Status;
        let history = crate::request_history::begin(&self.engine, &self.id, &self.entry);
        let Some(lead) = initial.first() else {
            crate::queue_runtime::finish(
                &self.app,
                &self.engine,
                &self.id,
                &self.entry,
                Status::Failed,
                Default::default(),
            );
            crate::request_history::complete(
                &self.engine,
                history,
                &self.id,
                &self.entry,
                Status::Failed,
            );
            return;
        };
        let started = Instant::now();
        crate::session_changes::begin(
            &self.engine,
            &self.id,
            &self.entry,
            self.request.pending_handoff.is_some(),
        )
        .await;
        let limit = remaining_time(self.request.delivery.max_minutes, self.request.elapsed_ms);
        let mut timed_out = false;
        let dispatch = self.dispatch(lead, initial.get(1), follow);
        tokio::pin!(dispatch);
        let (mut final_status, mut outcome, spoken) = if let Some(limit) = limit {
            let remaining = limit.saturating_sub(started.elapsed());
            if remaining.is_zero() {
                timed_out = true;
                self.stop_at_limit();
                dispatch.await
            } else {
                tokio::select! {
                    result = &mut dispatch => result,
                    _ = tokio::time::sleep(remaining) => {
                        // Let each provider interrupt and persist its own partial reply.
                        timed_out = true;
                        self.stop_at_limit();
                        dispatch.await
                    }
                }
            }
        } else {
            dispatch.await
        };
        if timed_out {
            outcome.pending = None;
            outcome.error =
                Some("The discussion reached its time limit. No more handoffs will run.".into());
            if final_status != Status::Unconfirmed {
                final_status = Status::Cancelled;
            }
        }
        outcome.elapsed_ms = self
            .request
            .elapsed_ms
            .saturating_add(started.elapsed().as_millis() as u64);
        if final_status != Status::Queued {
            crate::session_changes::end(&self.engine, &self.id, &self.entry).await;
        } else {
            crate::session_changes::pause(&self.engine, &self.id, &self.entry);
        }
        crate::queue_runtime::finish(
            &self.app,
            &self.engine,
            &self.id,
            &self.entry,
            final_status,
            outcome,
        );
        crate::request_history::complete(
            &self.engine,
            history,
            &self.id,
            &self.entry,
            final_status,
        );
        if final_status == Status::Complete
            && current_settings(&self.engine).is_ok_and(|settings| settings.notify_replies)
            && self
                .app
                .get_webview_window("main")
                .is_some_and(|window| !window.is_focused().unwrap_or(true))
        {
            if let Ok(session) = self.engine.store.get_session(&self.id) {
                let app = self.app.clone();
                let agent = if initial.len() > 1 {
                    "Codex and Claude"
                } else if lead.step.agent == collaboration::Agent::Claude {
                    "Claude"
                } else {
                    "Codex"
                };
                tauri::async_runtime::spawn(async move {
                    if let Err(error) = crate::notifications::notify_completion(
                        &app.config().identifier,
                        agent,
                        &session.title,
                    )
                    .await
                    {
                        let _ = app.emit("windows-notification-error", error);
                    }
                });
            }
        }
        if !spoken.is_empty() {
            let speech = spoken.join("\n\n");
            if let Err(error) =
                crate::speech_with_scope(&self.engine, &speech, None, Some(&self.id)).await
            {
                let _ = self.app.emit(
                    "discussion-speech-error",
                    serde_json::json!({"id": self.id,"error":error}),
                );
            }
        }
    }

    fn stopped(&self, agent: collaboration::Agent) -> bool {
        self.stops.get(agent.id()).is_none_or(|stop| *stop.borrow())
    }

    fn append(&self, step: collaboration::Step) -> Result<Scheduled, String> {
        let (snapshot, turn) = self.engine.store.update_session(&self.id, |session| {
            let audience = session.messages.iter().find_map(|message| {
                if message.delivery_id.as_deref() == Some(self.entry.as_str()) {
                    message.decision_audience.clone()
                } else {
                    None
                }
            });
            Ok(Scheduled::add_to(
                session,
                step,
                &self.entry,
                None,
                audience,
            ))
        })?;
        publish_session(&self.app, &snapshot);
        Ok(turn)
    }

    async fn step(
        &self,
        turn: &Scheduled,
        previous: Option<(collaboration::Agent, &str)>,
        pending: Option<&crate::queue::PendingHandoff>,
    ) -> (crate::queue::Status, Option<String>) {
        use crate::queue::Status;
        let Ok(session) = self.engine.store.get_session(&self.id) else {
            return (Status::Unconfirmed, None);
        };
        let Some(reply) = session
            .messages
            .iter()
            .find(|reply| reply.id == turn.reply_id)
            .cloned()
        else {
            return (Status::Unconfirmed, None);
        };
        let isolated = turn.step.isolated(&self.request.delivery);
        let app_route = if !isolated && turn.step.agent == collaboration::Agent::Codex {
            codex_desktop::AppRoute::selected(&session)
        } else {
            None
        };
        let progress = Mutex::new(Progress {
            reply,
            provider_id: None,
            claude_profile: None,
            not_sent: false,
            remote_terminal: false,
            last_write: Instant::now(),
            last_preview: Instant::now() - STREAM_PREVIEW_INTERVAL,
            preview_pending: false,
            unwritten: false,
        });
        if let Some(route) = session
            .queue
            .iter()
            .find(|entry| entry.id == self.entry)
            .and_then(|entry| entry.decision_route.as_ref())
        {
            let validation = current_settings(&self.engine)
                .and_then(|settings| decision_runtime::route_for(&session, &settings, route));
            let not_sent = match validation {
                Ok(_) if !self.stopped(turn.step.agent) => None,
                Ok(_) => Some("Stopped before sending the decision.".into()),
                Err(error) => Some(error),
            };
            if let Some(error) = not_sent {
                if let Ok(mut progress) = progress.lock() {
                    progress.reply.status = "not-sent".into();
                    progress.reply.error = Some(error);
                    if self.persist(turn.step.agent, &progress, None).is_ok() {
                        return (Status::NotSent, None);
                    }
                }
                return (Status::Unconfirmed, None);
            }
        }
        let result = if self.stopped(turn.step.agent) {
            Ok(providers::ProviderResult {
                text: String::new(),
                session_id: None,
                cancelled: true,
            })
        } else {
            tokio::select! {
                result = self.execute(turn, &session, app_route, previous, pending, &progress) => result,
                _ = self.write_held_back(turn.step.agent, &progress) => unreachable!(),
            }
        };
        if app_route.is_some() || turn.step.agent == collaboration::Agent::Claude {
            if let Ok(mut jobs) = self.engine.jobs.lock() {
                if let Some(job) = jobs
                    .get_mut(&self.id)
                    .and_then(|jobs| jobs.get_mut(&self.entry))
                {
                    job.steering.remove(turn.step.agent.id());
                }
            }
            cancel_approvals(
                &self.app,
                &self.engine,
                &self.id,
                Some(turn.step.agent.id()),
            );
        }

        let Ok(mut progress) = progress.into_inner() else {
            return (Status::Unconfirmed, None);
        };
        let (status, outcome) = match result {
            Ok(result) => {
                let status = if result.cancelled {
                    Status::Cancelled
                } else {
                    Status::Complete
                };
                progress.reply.status = if result.cancelled {
                    "cancelled"
                } else {
                    "complete"
                }
                .into();
                if !result.text.is_empty() {
                    progress.reply.content = result.text;
                }
                if !isolated && app_route.is_none() && result.session_id.is_some() {
                    progress.provider_id = result.session_id;
                }
                if !result.cancelled && !isolated {
                    if let Some(mut audience) = progress.reply.decision_audience.clone() {
                        if let Some(route) = audience
                            .routes
                            .iter_mut()
                            .find(|route| route.agent == turn.step.agent.id())
                        {
                            if route.thread.is_none() && app_route.is_none() {
                                route.thread = progress.provider_id.clone();
                            }
                        }
                        progress.reply.decision =
                            decisions::parse(&progress.reply.content, audience.clone());
                        progress.reply.decision_audience = Some(audience);
                    }
                }
                (
                    status,
                    (!result.cancelled
                        && progress.reply.decision.is_none()
                        && !progress.reply.content.trim().is_empty())
                    .then(|| progress.reply.content.clone()),
                )
            }
            Err(error) => {
                let status = if progress.not_sent {
                    Status::NotSent
                } else if app_route.is_none() || progress.remote_terminal {
                    Status::Failed
                } else if progress.reply.desktop_delivery_marker.is_some() {
                    Status::Unconfirmed
                } else {
                    Status::NotSent
                };
                progress.reply.status = match status {
                    Status::Unconfirmed => "unconfirmed",
                    Status::NotSent => "not-sent",
                    _ => "failed",
                }
                .into();
                crate::error_log::write(
                    &self.engine.data_root,
                    &format!(
                        "Sessions · {}",
                        if turn.step.agent == collaboration::Agent::Claude {
                            "Claude"
                        } else if app_route.is_some() {
                            "Codex Desktop"
                        } else {
                            "Codex"
                        }
                    ),
                    Some(&format!("discussion {}", session.id)),
                    &error,
                );
                progress.reply.error = Some(error);
                (status, None)
            }
        };
        use crate::diagnostics::{record, Event};
        if let Err(error) = self.persist(turn.step.agent, &progress, None) {
            crate::error_log::write(
                &self.engine.data_root,
                "Saving the agent reply",
                Some(&format!("discussion {}", session.id)),
                &error,
            );
            record(&self.engine.data_root, Event::ReplyPersistenceFailed);
            return (Status::Unconfirmed, None);
        }
        let event = match (turn.step.agent, status) {
            (collaboration::Agent::Codex, Status::Complete) => Some(Event::CodexCompleted),
            (collaboration::Agent::Claude, Status::Complete) => Some(Event::ClaudeCompleted),
            (
                collaboration::Agent::Codex,
                Status::Failed | Status::NotSent | Status::Unconfirmed,
            ) => Some(Event::CodexFailed),
            (
                collaboration::Agent::Claude,
                Status::Failed | Status::NotSent | Status::Unconfirmed,
            ) => Some(Event::ClaudeFailed),
            _ => None,
        };
        if let Some(event) = event {
            record(&self.engine.data_root, event);
        }
        (status, outcome)
    }

    async fn check_dispatch(
        &self,
        agent: collaboration::Agent,
        captured: &Session,
        progress: &Mutex<Progress>,
    ) -> Result<(), String> {
        let checked = crate::account_runtime::check_targets(
            &self.engine,
            Some(&self.id),
            &[agent.id()],
            true,
        )
        .await
        .and_then(|_| {
            let latest = self.engine.store.get_session(&self.id)?;
            self.check_bindings(captured)?
                .validate(&self.check_bindings(&latest)?)
        });
        if let Err(error) = checked {
            lock(progress)?.not_sent = true;
            return Err(error);
        }
        Ok(())
    }

    async fn execute(
        &self,
        turn: &Scheduled,
        session: &Session,
        app_route: Option<codex_desktop::AppRoute<'_>>,
        previous: Option<(collaboration::Agent, &str)>,
        pending: Option<&crate::queue::PendingHandoff>,
        progress: &Mutex<Progress>,
    ) -> Result<providers::ProviderResult, String> {
        let agent = turn.step.agent;
        let executable = match agent {
            collaboration::Agent::Codex => self.settings.codex_path.clone(),
            collaboration::Agent::Claude => self.settings.claude_path.clone(),
        };
        let delivery = &self.request.delivery;
        let isolated = turn.step.isolated(delivery);
        // Only the first step of a resumed job may consume an approved
        // snapshot. Later rounds may have identical roles and recipients.
        let patch = if turn.step.needs_patch(delivery) {
            Some(self.review_patch().await?)
        } else if pending.is_some() {
            self.review_patch().await.ok()
        } else {
            None
        };
        if let Some(paused) = pending {
            let revision = patch.as_deref().map(|data| review_stamp("", Some(data)));
            if paused.revision != revision
                || turn.step.needs_patch(delivery) && paused.patch != patch
            {
                return Err("The task patch changed during the pause. The handoff was not sent. Review the changes and prepare a new handoff.".into());
            }
        }
        let before = self.check_bindings(session)?;
        let fresh = self.engine.store.get_session(&self.id)?;
        let now = self.check_bindings(&fresh)?;
        before.validate(&now)?;
        // Only the initial Codex turn receives the original attachments as native turn inputs.
        // A restricted review never receives references to private copies on disk.
        let codex_files = self
            .codex_files
            .as_ref()
            .filter(|_| !isolated && agent == collaboration::Agent::Codex && previous.is_none());
        let original = codex_files.map_or(&self.original, |(listing, _)| listing);
        let prompt = turn.step.prompt(
            delivery,
            original,
            self.brief.as_deref(),
            previous,
            patch.as_deref(),
        )?;
        let (prompt, turn_files) = if isolated {
            (prompt, Vec::new())
        } else {
            let sender = previous.map_or("user", |(author, _)| author.id());
            self.for_agent(
                agent,
                decisions::with_instructions(&prompt),
                &format!("{sender}-to-{}", agent.id()),
                codex_files.map_or(&[][..], |(_, files)| files.as_slice()),
            )?
        };
        let stopped = self
            .stops
            .get(agent.id())
            .ok_or("Missing stop channel.")?
            .clone();
        if *stopped.borrow() {
            return Ok(providers::ProviderResult {
                text: String::new(),
                session_id: None,
                cancelled: true,
            });
        }
        if let Some(route) = app_route {
            let executable = providers::native_codex(executable.as_deref())?;
            // Use the profile captured with this delivery, as reply recovery does.
            let profile = lock(progress)?
                .reply
                .decision_audience
                .as_ref()
                .and_then(|audience| audience.routes.iter().find(|route| route.agent == "codex"))
                .and_then(|route| route.profile.clone())
                .map(std::path::PathBuf::from);
            let thread = route.thread();
            let mut _writer = match thread {
                Some(thread) => {
                    match claude_binding::reserve_codex(&self.engine, profile.as_deref(), thread) {
                        Ok(lease) => Some(lease),
                        Err(error) => {
                            lock(progress)?.not_sent = true;
                            return Err(error);
                        }
                    }
                }
                None => None,
            };
            self.check_dispatch(agent, session, progress).await?;
            let mut client =
                codex_desktop::Client::connect(&executable, profile.as_deref()).await?;
            // The model chosen in Trayvora applies from this turn; Codex keeps it for the chat.
            client.set_turn_options(
                session.codex_model.as_deref(),
                session.codex_effort.as_deref(),
            );
            if *stopped.borrow() {
                return Err("Stopped before sending the message to Codex Desktop.".into());
            }
            let selected_workspace = session
                .effective_workspace()
                .map(std::path::Path::new)
                .unwrap_or(&self.engine.working_directory);
            let (actual, workspace) = if let Some(thread) = route.thread() {
                let workspace = client.resume_with_workspace(thread).await?;
                (thread.to_owned(), workspace)
            } else {
                let linked_folder = (matches!(route, codex_desktop::AppRoute::Linked(_))
                    && session.effective_workspace().is_none())
                .then(|| crate::chat_folders::new_chat_folder().ok())
                .flatten();
                let selected_workspace = linked_folder.as_deref().unwrap_or(selected_workspace);
                let created = client.create_thread(selected_workspace).await?;
                if let Some(problem) = workspace_mismatch(
                    Some(&selected_workspace.to_string_lossy()),
                    created.workspace.as_deref(),
                ) {
                    lock(progress)?.not_sent = true;
                    return Err(problem);
                }
                _writer = Some(claude_binding::reserve_codex(
                    &self.engine,
                    profile.as_deref(),
                    &created.id,
                )?);
                (created.id, created.workspace)
            };
            if *stopped.borrow() {
                return Err("Stopped before sending the message to Codex Desktop.".into());
            }
            if matches!(route, codex_desktop::AppRoute::Local(_)) {
                if !workspace.as_deref().is_some_and(|folder| {
                    crate::queue::same_workspace(selected_workspace, std::path::Path::new(folder))
                }) {
                    return Err("Codex could not confirm this chat's workspace. Choose a workspace and start a new chat.".into());
                }
            } else if !delivery.allow_different_workspaces {
                if let Some(problem) =
                    workspace_mismatch(session.effective_workspace(), workspace.as_deref())
                {
                    lock(progress)?.not_sent = true;
                    return Err(problem);
                }
            }
            let marker = uuid::Uuid::new_v4().to_string();
            let prompt = format!("{prompt}\n\n{}", codex_desktop::dispatch_marker(&marker)?);
            let attachments = codex_desktop::attachment_input(&turn_files);
            let corrections = self.steering(agent)?;
            lock(progress)?.reply.source_workspace = workspace;
            self.persist_desktop_dispatch(progress, session, route, &actual, marker)?;
            let result = codex_desktop::run_turn_on_client(
                client,
                &actual,
                &prompt,
                &attachments,
                stopped,
                corrections,
                |event| self.receive(turn, Some(&actual), progress, event),
                |change| {
                    let progress = lock(progress)?;
                    self.persist(agent, &progress, Some(SteeringChange::Codex(change)))
                },
                |approval| async move {
                    let (id, response) = request_approval(
                        &self.app,
                        &self.engine,
                        &self.id,
                        agent.id(),
                        approval.title,
                        approval.method,
                        approval.details,
                    );
                    let decision = tokio::time::timeout(Duration::from_secs(120), response).await;
                    close_approval(&self.app, &self.engine, &id);
                    matches!(decision, Ok(Ok(true)))
                },
            )
            .await;
            if matches!(route, codex_desktop::AppRoute::Linked(None)) {
                // A chat Trayvora created is added to Codex Desktop's own chat list.
                let codex_home = claude_binding::codex_profile(profile.as_deref());
                let data_root = self.engine.data_root.clone();
                let created = actual.clone();
                let listed = tauri::async_runtime::spawn_blocking(move || {
                    crate::desktop_registration::register_codex_chat(
                        &codex_home,
                        &data_root,
                        &created,
                        crate::desktop_registration::codex_desktop_running,
                    )
                })
                .await
                .unwrap_or_else(|_| Err("The Codex registration worker stopped.".into()));
                let notice = match listed {
                    Ok(true) => None,
                    Ok(false) => Some(
                        "Codex Desktop listing pending. Close Codex Desktop to let Trayvora retry.",
                    ),
                    Err(error) => {
                        crate::error_log::write(
                            &self.engine.data_root,
                            "Codex Desktop chat list",
                            None,
                            &error,
                        );
                        Some("Could not register this chat in Codex Desktop. Check the error log.")
                    }
                };
                if let Some(notice) = notice {
                    self.receive(
                        turn,
                        Some(&actual),
                        progress,
                        providers::ProviderEvent {
                            details: None,
                            kind: "activity".into(),
                            text: notice.into(),
                            session_id: None,
                        },
                    );
                }
            }
            result
        } else {
            let receive = |event| self.receive(turn, None, progress, event);
            // Keep the directory alive until the provider has stopped. No user
            // files or history are copied into this restricted review.
            let review_folder = if isolated {
                Some(
                    tempfile::Builder::new()
                        .prefix("review-")
                        .tempdir_in(&self.engine.working_directory)
                        .map_err(|error| {
                            format!("Could not prepare a separate review folder: {error}")
                        })?,
                )
            } else {
                None
            };
            let request = providers::ProviderRequest {
                provider: agent.id().into(),
                executable,
                workspace: if let Some(folder) = &review_folder {
                    Some(folder.path().to_string_lossy().into_owned())
                } else if agent == collaboration::Agent::Claude {
                    claude_binding::workspace(session)
                        .map(|path| path.to_string_lossy().into_owned())
                } else {
                    session.effective_workspace().map(str::to_owned)
                }
                .or_else(|| Some(self.engine.working_directory.to_string_lossy().into_owned())),
                session_id: if isolated {
                    None
                } else if agent == collaboration::Agent::Claude {
                    claude_binding::thread(session).map(str::to_owned)
                } else {
                    session.provider_sessions.get(agent.id()).cloned()
                },
                // Trayvora's own Codex has no shell tool: text files go into the prompt whole.
                prompt: if agent == collaboration::Agent::Codex {
                    providers::exec_prompt(&prompt, &turn_files)
                } else {
                    prompt
                },
                model: if agent == collaboration::Agent::Claude {
                    session.claude_model.clone()
                } else {
                    session.codex_model.clone()
                },
                effort: if agent == collaboration::Agent::Claude {
                    session.claude_effort.clone()
                } else {
                    session.codex_effort.clone()
                },
                images: turn_files
                    .iter()
                    .filter(|file| file.image && providers::exec_image(&file.path))
                    .map(|file| file.path.clone())
                    .collect(),
            };
            if isolated {
                let mut state = lock(progress)?;
                state.reply.decision_audience = None;
                state
                    .reply
                    .activity
                    .push("Fresh restricted review · no linked chat".into());
            } else {
                lock(progress)?.reply.source_workspace = request.workspace.clone();
            }
            if agent == collaboration::Agent::Claude {
                let profile = claude_binding::profile(session, &self.settings)?;
                let assigned_session = request
                    .session_id
                    .clone()
                    .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
                let mut waiting_stop = stopped.clone();
                let _lease = match self
                    .engine
                    .claude_active
                    .reserve(&profile, &assigned_session, &mut waiting_stop, || {
                        receive(providers::ProviderEvent {
                            details: None,
                            kind: "activity".into(),
                            text: "Waiting for another discussion to finish with this Claude chat"
                                .into(),
                            session_id: None,
                        })
                    })
                    .await
                {
                    Ok(Some(lease)) => lease,
                    Ok(None) => {
                        lock(progress)?.not_sent = true;
                        return Err("Stopped while waiting for this Claude chat.".into());
                    }
                    Err(error) => {
                        lock(progress)?.not_sent = true;
                        return Err(error);
                    }
                };
                self.check_dispatch(agent, session, progress).await?;
                let options = claude_cli::Options {
                    permission_mode: session.claude_permission_mode.clone(),
                    readable_folder: self
                        .engine
                        .attachments
                        .folder(&self.id)
                        .filter(|folder| claude_cli::mentions_folder(&request.prompt, folder))
                        .map(|folder| {
                            std::path::PathBuf::from(crate::explorer_runtime::display(&folder))
                        }),
                };
                lock(progress)?.claude_profile = Some(profile.clone());
                let corrections = if isolated {
                    mpsc::channel(1).1
                } else {
                    self.steering(agent)?
                };
                let new_chat_workspace = request
                    .workspace
                    .clone()
                    .filter(|_| !isolated && session.claude_binding.is_none());
                let result = claude_cli::run(
                    request,
                    isolated,
                    &profile,
                    &assigned_session,
                    options,
                    stopped,
                    corrections,
                    receive,
                    |update| {
                        let progress = lock(progress)?;
                        self.persist(agent, &progress, Some(SteeringChange::Sent(update)))
                    },
                    |approval| {
                        let (id, decision) = request_approval(
                            &self.app,
                            &self.engine,
                            &self.id,
                            agent.id(),
                            format!("Allow {}?", approval.tool_name),
                            approval.tool_name.clone(),
                            serde_json::json!({"input": approval.display_details}),
                        );
                        let app = self.app.clone();
                        let engine = self.engine.clone();
                        claude_cli::Approval {
                            decision,
                            close: Some(Box::new(move || close_approval(&app, &engine, &id))),
                        }
                    },
                )
                .await;
                if let (Ok(done), Some(workspace)) = (&result, new_chat_workspace) {
                    let chat = done.session_id.as_deref().unwrap_or(&assigned_session);
                    if let (false, Ok(chat), Some(local)) = (
                        done.cancelled,
                        uuid::Uuid::parse_str(chat),
                        crate::desktop_registration::local_app_data(),
                    ) {
                        // Best effort in the background, once Claude Code has saved the chat.
                        let data_root = self.engine.data_root.clone();
                        let claude_profile = profile.clone();
                        tauri::async_runtime::spawn_blocking(move || {
                            crate::desktop_registration::register_claude_chat(
                                chat,
                                &workspace,
                                &claude_profile,
                                &local,
                                &data_root,
                            )
                        });
                    }
                }
                result
            } else {
                self.check_dispatch(agent, session, progress).await?;
                providers::run(request, isolated, stopped, receive).await
            }
        }
    }

    fn persist_desktop_dispatch(
        &self,
        progress: &Mutex<Progress>,
        captured: &Session,
        route: codex_desktop::AppRoute<'_>,
        thread: &str,
        marker: String,
    ) -> Result<(), String> {
        let mut progress = lock(progress)?;
        let mut reply = progress.reply.clone();
        reply.remote_thread_id = Some(thread.into());
        reply.desktop_delivery_marker = Some(marker);
        if let Some(audience) = reply.decision_audience.as_mut() {
            if let Some(route) = audience
                .routes
                .iter_mut()
                .find(|route| route.agent == "codex")
            {
                route.thread = Some(thread.into());
            }
        }
        let (snapshot, ()) = self.engine.store.update_session(&self.id, |session| {
            if session.effective_workspace() != captured.effective_workspace()
                || session.desktop_draft != captured.desktop_draft
                || session.route_bindings.get("codex") != captured.route_bindings.get("codex")
                || session.provider_sessions.get("codex-desktop")
                    != captured.provider_sessions.get("codex-desktop")
            {
                return Err("The selected Codex Desktop chat changed before sending.".into());
            }
            let saved = session
                .messages
                .iter_mut()
                .find(|saved| saved.id == reply.id && saved.status == "running")
                .ok_or("The pending Codex reply no longer exists.")?;
            *saved = reply.clone();
            route.bind(session, thread)?;
            session.updated_at = storage::now();
            Ok(())
        })?;
        progress.reply = reply;
        publish_session(&self.app, &snapshot);
        Ok(())
    }

    fn steering(
        &self,
        agent: collaboration::Agent,
    ) -> Result<mpsc::Receiver<codex_desktop::Steering>, String> {
        let (steering, corrections) = mpsc::channel(4);
        let mut jobs = lock(&self.engine.jobs)?;
        let job = jobs
            .get_mut(&self.id)
            .and_then(|jobs| jobs.get_mut(&self.entry))
            .ok_or("The agent task has already ended.")?;
        job.steering.insert(agent.id().into(), steering);
        Ok(corrections)
    }

    fn receive(
        &self,
        turn: &Scheduled,
        thread: Option<&str>,
        progress: &Mutex<Progress>,
        event: providers::ProviderEvent,
    ) {
        let Ok(mut progress) = progress.lock() else {
            return;
        };
        let persist_immediately = written_at_once(&event, &progress.reply);
        if let Some(provider_id) = event
            .session_id
            .filter(|_| thread.is_none() && !turn.step.isolated(&self.request.delivery))
        {
            progress.provider_id = Some(provider_id);
        }
        if event.kind == "usage" {
            crate::usage::record(&mut progress.reply.usage, &event.text);
            return;
        }
        let mut steering = None;
        match event.kind.as_str() {
            "turn-id" if thread.is_some() => {
                progress.reply.remote_thread_id = thread.map(str::to_owned);
                progress.reply.remote_turn_id = Some(event.text);
            }
            "turn-terminal" => progress.remote_terminal = true,
            "steering-confirmed" => steering = Some(SteeringChange::Confirmed(event.text)),
            "steering-unanswered" => steering = Some(SteeringChange::Unanswered(event.text)),
            "session" => {}
            "final-partial" => progress.reply.content = event.text,
            "delta" => progress.reply.content.push_str(&event.text),
            "replace" => progress.reply.content = event.text,
            "error" => progress.reply.error = Some(event.text),
            "activity-detail" => {
                if let Some(detail) = event.details {
                    crate::agent_activity::merge(&mut progress.reply.activity_details, detail);
                }
            }
            "activity" if progress.reply.activity.len() < 128 => {
                let summary: String = event.text.chars().take(240).collect();
                if progress.reply.activity.last() == Some(&summary) {
                    return;
                }
                progress.reply.activity.push(summary);
            }
            _ => return,
        }
        progress.unwritten = true;
        progress.preview_pending = true;
        if persist_immediately && self.persist(turn.step.agent, &progress, steering).is_ok() {
            progress.last_write = Instant::now();
            progress.unwritten = false;
            progress.preview_pending = false;
        } else {
            self.flush_stream(turn.step.agent, &mut progress);
        }
    }

    fn flush_stream(&self, agent: collaboration::Agent, progress: &mut Progress) {
        if progress.unwritten && progress.last_write.elapsed() >= STREAM_WRITE_INTERVAL {
            // Bound retries as well as successful writes in case the disk is unavailable.
            progress.last_write = Instant::now();
            if self.persist(agent, progress, None).is_ok() {
                progress.unwritten = false;
                progress.preview_pending = false;
            }
        }
        if progress.preview_pending && progress.last_preview.elapsed() >= STREAM_PREVIEW_INTERVAL {
            progress.last_preview = Instant::now();
            progress.preview_pending = self
                .app
                .emit(
                    "reply-preview",
                    serde_json::json!({
                        "id": self.id,
                        "replyPatch": progress.reply,
                    }),
                )
                .is_err();
        }
    }

    /// Flush the trailing delta even when a long tool call follows it.
    async fn write_held_back(&self, agent: collaboration::Agent, progress: &Mutex<Progress>) {
        loop {
            tokio::time::sleep(STREAM_PREVIEW_INTERVAL).await;
            if let Ok(mut progress) = progress.lock() {
                self.flush_stream(agent, &mut progress);
            }
        }
    }

    fn persist(
        &self,
        agent: collaboration::Agent,
        progress: &Progress,
        steering: Option<SteeringChange>,
    ) -> Result<(), String> {
        // Preserve full snapshots for steering, terminal transitions and recovery.
        let can_patch = steering.is_none() && progress.reply.status == "running";
        let edit = |session: &mut Session| {
            let index = session
                .messages
                .iter()
                .position(|reply| reply.id == progress.reply.id)
                .ok_or("The scheduled reply no longer exists.")?;
            session.messages[index] = progress.reply.clone();
            if let Some(provider_id) = &progress.provider_id {
                if agent == collaboration::Agent::Claude
                    && session.claude_binding.is_none()
                    && session.claude_run_profile.is_none()
                {
                    session.claude_run_profile = progress.claude_profile.clone();
                }
                if session
                    .provider_sessions
                    .get(agent.id())
                    .is_some_and(|previous| previous != provider_id)
                {
                    decision_runtime::rotate_binding(session, agent.id());
                }
                session
                    .provider_sessions
                    .insert(agent.id().into(), provider_id.clone());
            }
            let unanswered = matches!(&steering, Some(SteeringChange::Unanswered(_)));
            match steering {
                Some(SteeringChange::Codex(codex_desktop::Correction::Pending { id, text })) => {
                    let mut update = message("user", agent.id(), text, "unconfirmed");
                    update.id = id;
                    update.delivery_id = Some(self.entry.clone());
                    session.messages.insert(index, update);
                }
                Some(SteeringChange::Codex(outcome)) => {
                    let (id, status) = match outcome {
                        codex_desktop::Correction::Confirmed(id) => (id, "complete"),
                        codex_desktop::Correction::NotSent(id) => (id, "not-sent"),
                        _ => unreachable!(),
                    };
                    let update = session
                        .messages
                        .iter_mut()
                        .find(|update| {
                            update.id == id
                                && update.delivery_id.as_deref() == Some(self.entry.as_str())
                        })
                        .ok_or("The pending correction is missing.")?;
                    update.status = status.into();
                }
                Some(SteeringChange::Sent(sent)) => {
                    let mut update = message("user", agent.id(), sent.text, "unconfirmed");
                    update.id = sent.id;
                    update.delivery_id = Some(self.entry.clone());
                    session.messages.insert(index, update);
                }
                Some(SteeringChange::Confirmed(id) | SteeringChange::Unanswered(id)) => {
                    if let Some(update) = session.messages.iter_mut().find(|update| {
                        update.id == id
                            && update.delivery_id.as_deref() == Some(self.entry.as_str())
                    }) {
                        update.status = if unanswered { "unanswered" } else { "complete" }.into();
                        update.error = unanswered
                            .then(|| "Claude did not finish answering this update.".into());
                    }
                }
                None => {}
            }
            session.updated_at = storage::now();
            Ok(())
        };
        let (snapshot, ()) = if can_patch {
            self.engine
                .store
                .checkpoint_session(&self.id, &progress.reply.id, edit)
        } else {
            self.engine
                .store
                .update_session_preserving_reply(&self.id, edit)
                .map(|(session, result)| (std::sync::Arc::new(session), result))
        }?;
        if can_patch && snapshot.messages.len() > 100 {
            let data = serde_json::json!({
                "id":snapshot.id,"revision":snapshot.revision,
                "updatedAt":snapshot.updated_at,
                "providerSessions":snapshot.provider_sessions,
                "claudeRunProfile":snapshot.claude_run_profile,
                "messageCount":snapshot.messages.len(),
                "replyPatch":progress.reply,
            });
            if self.app.emit("session-updated", data).is_ok() {
                return Ok(());
            }
        }
        publish_session(&self.app, &snapshot);
        Ok(())
    }
}

#[cfg(test)]
mod collaboration_tests {
    use super::*;

    #[test]
    fn repeated_findings_need_unchanged_evidence_to_pause() {
        assert_eq!(
            review_stamp("same\n", Some("patch 1")),
            review_stamp("same", Some("patch 1"))
        );
        assert_ne!(
            review_stamp("same", Some("patch 1")),
            review_stamp("same", Some("patch 2"))
        );
        assert_ne!(review_stamp("same", None), review_stamp("changed", None));
    }

    #[test]
    fn handoff_does_not_reset_the_time_budget() {
        assert_eq!(remaining_time(None, 5), None);
        assert_eq!(remaining_time(Some(0), 0), None);
        assert_eq!(
            remaining_time(Some(1), 12_000),
            Some(Duration::from_secs(48))
        );
        assert_eq!(remaining_time(Some(1), 70_000), Some(Duration::ZERO));
    }
}

/// Whether a provider event is saved and published at once rather than with the streaming
/// interval. Each write saves and publishes the whole discussion.
fn written_at_once(event: &providers::ProviderEvent, reply: &crate::storage::Message) -> bool {
    match event.kind.as_str() {
        "turn-id"
        | "turn-terminal"
        | "error"
        | "session"
        | "steering-confirmed"
        | "steering-unanswered"
        | "final-partial" => true,
        // Tool activity can arrive many times a second; only the first line is written at
        // once, the rest go with the streaming interval like the reply text.
        "activity" => reply.activity.is_empty(),
        "activity-detail" => {
            reply.activity_details.is_empty()
                && event.details.as_ref().is_some_and(|step| !step.append)
        }
        "delta" | "replace" => reply.content.is_empty() && !event.text.is_empty(),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::workspace_mismatch;

    #[test]
    fn only_the_first_tool_activity_is_written_at_once() {
        let event =
            |kind: &str, details: Option<serde_json::Value>| crate::providers::ProviderEvent {
                kind: kind.into(),
                text: "Running a synthetic command".into(),
                session_id: None,
                details: details.map(|value| serde_json::from_value(value).unwrap()),
            };
        let step = serde_json::json!({
            "id": "step-1", "kind": "command", "label": "Run", "status": "running",
            "command": null, "output": null, "error": null, "exitCode": null, "summary": null
        });
        let mut reply: crate::storage::Message = serde_json::from_value(serde_json::json!({
            "id": "reply-1", "role": "assistant", "agent": "codex", "content": "",
            "status": "running", "createdAt": 1
        }))
        .unwrap();

        assert!(super::written_at_once(&event("activity", None), &reply));
        assert!(super::written_at_once(
            &event("activity-detail", Some(step.clone())),
            &reply
        ));
        assert!(super::written_at_once(&event("delta", None), &reply));

        reply.activity.push("Running a synthetic command".into());
        reply
            .activity_details
            .push(serde_json::from_value(step.clone()).unwrap());
        reply.content.push_str("Partial text");
        assert!(!super::written_at_once(&event("activity", None), &reply));
        assert!(!super::written_at_once(
            &event("activity-detail", Some(step)),
            &reply
        ));
        assert!(!super::written_at_once(&event("delta", None), &reply));
        // Status changes still go out at once.
        assert!(super::written_at_once(&event("error", None), &reply));
        assert!(super::written_at_once(
            &event("turn-terminal", None),
            &reply
        ));
    }

    #[test]
    fn a_linked_codex_chat_in_another_folder_is_not_sent_to() {
        let root = tempfile::tempdir().unwrap();
        let shown = root.path().join("shown");
        let other = root.path().join("other");
        std::fs::create_dir(&shown).unwrap();
        std::fs::create_dir(&other).unwrap();
        let shown_text = shown.to_string_lossy().into_owned();
        let other_text = other.to_string_lossy().into_owned();

        let problem = workspace_mismatch(Some(&shown_text), Some(&other_text)).unwrap();
        assert!(problem.starts_with("Not sent"));
        assert!(problem.contains(&other_text) && problem.contains(&shown_text));

        // The same folder written differently still matches.
        assert_eq!(
            workspace_mismatch(Some(&shown_text), Some(&format!("{shown_text}\\"))),
            None
        );
        #[cfg(windows)]
        assert_eq!(
            workspace_mismatch(Some(&shown_text.to_uppercase()), Some(&shown_text)),
            None
        );
        // Nothing selected: the discussion shows the chat's own folder.
        assert_eq!(workspace_mismatch(None, Some(&other_text)), None);
        assert_eq!(workspace_mismatch(None, None), None);
        // A selected folder and no reported one: unknown where Codex works, so not sent.
        for reported in [None, Some(""), Some("  ")] {
            let problem = workspace_mismatch(Some(&shown_text), reported).unwrap();
            assert!(problem.starts_with("Not sent") && problem.contains(&shown_text));
        }
    }
}

use super::{
    claude_binding, claude_cli, codex_desktop, collaboration, current_settings, decision_runtime,
    decisions, lock, message, providers, publish_session, Engine, Settings,
};
use crate::request_routing;
use crate::storage::{self, Session};
use serde::Serialize;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::{mpsc, oneshot, watch};

/// Least time between two writes of a streaming reply.
const STREAM_WRITE_INTERVAL: Duration = Duration::from_millis(200);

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
    Codex(String),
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
    /// A change received inside the write interval and not written yet.
    unwritten: bool,
}

pub struct Run {
    app: AppHandle,
    engine: Arc<Engine>,
    id: String,
    entry: String,
    settings: Settings,
    original: String,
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
        entry: String,
        stops: std::collections::HashMap<String, watch::Receiver<bool>>,
    ) -> Self {
        Self {
            app,
            engine,
            id,
            entry,
            settings,
            original,
            stops,
            codex_files: None,
        }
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
        let mut spoken = Vec::new();
        let final_status = if let Some(second) = initial.get(1) {
            let (first, second) = tokio::join!(self.step(lead, None), self.step(second, None));
            spoken.extend([first.1, second.1].into_iter().flatten());
            [
                Status::Unconfirmed,
                Status::Failed,
                Status::NotSent,
                Status::Cancelled,
                Status::Complete,
            ]
            .into_iter()
            .find(|status| *status == first.0 || *status == second.0)
            .unwrap_or(Status::Failed)
        } else {
            let (mut status, mut previous) = self.step(lead, None).await;
            let mut author = lead.step.agent;
            let mut delivered = follow.is_empty();
            for next in follow {
                let Some(answer) = previous.take() else { break };
                if self.stopped(next.agent) {
                    status = Status::Cancelled;
                    break;
                }
                match self.append(next) {
                    Ok(turn) => {
                        (status, previous) = self.step(&turn, Some((author, &answer))).await;
                        delivered = matches!(
                            next.kind,
                            collaboration::StepKind::Final | collaboration::StepKind::Review
                        );
                    }
                    Err(_) => {
                        status = Status::Failed;
                        break;
                    }
                }
                author = next.agent;
            }
            if status == Status::Complete && delivered {
                spoken.extend(previous);
            }
            status
        };
        crate::queue_runtime::finish(&self.app, &self.engine, &self.id, &self.entry, final_status);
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
        let linked = if turn.step.agent == collaboration::Agent::Codex {
            session.provider_sessions.get("codex-desktop").cloned()
        } else {
            None
        };
        let desktop = turn.step.agent == collaboration::Agent::Codex
            && (linked.is_some() || session.desktop_draft);
        let progress = Mutex::new(Progress {
            reply,
            provider_id: None,
            claude_profile: None,
            not_sent: false,
            remote_terminal: false,
            last_write: Instant::now() - Duration::from_millis(100),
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
            // Changes held back by the write interval are written once it passes, even when the
            // agent then stays quiet (a long tool call), until the turn ends.
            tokio::select! {
                result = self.execute(turn, &session, linked.as_deref(), previous, &progress) => result,
                _ = self.write_held_back(turn.step.agent, &progress) => unreachable!(),
            }
        };
        if desktop || turn.step.agent == collaboration::Agent::Claude {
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
                if !desktop && result.session_id.is_some() {
                    progress.provider_id = result.session_id;
                }
                if !result.cancelled {
                    if let Some(mut audience) = progress.reply.decision_audience.clone() {
                        if let Some(route) = audience
                            .routes
                            .iter_mut()
                            .find(|route| route.agent == turn.step.agent.id())
                        {
                            if route.thread.is_none() && !desktop {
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
                } else if !desktop || progress.remote_terminal {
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
                        } else if desktop {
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

    async fn execute(
        &self,
        turn: &Scheduled,
        session: &Session,
        thread: Option<&str>,
        previous: Option<(collaboration::Agent, &str)>,
        progress: &Mutex<Progress>,
    ) -> Result<providers::ProviderResult, String> {
        let agent = turn.step.agent;
        let executable = match agent {
            collaboration::Agent::Codex => self.settings.codex_path.clone(),
            collaboration::Agent::Claude => self.settings.claude_path.clone(),
        };
        // Attachments go to Codex as turn inputs only with the user's own message.
        let codex_files = self
            .codex_files
            .as_ref()
            .filter(|_| agent == collaboration::Agent::Codex && previous.is_none());
        let desktop = agent == collaboration::Agent::Codex && (thread.is_some() || session.desktop_draft);
        // A message to Trayvora's own Codex follows its routing (C# VoiceOverlay.SendAsync).
        let routed = session
            .queue
            .iter()
            .find(|entry| entry.id == self.entry)
            .filter(|entry| {
                entry.recipient == "codex"
                    && agent == collaboration::Agent::Codex
                    && !desktop
                    && previous.is_none()
            });
        let route = match routed.map(|entry| {
            request_routing::resolve(
                &entry.text,
                entry.delivery.route(),
                crate::revqora::executable,
            )
        }) {
            None => request_routing::Resolved::Codex,
            Some(Ok(route)) => route,
            Some(Err(error)) => {
                lock(progress)?.not_sent = true;
                return Err(error);
            }
        };
        if route == request_routing::Resolved::LocalGit {
            return self.local_git(turn, session, progress).await;
        }
        // Codex gets the attachment listing here and the files' content as turn files.
        let original = match codex_files {
            Some((listing, _)) => listing,
            None => &self.original,
        };
        let prompt = decisions::with_instructions(&turn.step.prompt(original, previous));
        let prompt = match &route {
            request_routing::Resolved::Revqora(_) => {
                format!("{}{prompt}", crate::revqora::REQUEST_PREFIX)
            }
            _ => prompt,
        };
        let prompt = match routed {
            Some(_) => request_routing::with_local_results(
                prompt,
                request_routing::recent_local_results(&session.messages),
            ),
            None => prompt,
        };
        let sender = previous.map_or("user", |(author, _)| author.id());
        let (prompt, turn_files) = self.for_agent(
            agent,
            prompt,
            &format!("{sender}-to-{}", agent.id()),
            codex_files.map_or(&[][..], |(_, files)| files.as_slice()),
        )?;
        let stopped = self
            .stops
            .get(agent.id())
            .ok_or("Missing stop channel.")?
            .clone();
        if desktop {
            let executable = providers::native_codex(executable.as_deref())?;
            // Use the profile captured with this delivery, as reply recovery does.
            let profile = lock(progress)?
                .reply
                .decision_audience
                .as_ref()
                .and_then(|audience| audience.routes.iter().find(|route| route.agent == "codex"))
                .and_then(|route| route.profile.clone())
                .map(std::path::PathBuf::from);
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
            let mut client = codex_desktop::Client::connect(&executable, profile.as_deref()).await?;
            // The model chosen in Trayvora applies from this turn; Codex keeps it for the chat.
            client.set_turn_options(session.codex_model.as_deref(), session.codex_effort.as_deref());
            if *stopped.borrow() {
                return Err("Stopped before sending the message to Codex Desktop.".into());
            }
            let (actual, workspace) = if let Some(thread) = thread {
                let workspace = client.resume_with_workspace(thread).await?;
                // The linked chat keeps its own folder. Sending while the discussion shows another one
                // would let Codex work somewhere the user is not looking.
                if let Some(problem) =
                    workspace_mismatch(session.workspace.as_deref(), workspace.as_deref())
                {
                    lock(progress)?.not_sent = true;
                    return Err(problem);
                }
                (thread.to_owned(), workspace)
            } else {
                // Without a selected workspace, use the dated new-chat folder Codex Desktop uses itself.
                let selected_workspace = match session.workspace.as_deref() {
                    Some(path) => std::path::PathBuf::from(path),
                    None => crate::chat_folders::new_chat_folder()
                        .unwrap_or_else(|_| self.engine.working_directory.clone()),
                };
                let created = client.create_thread(&selected_workspace).await?;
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
            let marker = uuid::Uuid::new_v4().to_string();
            let prompt = format!("{prompt}\n\n{}", codex_desktop::dispatch_marker(&marker)?);
            let attachments = codex_desktop::attachment_input(&turn_files);
            let corrections = self.steering(agent)?;
            lock(progress)?.reply.source_workspace = workspace;
            self.persist_desktop_dispatch(progress, session, &actual, marker)?;
            let result = codex_desktop::run_turn_on_client(
                client,
                &actual,
                &prompt,
                &attachments,
                stopped,
                corrections,
                |event| self.receive(turn, Some(&actual), progress, event),
                |approval| {
                    request_approval(
                        &self.app,
                        &self.engine,
                        &self.id,
                        agent.id(),
                        approval.title,
                        approval.method,
                        approval.details,
                    )
                    .1
                },
            )
            .await;
            if thread.is_none() {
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
                .unwrap_or(true);
                if !listed {
                    self.receive(
                        turn,
                        Some(&actual),
                        progress,
                        providers::ProviderEvent {
                            details: None,
                            kind: "activity".into(),
                            text: "Close Codex Desktop once to see this chat in it.".into(),
                            session_id: None,
                        },
                    );
                }
            }
            result
        } else {
            let receive = |event| self.receive(turn, None, progress, event);
            let request = providers::ProviderRequest {
                provider: agent.id().into(),
                executable,
                workspace: if agent == collaboration::Agent::Claude {
                    claude_binding::workspace(session)
                        .map(|path| path.to_string_lossy().into_owned())
                } else {
                    session.workspace.clone()
                }
                .or_else(|| Some(self.engine.working_directory.to_string_lossy().into_owned())),
                session_id: if agent == collaboration::Agent::Claude {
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
                revqora: match route {
                    request_routing::Resolved::Revqora(path) => Some(path),
                    _ => None,
                },
            };
            lock(progress)?.reply.source_workspace = request.workspace.clone();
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
                let corrections = self.steering(agent)?;
                // A chat Trayvora started (not one linked from Claude's history) goes to Claude Desktop.
                let new_chat_workspace = request
                    .workspace
                    .clone()
                    .filter(|_| session.claude_binding.is_none());
                let result = claude_cli::run(
                    request,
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
                providers::run(request, stopped, receive).await
            }
        }
    }

    /// The direct Git route: the branch and HEAD of the discussion's workspace, read without Codex
    /// (C# VoiceOverlay.SendAsync with LocalActions.ReadGitHeadAsync).
    async fn local_git(
        &self,
        turn: &Scheduled,
        session: &Session,
        progress: &Mutex<Progress>,
    ) -> Result<providers::ProviderResult, String> {
        if self.stopped(turn.step.agent) {
            return Ok(providers::ProviderResult {
                text: String::new(),
                session_id: None,
                cancelled: true,
            });
        }
        let answer = match session.workspace.as_deref() {
            None => Err("Choose a workspace folder for this discussion first.".to_owned()),
            Some(folder) => {
                crate::workspace_actions::read_git_head(std::path::Path::new(folder)).await
            }
        };
        let answer = match answer {
            Ok(answer) => answer,
            Err(error) => {
                lock(progress)?.not_sent = true;
                return Err(error);
            }
        };
        lock(progress)?.reply.source_workspace = session.workspace.clone();
        self.receive(
            turn,
            None,
            progress,
            providers::ProviderEvent {
                details: None,
                kind: "activity".into(),
                text: request_routing::LOCAL_GIT_ACTIVITY.into(),
                session_id: None,
            },
        );
        Ok(providers::ProviderResult {
            text: answer,
            session_id: None,
            cancelled: false,
        })
    }

    fn persist_desktop_dispatch(
        &self,
        progress: &Mutex<Progress>,
        captured: &Session,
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
            if session.workspace != captured.workspace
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
            session
                .provider_sessions
                .insert("codex-desktop".into(), thread.into());
            session.desktop_draft = false;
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
        if let Some(provider_id) = event.session_id.filter(|_| thread.is_none()) {
            progress.provider_id = Some(provider_id);
        }
        let mut steering = None;
        match event.kind.as_str() {
            "turn-id" if thread.is_some() => {
                progress.reply.remote_thread_id = thread.map(str::to_owned);
                progress.reply.remote_turn_id = Some(event.text);
            }
            "turn-terminal" => progress.remote_terminal = true,
            "steering" => steering = Some(SteeringChange::Codex(event.text)),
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
        // Each write saves and publishes the whole discussion, so ordinary streaming text is
        // written at most five times a second; status changes are written at once.
        if (persist_immediately || progress.last_write.elapsed() >= STREAM_WRITE_INTERVAL)
            && self.persist(turn.step.agent, &progress, steering).is_ok()
        {
            progress.last_write = Instant::now();
            progress.unwritten = false;
        } else {
            progress.unwritten = true;
        }
    }

    /// Writes what `receive` held back once the write interval has passed. Never returns; the
    /// caller drops it when the turn ends.
    async fn write_held_back(&self, agent: collaboration::Agent, progress: &Mutex<Progress>) {
        loop {
            tokio::time::sleep(STREAM_WRITE_INTERVAL).await;
            let Ok(mut progress) = progress.lock() else {
                continue;
            };
            if progress.unwritten
                && progress.last_write.elapsed() >= STREAM_WRITE_INTERVAL
                && self.persist(agent, &progress, None).is_ok()
            {
                progress.last_write = Instant::now();
                progress.unwritten = false;
            }
        }
    }

    fn persist(
        &self,
        agent: collaboration::Agent,
        progress: &Progress,
        steering: Option<SteeringChange>,
    ) -> Result<(), String> {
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
                Some(SteeringChange::Codex(text)) => {
                    let mut update = message("user", agent.id(), text, "complete");
                    update.delivery_id = Some(self.entry.clone());
                    session.messages.insert(index, update);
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
        let (snapshot, ()) = if progress.reply.status == "running" {
            self.engine.store.update_session(&self.id, edit)
        } else {
            self.engine
                .store
                .update_session_preserving_reply(&self.id, edit)
        }?;
        publish_session(&self.app, &snapshot);
        Ok(())
    }
}

/// Whether a provider event is saved and published at once rather than with the streaming
/// interval. Each write saves and publishes the whole discussion.
fn written_at_once(event: &providers::ProviderEvent, reply: &crate::storage::Message) -> bool {
    match event.kind.as_str() {
        "turn-id"
        | "steering"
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
        let event = |kind: &str, details: Option<serde_json::Value>| crate::providers::ProviderEvent {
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
        assert!(super::written_at_once(&event("activity-detail", Some(step.clone())), &reply));
        assert!(super::written_at_once(&event("delta", None), &reply));

        reply.activity.push("Running a synthetic command".into());
        reply.activity_details.push(serde_json::from_value(step.clone()).unwrap());
        reply.content.push_str("Partial text");
        assert!(!super::written_at_once(&event("activity", None), &reply));
        assert!(!super::written_at_once(&event("activity-detail", Some(step)), &reply));
        assert!(!super::written_at_once(&event("delta", None), &reply));
        // Status changes still go out at once.
        assert!(super::written_at_once(&event("error", None), &reply));
        assert!(super::written_at_once(&event("turn-terminal", None), &reply));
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
        assert_eq!(workspace_mismatch(Some(&shown_text), Some(&format!("{shown_text}\\"))), None);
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
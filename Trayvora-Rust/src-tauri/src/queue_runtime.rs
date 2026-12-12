use super::{
    attachment_prompt, codex_desktop, collaboration, current_settings, decision_runtime,
    delivery_runtime, lock, message, providers, publish_session, Engine,
};
use crate::queue::{self, Entry, Status};
use crate::storage::{self, Session};
use std::{collections::HashMap, sync::Arc, time::Duration};
use tauri::AppHandle;
use tokio::sync::{mpsc, watch};

pub struct Job {
    pub stops: HashMap<String, watch::Sender<bool>>,
    pub steering: HashMap<String, mpsc::Sender<codex_desktop::Steering>>,
}
impl Job {
    pub fn stop_all(&self) {
        for stop in self.stops.values() {
            stop.send_replace(true);
        }
    }
}

pub type Jobs = HashMap<String, HashMap<String, Job>>;

struct Ready {
    entry_id: String,
    prompt: String,
    /// Attachment listing without inlined text, and the files for Codex turn inputs.
    codex_files: Option<(String, Vec<codex_desktop::TurnAttachment>)>,
    initial: Vec<delivery_runtime::Scheduled>,
    follow: Vec<collaboration::Step>,
    lanes: Vec<String>,
}

pub fn pump(app: &AppHandle, engine: &Arc<Engine>, id: &str) -> Result<Session, String> {
    let settings = current_settings(engine)?;
    let mut jobs = lock(&engine.jobs)?;
    let busy_agents = jobs
        .get(id)
        .into_iter()
        .flat_map(|jobs| jobs.values())
        .flat_map(|job| job.stops.keys().cloned())
        .collect::<Vec<_>>();
    let (snapshot, prepared) = engine.store.update_session(id, |session| {
        let mut prepared = Vec::new();
        if session.queue_paused {
            return Ok(prepared);
        }
        for index in 0..session.queue.len() {
            if session.queue[index].status != Status::Queued {
                continue;
            }
            if let Err(error) = session.queue[index].validate() {
                mark_not_sent(session, index, error);
            }
        }
        loop {
            let runnable = queue::select_ready(&session.queue, &busy_agents);
            if runnable.is_empty() {
                break;
            }
            for index in runnable {
                let mut entry = session.queue[index].clone();
                if let Some(pinned) = &entry.voice_route {
                    let actual = crate::voice_runtime::route(session, &settings, &entry.recipient);
                    if actual.as_ref() != Ok(pinned) {
                        mark_not_sent(session, index, "The recorded voice route changed. Review the transcript before resending.".into());
                        continue;
                    }
                }
                if let Some(route) = &entry.decision_route {
                    match decision_runtime::route_for(session, &settings, route) {
                        Ok(actual) => {
                            entry.decision_route = Some(actual.clone());
                            session.queue[index].decision_route = Some(actual);
                        }
                        Err(error) => {
                            mark_not_sent(session, index, error);
                            continue;
                        }
                    }
                }
                let prompt = match attachment_prompt(engine, id, &entry.text, &entry.attachment_ids)
                {
                    Ok(prompt) => prompt,
                    Err(error) => {
                        mark_not_sent(session, index, error);
                        continue;
                    }
                };
                // Codex receives attachments as turn inputs: images as images, text whole.
                let codex_files = if entry.attachment_ids.is_empty()
                    || !entry.touches.iter().any(|agent| agent == "codex")
                {
                    Ok(None)
                } else {
                    engine
                        .attachments
                        .prompt(id, &entry.text, &entry.attachment_ids, false)
                        .and_then(|listing| {
                            Ok(Some((
                                listing,
                                engine.attachments.turn_files(id, &entry.attachment_ids)?,
                            )))
                        })
                };
                let codex_files = match codex_files {
                    Ok(files) => files,
                    Err(error) => {
                        mark_not_sent(session, index, error);
                        continue;
                    }
                };
                let plan = collaboration::plan(&entry.recipient, Some(entry.delivery))?;
                session.queue[index].status = Status::Running;
                if let Some(post) = session
                    .messages
                    .iter_mut()
                    .find(|post| post.id == entry.post_id)
                {
                    post.status = "running".into();
                }
                let audience = decision_runtime::capture(session, &settings, &entry.touches);
                let initial = plan
                    .initial
                    .into_iter()
                    .map(|step| {
                        delivery_runtime::Scheduled::add_to(
                            session,
                            step,
                            &entry.id,
                            Some(&entry.post_id),
                            Some(audience.clone()),
                        )
                    })
                    .collect();
                prepared.push(Ready {
                    entry_id: entry.id,
                    prompt,
                    codex_files,
                    initial,
                    follow: plan.follow,
                    lanes: entry.touches,
                });
            }
        }
        if !prepared.is_empty() {
            session.updated_at = storage::now();
        }
        Ok(prepared)
    })?;

    for next in prepared {
        let mut stops = HashMap::new();
        let mut receivers = HashMap::new();
        for lane in next.lanes {
            let (stop, receive) = watch::channel(false);
            receivers.insert(lane.clone(), receive);
            stops.insert(lane, stop);
        }
        jobs.entry(id.into()).or_default().insert(
            next.entry_id.clone(),
            Job {
                stops,
                steering: HashMap::new(),
            },
        );
        let run = delivery_runtime::Run::new(
            app.clone(),
            engine.clone(),
            settings.clone(),
            next.prompt,
            id.to_owned(),
            next.entry_id,
            receivers,
        )
        .with_codex_files(next.codex_files);
        tauri::async_runtime::spawn(run.finish(next.initial, next.follow));
    }
    publish_session(app, &snapshot);
    Ok(snapshot)
}

fn mark_not_sent(session: &mut Session, index: usize, reason: String) {
    session.queue[index].status = Status::NotSent;
    let post_id = session.queue[index].post_id.clone();
    if let Some(post) = session
        .messages
        .iter_mut()
        .find(|message| message.id == post_id)
    {
        post.status = "not-sent".into();
        post.error = Some(reason);
    }
    if session.queue[index].decision_route.is_some() {
        decision_runtime::refresh_post(session, &post_id);
    }
}

pub fn enqueue(
    app: &AppHandle,
    engine: &Arc<Engine>,
    id: &str,
    entry: Entry,
) -> Result<Session, String> {
    enqueue_checked(app, engine, id, entry, |_| Ok(()))
}

pub(crate) fn enqueue_checked(
    app: &AppHandle,
    engine: &Arc<Engine>,
    id: &str,
    entry: Entry,
    validate: impl FnOnce(&Session) -> Result<(), String>,
) -> Result<Session, String> {
    let mut entry = entry;
    if let Ok(settings) = engine.store.load_settings() {
        entry.delivery = entry
            .delivery
            .with_default_rounds(crate::shell_settings::discussion_rounds(&settings));
    }
    {
        let _jobs = lock(&engine.jobs)?;
        // Validates the attachments; their content is read when the message is sent.
        engine
            .attachments
            .prompt(id, &entry.text, &entry.attachment_ids, false)?;
        engine.store.update_session(id, |session| {
            validate(session)?;
            if session
                .queue
                .iter()
                .filter(|item| item.status == Status::Queued)
                .count()
                >= 100
            {
                return Err("The discussion already has 100 queued messages.".into());
            }
            // Completed deliveries are reflected permanently in the transcript, not in the queue.
            session.queue.retain(|item| {
                item.decision_route.is_some()
                    || !matches!(
                        item.status,
                        Status::Complete | Status::Cancelled | Status::Failed
                    )
            });
            if session.messages.is_empty() && session.title == "New session" {
                session.title = entry
                    .text
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
                    .chars()
                    .take(72)
                    .collect();
            }
            let mut post = message("user", &entry.recipient, entry.text.clone(), "queued");
            post.id = entry.post_id.clone();
            post.delivery_id = Some(entry.id.clone());
            post.attachment_ids = entry.attachment_ids.clone();
            if let Some(draft) = session.draft.as_mut() {
                draft.consume(&entry);
            }
            session.messages.push(post);
            session.queue.push(entry);
            session.updated_at = storage::now();
            Ok(())
        })?;
    }
    pump(app, engine, id)
}

pub fn pause(
    app: &AppHandle,
    engine: &Arc<Engine>,
    id: &str,
    paused: bool,
) -> Result<Session, String> {
    let snapshot = {
        let _jobs = lock(&engine.jobs)?;
        engine
            .store
            .update_session(id, |session| {
                session.queue_paused = paused;
                Ok(())
            })?
            .0
    };
    if paused {
        publish_session(app, &snapshot);
        Ok(snapshot)
    } else {
        pump(app, engine, id)
    }
}

pub fn edit_queued(
    app: &AppHandle,
    engine: &Engine,
    id: &str,
    entry_id: &str,
    text: &str,
) -> Result<Session, String> {
    let text = text.trim();
    if text.is_empty() || !queue::within_typed_limit(text) {
        return Err(queue::TYPED_LIMIT_ERROR.into());
    }
    let _jobs = lock(&engine.jobs)?;
    let snapshot = engine
        .store
        .update_session(id, |session| {
            let entry = session
                .queue
                .iter_mut()
                .find(|entry| entry.id == entry_id && entry.status == Status::Queued)
                .ok_or("This message has already left the queue.")?;
            if entry.decision_route.is_some() {
                return Err("A recorded decision cannot be edited in the queue.".into());
            }
            entry.text = text.to_owned();
            if let Some(post) = session
                .messages
                .iter_mut()
                .find(|message| message.id == entry.post_id)
            {
                post.content = text.to_owned();
            }
            Ok(())
        })?
        .0;
    publish_session(app, &snapshot);
    Ok(snapshot)
}

pub fn remove_queued(
    app: &AppHandle,
    engine: &Arc<Engine>,
    id: &str,
    entry_id: &str,
) -> Result<Session, String> {
    {
        let _jobs = lock(&engine.jobs)?;
        engine.store.update_session(id, |session| {
            let index = session
                .queue
                .iter()
                .position(|entry| entry.id == entry_id && entry.status == Status::Queued)
                .ok_or("This message has already left the queue.")?;
            mark_not_sent(
                session,
                index,
                "Removed from the queue before sending.".into(),
            );
            Ok(())
        })?;
    }
    pump(app, engine, id)
}

pub fn retry_unsent(
    app: &AppHandle,
    engine: &Arc<Engine>,
    id: &str,
    entry_id: &str,
) -> Result<Session, String> {
    let settings = current_settings(engine)?;
    let (snapshot, is_decision) = {
        let _jobs = lock(&engine.jobs)?;
        engine.store.update_session(id, |session| {
            let index = session
                .queue
                .iter()
                .position(|entry| entry.id == entry_id && entry.status == Status::NotSent)
                .ok_or("Only a message known to be unsent can be retried.")?;
            let entry = session.queue[index].clone();
            if let Some(route) = &entry.decision_route {
                let actual = decision_runtime::route_for(session, &settings, route)?;
                if session
                    .queue
                    .iter()
                    .filter(|item| item.status == Status::Queued)
                    .count()
                    >= 100
                {
                    return Err("The discussion already has 100 queued messages.".into());
                }
                session.queue[index].decision_route = Some(actual);
                session.queue[index].status = Status::Queued;
                decision_runtime::refresh_post(session, &entry.post_id);
                return Ok(true);
            }
            if session
                .draft
                .as_ref()
                .is_some_and(|draft| !draft.text.trim().is_empty())
            {
                return Err(
                    "Finish or clear the current draft before restoring another message.".into(),
                );
            }
            let mut draft = queue::Draft::from(&entry);
            draft.delivery = draft.delivery.without_removed_route();
            session.draft = Some(draft);
            session.queue[index].status = Status::Cancelled;
            Ok(false)
        })?
    };
    publish_session(app, &snapshot);
    if is_decision {
        pump(app, engine, id).or(Ok(snapshot))
    } else {
        Ok(snapshot)
    }
}

pub fn resolve_unconfirmed(
    app: &AppHandle,
    engine: &Arc<Engine>,
    id: &str,
    entry_id: &str,
) -> Result<Session, String> {
    {
        let _jobs = lock(&engine.jobs)?;
        engine.store.update_session(id, |session| {
            let entry = session
                .queue
                .iter_mut()
                .find(|entry| entry.id == entry_id && entry.status == Status::Unconfirmed)
                .ok_or("This delivery no longer holds the queue.")?;
            // Preserve the transcript's uncertainty while releasing the scheduler reservation.
            entry.status = Status::Cancelled;
            Ok(())
        })?;
    }
    pump(app, engine, id)
}

pub fn stop_session(app: &AppHandle, engine: &Engine, id: &str) -> Result<(), String> {
    let jobs = lock(&engine.jobs)?;
    let snapshot = engine.store.update_session(id, |session| {
        for index in 0..session.queue.len() {
            if session.queue[index].status == Status::Queued {
                mark_not_sent(session, index, "Stopped before sending.".into());
            }
        }
        Ok(())
    });
    if let Some(jobs) = jobs.get(id) {
        for job in jobs.values() {
            job.stop_all();
        }
    }
    delivery_runtime::cancel_approvals(app, engine, id, None);
    publish_session(app, &snapshot?.0);
    Ok(())
}

pub fn finish(app: &AppHandle, engine: &Arc<Engine>, id: &str, entry_id: &str, status: Status) {
    {
        let Ok(mut jobs) = engine.jobs.lock() else {
            return;
        };
        let snapshot = engine.store.update_session(id, |session| {
            let entry = session
                .queue
                .iter_mut()
                .find(|entry| entry.id == entry_id && entry.status == Status::Running)
                .ok_or("The active delivery is missing.")?;
            entry.status = status;
            let post_id = entry.post_id.clone();
            if entry.decision_route.is_some() {
                if status == Status::NotSent {
                    let error = session
                        .messages
                        .iter()
                        .filter(|reply| {
                            reply.role == "assistant"
                                && reply.delivery_id.as_deref() == Some(entry_id)
                        })
                        .filter_map(|reply| reply.error.clone())
                        .last();
                    if let Some(post) = session
                        .messages
                        .iter_mut()
                        .find(|message| message.id == post_id)
                    {
                        post.error = error;
                    }
                }
                decision_runtime::refresh_post(session, &post_id);
                return Ok(());
            }
            let not_sent_error = (status == Status::NotSent)
                .then(|| {
                    session
                        .messages
                        .iter()
                        .rev()
                        .find(|reply| {
                            reply.role == "assistant"
                                && reply.delivery_id.as_deref() == Some(entry_id)
                        })
                        .and_then(|reply| reply.error.clone())
                })
                .flatten();
            if let Some(post) = session
                .messages
                .iter_mut()
                .find(|message| message.id == post_id)
            {
                post.status = match status {
                    Status::Unconfirmed => "unconfirmed",
                    Status::NotSent => "not-sent",
                    _ => "complete",
                }
                .into();
                post.error = not_sent_error;
            }
            Ok(())
        });
        if let Some(active) = jobs.get_mut(id) {
            active.remove(entry_id);
            if active.is_empty() {
                jobs.remove(id);
            }
        }
        if let Ok((snapshot, ())) = snapshot {
            publish_session(app, &snapshot);
        }
    }
    let _ = pump(app, engine, id);
}

pub fn can_check_reply(reply: &crate::storage::Message) -> bool {
    reply.role == "assistant"
        && reply.agent == "codex"
        && matches!(
            reply.status.as_str(),
            "unconfirmed" | "cancelled" | "failed"
        )
        && reply.remote_thread_id.is_some()
        && (reply.remote_turn_id.is_some() || reply.desktop_delivery_marker.is_some())
}

pub async fn check_reply(
    app: &AppHandle,
    engine: &Arc<Engine>,
    id: &str,
    message_id: &str,
    mut stop: watch::Receiver<bool>,
    automatic: bool,
) -> Result<Session, String> {
    if *stop.borrow() {
        return Err("The Codex reply check was cancelled.".into());
    }
    let (thread, turn, marker, route) = {
        let session = engine.store.get_session(id)?;
        let reply = session
            .messages
            .iter()
            .find(|reply| reply.id == message_id)
            .ok_or("The saved reply does not exist.")?;
        if !can_check_reply(reply) {
            return Err("This reply has no pending Codex history to check.".into());
        }
        (
            reply
                .remote_thread_id
                .clone()
                .ok_or("No Codex thread ID was confirmed.")?,
            reply.remote_turn_id.clone(),
            reply.desktop_delivery_marker.clone(),
            reply
                .decision_audience
                .as_ref()
                .and_then(|audience| audience.routes.iter().find(|route| route.agent == "codex"))
                .cloned(),
        )
    };
    let configured = match &route {
        Some(route) => route.executable.clone(),
        None => current_settings(engine)?.codex_path,
    };
    let profile = route
        .as_ref()
        .and_then(|route| route.profile.as_deref())
        .map(std::path::Path::new);
    if route.as_ref().is_some_and(|route| route.profile.is_none())
        && std::env::var_os("CODEX_HOME").is_some_and(|path| !path.is_empty())
    {
        return Err("Select the original Codex profile before checking the reply.".into());
    }
    let executable = providers::native_codex(configured.as_deref())?;
    let fetch = tokio::time::timeout(Duration::from_secs(35), async {
        if let Some(turn) = &turn {
            codex_desktop::recover_reply(&executable, profile, &thread, turn).await
        } else if let Some(marker) = &marker {
            codex_desktop::recover_dispatch(&executable, profile, &thread, None, marker).await
        } else {
            Err("No Codex turn ID or delivery marker was saved.".into())
        }
    });
    let recovered = tokio::select! {
        _ = stop.changed() => return Err("The Codex reply check was cancelled.".into()),
        result = fetch => result.map_err(|_| "Codex did not return the original reply in time.")??,
    };
    if !recovered.complete {
        return Err(format!(
            "The original Codex reply is still unconfirmed ({}).",
            recovered.status
        ));
    }
    let snapshot = {
        let _jobs = lock(&engine.jobs)?;
        let _current = engine.recovery.commit_guard(&stop)?;
        let (snapshot, ()) = engine
            .store
            .update_session_preserving_reply(id, |session| {
                let reply = session
                    .messages
                    .iter_mut()
                    .find(|reply| reply.id == message_id)
                    .ok_or("The saved reply does not exist.")?;
                if reply.remote_thread_id.as_deref() != Some(&thread)
                    || reply.remote_turn_id != turn
                    || reply.desktop_delivery_marker != marker
                    || !can_check_reply(reply)
                {
                    return Err("The saved reply changed during recovery.".into());
                }
                reply.status = if recovered.status == "completed" {
                    "complete"
                } else {
                    "failed"
                }
                .into();
                reply.remote_turn_id = Some(recovered.turn_id);
                if !recovered.text.is_empty() {
                    reply.content = recovered.text;
                }
                reply.error = (recovered.status != "completed")
                    .then(|| "Codex reports that the original turn failed.".into());
                if recovered.status == "completed" && reply.decision.is_none() {
                    if let Some(audience) = reply.decision_audience.clone() {
                        reply.decision = crate::decisions::parse(&reply.content, audience);
                    }
                }
                let delivery = reply.delivery_id.clone();
                if let Some(delivery) = delivery {
                    let unresolved = session.messages.iter().any(|message| {
                        message.delivery_id.as_deref() == Some(&delivery)
                            && message.role == "assistant"
                            && message.status == "unconfirmed"
                    });
                    if !unresolved {
                        if let Some(entry) = session.queue.iter_mut().find(|entry| {
                            entry.id == delivery && entry.status == Status::Unconfirmed
                        }) {
                            entry.status = if recovered.status == "completed" {
                                Status::Complete
                            } else {
                                Status::Failed
                            };
                            let post_id = entry.post_id.clone();
                            if entry.decision_route.is_some() {
                                decision_runtime::refresh_post(session, &post_id);
                            } else if let Some(post) = session
                                .messages
                                .iter_mut()
                                .find(|message| message.id == post_id)
                            {
                                post.status = "complete".into();
                                post.error = None;
                            }
                        }
                    }
                }
                Ok(())
            })?;
        snapshot
    };
    publish_session(app, &snapshot);
    if automatic {
        Ok(snapshot)
    } else {
        pump(app, engine, id).or(Ok(snapshot))
    }
}

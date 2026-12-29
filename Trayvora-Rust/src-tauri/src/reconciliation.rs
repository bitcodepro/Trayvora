use crate::{lock, queue_runtime, storage::Session, Engine};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard},
};
use tauri::AppHandle;
use tokio::sync::watch;

type Key = (String, String);
type Outcome = Arc<Result<Session, String>>;

#[derive(Default)]
pub struct Recovery {
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    active: Option<(String, watch::Sender<bool>)>,
    checks: HashMap<Key, Arc<Check>>,
}

struct Check {
    automatic: bool,
    stop: watch::Sender<bool>,
    outcome: watch::Sender<Option<Outcome>>,
}

impl Recovery {
    pub fn activate(
        &self,
        app: AppHandle,
        engine: Arc<Engine>,
        id: Option<String>,
    ) -> Result<(), String> {
        let next = {
            let mut state = lock(&self.state)?;
            if state.active.as_ref().map(|(id, _)| id) == id.as_ref() {
                return Ok(());
            }
            if let Some((previous, stop)) = state.active.take() {
                stop.send_replace(true);
                cancel_checks(&mut state, &previous, true);
            }
            id.map(|id| {
                let (stop, receive) = watch::channel(false);
                state.active = Some((id.clone(), stop));
                (id, receive)
            })
        };
        if let Some((id, mut view)) = next {
            tauri::async_runtime::spawn(async move {
                let reader = engine.clone();
                let room = id.clone();
                let Ok(Ok(session)) = tauri::async_runtime::spawn_blocking(move || {
                    reader.store.get_session(&room)
                }).await else {
                    return;
                };
                let candidates = session
                    .messages
                    .iter()
                    .filter(|reply| {
                        queue_runtime::can_check_reply(reply) && reply.status != "failed"
                    })
                    .map(|reply| reply.id.clone())
                    .collect::<Vec<_>>();
                for message in candidates {
                    if *view.borrow() {
                        break;
                    }
                    let result = start(&app, &engine, &id, &message, Some(&view));
                    let Ok(result) = result else { break };
                    tokio::select! {
                        _ = view.changed() => break,
                        _ = wait(result) => {}
                    }
                }
            });
        }
        Ok(())
    }

    /// A captured check holds this guard through the commit, serializing it with cancellation.
    pub fn commit_guard(
        &self,
        stop: &watch::Receiver<bool>,
    ) -> Result<MutexGuard<'_, impl Sized>, String> {
        let guard = lock(&self.state)?;
        if *stop.borrow() {
            return Err("The Codex reply check was cancelled.".into());
        }
        Ok(guard)
    }

    pub fn cancel_session(&self, id: &str) {
        if let Ok(mut state) = self.state.lock() {
            if state
                .active
                .as_ref()
                .is_some_and(|(active, _)| active == id)
            {
                if let Some((_, stop)) = state.active.take() {
                    stop.send_replace(true);
                }
            }
            cancel_checks(&mut state, id, false);
        }
    }
}

fn cancel_checks(state: &mut State, id: &str, automatic_only: bool) {
    state.checks.retain(|(session, _), check| {
        if session == id && (!automatic_only || check.automatic) {
            check.stop.send_replace(true);
            false
        } else {
            true
        }
    });
}

pub async fn check(
    app: &AppHandle,
    engine: &Arc<Engine>,
    id: &str,
    message: &str,
) -> Result<Session, String> {
    wait(start(app, engine, id, message, None)?).await
}

fn start(
    app: &AppHandle,
    engine: &Arc<Engine>,
    id: &str,
    message: &str,
    view: Option<&watch::Receiver<bool>>,
) -> Result<watch::Receiver<Option<Outcome>>, String> {
    let key = (id.to_owned(), message.to_owned());
    let (task, cancel, result) = {
        let mut state = lock(&engine.recovery.state)?;
        if view.is_some_and(|view| *view.borrow()) {
            return Err("The discussion is no longer open.".into());
        }
        if let Some(task) = state.checks.get(&key) {
            return Ok(task.outcome.subscribe());
        }
        let (stop, cancel) = watch::channel(false);
        let (outcome, result) = watch::channel(None);
        let task = Arc::new(Check {
            automatic: view.is_some(),
            stop,
            outcome,
        });
        state.checks.insert(key.clone(), task.clone());
        (task, cancel, result)
    };
    let app = app.clone();
    let engine = engine.clone();
    tauri::async_runtime::spawn(async move {
        let found =
            queue_runtime::check_reply(&app, &engine, &key.0, &key.1, cancel, task.automatic).await;
        task.outcome.send_replace(Some(Arc::new(found)));
        if let Ok(mut state) = engine.recovery.state.lock() {
            if state
                .checks
                .get(&key)
                .is_some_and(|active| Arc::ptr_eq(active, &task))
            {
                state.checks.remove(&key);
            }
        }
    });
    Ok(result)
}

async fn wait(mut outcome: watch::Receiver<Option<Outcome>>) -> Result<Session, String> {
    loop {
        if let Some(result) = outcome.borrow_and_update().as_ref() {
            return result.as_ref().clone();
        }
        outcome
            .changed()
            .await
            .map_err(|_| "The Codex reply check ended before returning a result.")?;
    }
}

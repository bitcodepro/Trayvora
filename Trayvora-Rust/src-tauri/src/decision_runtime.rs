use crate::{
    claude_binding, current_settings,
    decisions::{self, Audience, Route},
    lock, message, publish_session,
    queue::{Entry, Status},
    queue_runtime,
    storage::{self, Session},
    Engine, Settings,
};
use std::sync::Arc;
use tauri::AppHandle;
use uuid::Uuid;

pub fn rotate_binding(session: &mut Session, agent: &str) {
    session
        .route_bindings
        .insert(agent.into(), Uuid::new_v4().to_string());
}

pub fn capture(session: &Session, settings: &Settings, agents: &[String]) -> Audience {
    let routes = agents
        .iter()
        .map(|agent| {
            let desktop = agent == "codex"
                && (session.desktop_draft
                    || session.provider_sessions.contains_key("codex-desktop"));
            let claude = agent == "claude";
            let linked = desktop || (claude && session.claude_binding.is_some());
            let executable = if agent == "codex" {
                &settings.codex_path
            } else {
                &settings.claude_path
            };
            let generation = session
                .route_bindings
                .get(agent)
                .cloned()
                .unwrap_or_else(|| format!("{}:{agent}", session.id));
            let profile = if claude {
                claude_binding::profile(session, settings)
                    .ok()
                    .filter(|active| {
                        session.claude_binding.is_some()
                            || std::env::var_os("CLAUDE_CONFIG_DIR")
                                .is_some_and(|path| !path.is_empty())
                            || crate::claude_history::profile(None).ok().as_ref() != Some(active)
                    })
                    .map(|path| path.to_string_lossy().into_owned())
            } else {
                std::env::var("CODEX_HOME")
                    .ok()
                    .filter(|path| !path.is_empty())
            };
            let thread = if claude {
                claude_binding::thread(session).map(str::to_owned)
            } else {
                let provider = if desktop { "codex-desktop" } else { "codex" };
                session.provider_sessions.get(provider).cloned()
            };
            let workspace = if claude {
                claude_binding::workspace(session).map(|path| path.to_string_lossy().into_owned())
            } else {
                session.effective_workspace().map(str::to_owned)
            };
            Route {
                agent: agent.clone(),
                binding: generation,
                profile,
                thread,
                linked,
                workspace,
                executable: executable
                    .as_ref()
                    .map(|path| path.trim().to_owned())
                    .filter(|path| !path.is_empty()),
            }
        })
        .collect();
    Audience { routes }
}

pub fn route_for(session: &Session, settings: &Settings, route: &Route) -> Result<Route, String> {
    let expected = Audience {
        routes: vec![route.clone()],
    };
    let current = capture(session, settings, std::slice::from_ref(&route.agent));
    decisions::validate_routes(&expected, &current)?
        .routes
        .into_iter()
        .next()
        .ok_or("The original decision route is missing.".into())
}

pub fn resolve(
    app: &AppHandle,
    engine: &Arc<Engine>,
    id: &str,
    message_id: &str,
    option_index: usize,
) -> Result<Session, String> {
    let settings = current_settings(engine)?;
    let snapshot = {
        let _jobs = lock(&engine.jobs)?;
        engine
            .store
            .update_session(id, |session| {
                let index = session
                    .messages
                    .iter()
                    .position(|item| {
                        item.id == message_id
                            && item.role == "assistant"
                            && item.status == "complete"
                    })
                    .ok_or("The completed decision request is no longer available.")?;
                let card = session.messages[index]
                    .decision
                    .as_ref()
                    .ok_or("This reply has no saved decision.")?;
                let text = decisions::reply_text(card, option_index)?;
                let agents = card
                    .audience
                    .routes
                    .iter()
                    .map(|route| route.agent.clone())
                    .collect::<Vec<_>>();
                let audience = decisions::validate_routes(
                    &card.audience,
                    &capture(session, &settings, &agents),
                )?;
                // The author must receive the choice in its own verified thread.
                if audience.routes.iter().any(|route| {
                    route.agent == session.messages[index].agent && route.thread.is_none()
                }) {
                    return Err("Trayvora could not confirm the original agent chat.".into());
                }
                let limit = session
                    .queue
                    .iter()
                    .filter(|entry| entry.status == Status::Queued)
                    .count();
                if limit + audience.routes.len() > 100 {
                    return Err("The discussion already has 100 queued messages.".into());
                }
                let recipient = if audience.routes.len() == 2 {
                    "both"
                } else {
                    audience.routes[0].agent.as_str()
                };
                let mut post = message("user", recipient, text.clone(), "queued");
                post.resolves_decision = Some(message_id.into());
                let mut entries = Vec::new();
                for route in audience.routes.iter().cloned() {
                    let mut entry = Entry::new(
                        route.agent.clone(),
                        text.clone(),
                        Vec::new(),
                        Default::default(),
                    )?;
                    entry.post_id = post.id.clone();
                    entry.decision_route = Some(route);
                    entries.push(entry);
                }
                let card = session.messages[index]
                    .decision
                    .as_mut()
                    .ok_or("The decision card is missing.")?;
                card.audience = audience;
                card.resolution_post_id = Some(post.id.clone());
                session.messages.push(post);
                session.queue.extend(entries);
                session.updated_at = storage::now();
                Ok(())
            })?
            .0
    };
    // The choice was committed. An error preparing delivery must not turn it into a second choice.
    publish_session(app, &snapshot);
    queue_runtime::pump(app, engine, id).or(Ok(snapshot))
}

pub fn refresh_post(session: &mut Session, post_id: &str) {
    let statuses = session
        .queue
        .iter()
        .filter(|entry| entry.post_id == post_id && entry.decision_route.is_some())
        .map(|entry| entry.status)
        .collect::<Vec<_>>();
    let status = if statuses.contains(&Status::Unconfirmed) {
        "unconfirmed"
    } else if statuses.contains(&Status::Running) {
        "running"
    } else if statuses.contains(&Status::Queued) {
        "queued"
    } else if statuses.contains(&Status::NotSent) {
        "not-sent"
    } else if statuses.iter().all(|status| *status == Status::Complete) {
        "complete"
    } else {
        "incomplete"
    };
    if let Some(post) = session
        .messages
        .iter_mut()
        .find(|message| message.id == post_id)
    {
        post.status = status.into();
        if !statuses.contains(&Status::NotSent) {
            post.error = None;
        }
    }
}

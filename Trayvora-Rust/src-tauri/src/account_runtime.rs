use crate::{
    account_login,
    account_probe::{self, AccountState, AccountStatus},
    claude_binding, claude_history, current_settings, explorer_runtime, lock, AppState, Engine,
    Session,
};
use serde::Serialize;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
use tokio::sync::watch;
use uuid::Uuid;

const MAX_ROUTES: usize = 96;
const STATUS_TTL: Duration = Duration::from_secs(30);

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct ProfileKey {
    agent: &'static str,
    identity: Option<PathBuf>,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct Route {
    profile_key: ProfileKey,
    transport: &'static str,
    executable: Option<String>,
    profile: Option<PathBuf>,
    workspace: PathBuf,
    error: Option<String>,
}

#[derive(Clone)]
struct Cached {
    checked: Instant,
    epoch: u64,
    status: AccountStatus,
}

struct ProbeSlot {
    route_id: String,
    epoch: AtomicU64,
    cached: tokio::sync::Mutex<Option<Cached>>,
}

impl Default for ProbeSlot {
    fn default() -> Self {
        Self {
            route_id: Uuid::new_v4().to_string(),
            epoch: AtomicU64::new(0),
            cached: Default::default(),
        }
    }
}

struct Login {
    route_id: String,
    stop: watch::Sender<bool>,
}

#[derive(Default)]
pub(crate) struct Accounts {
    probes: Mutex<HashMap<Route, Arc<ProbeSlot>>>,
    logins: Mutex<HashMap<ProfileKey, Login>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Row {
    agent: &'static str,
    status: AccountStatus,
    route_id: String,
    profile_label: String,
}

fn agent(value: &str) -> Result<&'static str, String> {
    match value {
        "codex" => Ok("codex"),
        "claude" => Ok("claude"),
        _ => Err("Choose Codex or Claude.".into()),
    }
}

fn canonical_profile(path: PathBuf) -> PathBuf {
    path.canonicalize()
        .ok()
        .or_else(|| {
            let parent = path.parent()?.canonicalize().ok()?;
            Some(parent.join(path.file_name()?))
        })
        .unwrap_or(path)
}

fn codex_profile() -> Result<Option<PathBuf>, String> {
    let path = std::env::var_os("CODEX_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    if path.as_ref().is_some_and(|path| !path.is_absolute()) {
        return Err("Set CODEX_HOME to an absolute profile folder.".into());
    }
    Ok(path.map(canonical_profile))
}

fn default_codex_profile() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(|home| PathBuf::from(home).join(".codex"))
        .filter(|path| path.is_absolute())
        .map(canonical_profile)
}

fn profile_identity(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        PathBuf::from(path.to_string_lossy().to_lowercase())
    }
    #[cfg(not(windows))]
    {
        path
    }
}

fn routes(
    engine: &Engine,
    id: Option<&str>,
    agents: &[&'static str],
) -> Result<Vec<Route>, String> {
    let settings = current_settings(engine)?;
    let session = id.map(|id| engine.store.get_session(id)).transpose()?;
    Ok(agents
        .iter()
        .map(|&agent| {
            let desktop = agent == "codex"
                && session.as_ref().is_some_and(|session| {
                    session.desktop_draft || session.provider_sessions.contains_key("codex-desktop")
                });
            let interactive = agent == "codex"
                && session
                    .as_ref()
                    .is_none_or(|s| crate::codex_desktop::AppRoute::selected(s).is_some());
            let (executable, profile, workspace) = if agent == "claude" {
                let profile = session
                    .as_ref()
                    .map_or_else(
                        || claude_history::profile(settings.claude_profile.as_deref()),
                        |session| claude_binding::profile(session, &settings),
                    )
                    .map(canonical_profile)
                    .map(Some);
                (
                    settings.claude_path.as_deref(),
                    profile,
                    session.as_ref().and_then(claude_binding::workspace),
                )
            } else {
                (
                    settings.codex_path.as_deref(),
                    codex_profile(),
                    session
                        .as_ref()
                        .and_then(|session: &Session| session.effective_workspace())
                        .map(Path::new),
                )
            };
            let (profile, error) = match profile {
                Ok(profile) => (profile, None),
                Err(error) => (None, Some(error)),
            };
            let identity = profile
                .clone()
                .or_else(|| {
                    if agent == "codex" {
                        default_codex_profile()
                    } else {
                        None
                    }
                })
                .map(profile_identity);
            Route {
                profile_key: ProfileKey { agent, identity },
                transport: if desktop {
                    "desktop"
                } else if interactive {
                    "interactive"
                } else {
                    "local"
                },
                executable: executable
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(str::to_owned),
                profile,
                workspace: workspace.unwrap_or(&engine.working_directory).to_owned(),
                error,
            }
        })
        .collect())
}

impl Route {
    fn label(&self) -> String {
        let mode = match (self.profile_key.agent, self.transport) {
            ("codex", "desktop") => "Codex Desktop",
            ("codex", "interactive") => "Codex App Server",
            ("codex", _) => "Codex CLI",
            _ => "Claude Code",
        };
        let shown = self
            .profile
            .as_ref()
            .map(|path| explorer_runtime::display(path))
            .unwrap_or_else(|| "Default profile".into());
        format!("{mode} · {shown}")
    }

    async fn check(&self) -> AccountStatus {
        if let Some(error) = &self.error {
            return AccountStatus {
                state: AccountState::Unknown,
                summary: error.clone(),
            };
        }
        account_probe::probe(
            self.profile_key.agent,
            if self.transport == "interactive" {
                "desktop"
            } else {
                self.transport
            },
            self.executable.as_deref(),
            self.profile.as_deref(),
            &self.workspace,
        )
        .await
    }

    fn row(&self, slot: &ProbeSlot, status: AccountStatus) -> Row {
        Row {
            agent: self.profile_key.agent,
            status,
            route_id: slot.route_id.clone(),
            profile_label: self.label(),
        }
    }
}

impl Accounts {
    fn slot(&self, route: &Route) -> Result<Arc<ProbeSlot>, String> {
        let mut probes = lock(&self.probes)?;
        if let Some(slot) = probes.get(route) {
            return Ok(slot.clone());
        }
        if probes.len() >= MAX_ROUTES {
            probes.retain(|_, slot| Arc::strong_count(slot) > 1);
        }
        if probes.len() >= MAX_ROUTES {
            return Err("Too many agent profiles are being checked.".into());
        }
        let slot = Arc::new(ProbeSlot::default());
        probes.insert(route.clone(), slot.clone());
        Ok(slot)
    }

    fn invalidate(&self, profile: &ProfileKey) {
        if let Ok(probes) = self.probes.lock() {
            for (_, slot) in probes
                .iter()
                .filter(|(route, _)| &route.profile_key == profile)
            {
                slot.epoch.fetch_add(1, Ordering::AcqRel);
            }
        }
    }

    pub(crate) fn stop_all(&self) {
        if let Ok(logins) = self.logins.lock() {
            for login in logins.values() {
                login.stop.send_replace(true);
            }
        }
    }

    async fn row(&self, route: &Route, force: bool) -> Result<Row, String> {
        let start = Instant::now();
        let slot = self.slot(route)?;
        let mut cached = slot.cached.lock().await;
        let epoch = slot.epoch.load(Ordering::Acquire);
        if lock(&self.logins)?.contains_key(&route.profile_key) {
            return Ok(route.row(
                &slot,
                AccountStatus {
                    state: AccountState::Checking,
                    summary: "Waiting for the explicit sign-in action.".into(),
                },
            ));
        }
        if let Some(record) = cached.as_ref().filter(|record| {
            record.epoch == epoch
                && if force {
                    record.checked >= start
                } else {
                    record.checked.elapsed() < STATUS_TTL
                }
        }) {
            return Ok(route.row(&slot, record.status.clone()));
        }
        let status = route.check().await;
        if slot.epoch.load(Ordering::Acquire) != epoch {
            return Err("The account changed during the check. Check the status again.".into());
        }
        *cached = Some(Cached {
            checked: Instant::now(),
            epoch,
            status: status.clone(),
        });
        Ok(route.row(&slot, status))
    }
}

struct Lease<'a> {
    accounts: &'a Accounts,
    profile: ProfileKey,
}
impl Drop for Lease<'_> {
    fn drop(&mut self) {
        self.accounts.invalidate(&self.profile);
        if let Ok(mut logins) = self.accounts.logins.lock() {
            logins.remove(&self.profile);
        }
    }
}

fn assert_current(
    engine: &Engine,
    id: Option<&str>,
    agents: &[&'static str],
    before: &[Route],
) -> Result<(), String> {
    if routes(engine, id, agents)? != before {
        return Err("The selected account profile changed. Check the new profile again.".into());
    }
    Ok(())
}

/// Check all agents that will participate before the first task is queued.
/// Unknown sign-in state is not a denial (custom local model providers).
#[tauri::command]
pub(crate) async fn delivery_check(
    engine: AppState<'_>,
    id: Option<String>,
    agent: String,
    text: String,
    delivery: crate::collaboration::Delivery,
) -> Result<Option<String>, String> {
    let delivery = if agent == "both" {
        delivery
    } else {
        crate::key_phrases::apply(&engine.data_root, &agent, delivery, &text).0
    };
    let plan = crate::collaboration::plan(&agent, Some(delivery.clone()))?;
    let mut agents = vec![];
    for step in plan.initial.iter().chain(&plan.follow) {
        let name = self::agent(step.agent.id())?;
        if !agents.contains(&name) {
            agents.push(name)
        }
    }
    match check_targets(&engine, id.as_deref(), &agents, false).await {
        Ok(()) => Ok(None),
        Err(reason) if reason == MISSING_WORKSPACE => Ok(Some("workspace".into())),
        Err(reason) => Ok(Some(reason)),
    }
}

const MISSING_WORKSPACE: &str = "Choose an existing workspace folder before sending.";

fn require_available(status: &AccountStatus, profile: &str) -> Result<(), String> {
    match status.state {
        // A custom local model provider may not expose sign-in status.
        AccountState::SignedIn | AccountState::Unknown => Ok(()),
        _ => Err(format!("{profile} · {}", status.summary)),
    }
}

/// UI checks may use the short-lived cache. Every scheduled agent, including
/// resumed queues and handoffs, must refresh its actual route before dispatch.
pub(crate) async fn check_targets(
    engine: &Engine,
    id: Option<&str>,
    targets: &[&str],
    force: bool,
) -> Result<(), String> {
    let agents = targets
        .iter()
        .map(|target| agent(target))
        .collect::<Result<Vec<_>, _>>()?;
    let before = routes(engine, id, &agents)?;
    for row in &before {
        if let Some(error) = &row.error {
            return Err(error.clone());
        }
        if !row.workspace.is_absolute() || !row.workspace.is_dir() {
            return Err(MISSING_WORKSPACE.into());
        }
        let checked = engine.accounts.row(row, force).await?;
        require_available(&checked.status, &row.label())?;
    }
    assert_current(engine, id, &agents, &before)
}

#[test]
fn dispatch_rejects_unavailable_agents_and_in_progress_logins() {
    for state in [
        AccountState::Checking,
        AccountState::SignInRequired,
        AccountState::Unavailable,
    ] {
        let status = AccountStatus {
            state,
            summary: "not ready".into(),
        };
        assert_eq!(
            require_available(&status, "test route").unwrap_err(),
            "test route · not ready"
        );
    }
    for state in [AccountState::Unknown, AccountState::SignedIn] {
        assert!(require_available(
            &AccountStatus {
                state,
                summary: String::new()
            },
            "profile"
        )
        .is_ok());
    }
}

#[tauri::command]
pub(crate) async fn agent_readiness(
    engine: AppState<'_>,
    id: Option<String>,
    agent: Option<String>,
    refresh: Option<bool>,
) -> Result<Vec<Row>, String> {
    let agents = if let Some(value) = agent.as_deref() {
        vec![self::agent(value)?]
    } else {
        vec!["codex", "claude"]
    };
    let before = routes(&engine, id.as_deref(), &agents)?;
    let refresh = refresh.unwrap_or_default();
    let rows = match before.as_slice() {
        [only] => vec![engine.accounts.row(only, refresh).await?],
        [codex, claude] => {
            let (codex, claude) = tokio::join!(
                engine.accounts.row(codex, refresh),
                engine.accounts.row(claude, refresh),
            );
            vec![codex?, claude?]
        }
        _ => return Err("No agents were selected.".into()),
    };
    assert_current(&engine, id.as_deref(), &agents, &before)?;
    Ok(rows)
}

pub(crate) async fn command_status(
    engine: &Engine,
    id: &str,
    selected: &str,
) -> Result<String, String> {
    let agents = [agent(selected)?];
    let before = routes(engine, Some(id), &agents)?;
    let row = engine.accounts.row(&before[0], true).await?;
    assert_current(engine, Some(id), &agents, &before)?;
    Ok(row.status.summary)
}

#[tauri::command]
pub(crate) async fn begin_account_login(
    engine: AppState<'_>,
    id: Option<String>,
    agent: String,
    route_id: String,
) -> Result<Row, String> {
    let selected = self::agent(&agent)?;
    let agents = [selected];
    let (before, route_id, stop, lease, _slot) = {
        let _settings = lock(&engine.route_settings)?;
        let before = routes(&engine, id.as_deref(), &agents)?;
        let route = &before[0];
        if let Some(error) = &route.error {
            return Err(error.clone());
        }
        let slot = engine.accounts.slot(route)?;
        if slot.route_id != route_id {
            return Err(
                "The selected account profile changed. Refresh its status before signing in."
                    .into(),
            );
        }
        let (sender, stop) = watch::channel(false);
        {
            let mut logins = lock(&engine.accounts.logins)?;
            if logins.contains_key(&route.profile_key) {
                return Err("A sign-in window is already open for this profile.".into());
            }
            logins.insert(
                route.profile_key.clone(),
                Login {
                    route_id: route_id.clone(),
                    stop: sender,
                },
            );
        }
        engine.accounts.invalidate(&route.profile_key);
        let lease = Lease {
            accounts: &engine.accounts,
            profile: route.profile_key.clone(),
        };
        (before, route_id, stop, lease, slot)
    };
    let route = &before[0];
    let result = account_login::sign_in(
        selected,
        route.executable.as_deref(),
        route.profile.as_deref(),
        &route.workspace,
        stop,
    )
    .await;
    drop(lease);
    result?;
    assert_current(&engine, id.as_deref(), &agents, &before)?;
    let row = engine.accounts.row(route, true).await?;
    assert_current(&engine, id.as_deref(), &agents, &before)?;
    if row.route_id != route_id {
        return Err("The sign-in profile changed. Check the account status again.".into());
    }
    Ok(row)
}

/// Signs the selected CLI profile out after the user confirmed it in the UI.
#[tauri::command]
pub(crate) async fn account_sign_out(
    engine: AppState<'_>,
    id: Option<String>,
    agent: String,
    route_id: String,
) -> Result<Row, String> {
    let selected = self::agent(&agent)?;
    let agents = [selected];
    let (before, lease) = {
        let _settings = lock(&engine.route_settings)?;
        let before = routes(&engine, id.as_deref(), &agents)?;
        let route = &before[0];
        if let Some(error) = &route.error {
            return Err(error.clone());
        }
        if engine.accounts.slot(route)?.route_id != route_id {
            return Err(
                "The selected account profile changed. Refresh its status before signing out."
                    .into(),
            );
        }
        let (sender, _stop) = watch::channel(false);
        {
            let mut logins = lock(&engine.accounts.logins)?;
            if logins.contains_key(&route.profile_key) {
                return Err("Finish or cancel the sign-in for this profile first.".into());
            }
            logins.insert(
                route.profile_key.clone(),
                Login {
                    route_id: route_id.clone(),
                    stop: sender,
                },
            );
        }
        engine.accounts.invalidate(&route.profile_key);
        let lease = Lease {
            accounts: &engine.accounts,
            profile: route.profile_key.clone(),
        };
        (before, lease)
    };
    let route = &before[0];
    let result = account_login::sign_out(
        selected,
        route.executable.as_deref(),
        route.profile.as_deref(),
        &route.workspace,
    )
    .await;
    drop(lease);
    result?;
    assert_current(&engine, id.as_deref(), &agents, &before)?;
    engine.accounts.row(route, true).await
}

#[tauri::command]
pub(crate) fn cancel_account_login(
    engine: AppState<'_>,
    agent: String,
    route_id: String,
) -> Result<(), String> {
    let selected = self::agent(&agent)?;
    let logins = lock(&engine.accounts.logins)?;
    if let Some((_, active)) = logins
        .iter()
        .find(|(profile, login)| profile.agent == selected && login.route_id == route_id)
    {
        active.stop.send_replace(true);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn route(agent: &'static str, profile: &str, transport: &'static str) -> Route {
        Route {
            profile_key: ProfileKey {
                agent,
                identity: Some(profile.into()),
            },
            transport,
            profile: Some(profile.into()),
            executable: None,
            workspace: "workspace".into(),
            error: None,
        }
    }

    #[tokio::test]
    async fn dispatch_refresh_does_not_trust_cached_ready_status() {
        let workspace = tempfile::tempdir().unwrap();
        let accounts = Accounts::default();
        let mut target = route("codex", "profile", "interactive");
        target.workspace = workspace.path().to_owned();
        target.profile = None;
        target.executable = Some(
            workspace
                .path()
                .join("absent.exe")
                .to_string_lossy()
                .into_owned(),
        );
        let slot = accounts.slot(&target).unwrap();
        *slot.cached.lock().await = Some(Cached {
            checked: Instant::now() - Duration::from_secs(1),
            epoch: 0,
            status: AccountStatus {
                state: AccountState::SignedIn,
                summary: "cached".into(),
            },
        });
        assert_eq!(
            accounts.row(&target, false).await.unwrap().status.state,
            AccountState::SignedIn
        );
        let fresh = accounts.row(&target, true).await.unwrap();
        assert_eq!(fresh.status.state, AccountState::Unavailable);
        assert!(require_available(&fresh.status, "Codex").is_err());
    }

    #[test]
    fn route_ids_distinguish_provider_transport_and_profile() {
        let accounts = Accounts::default();
        let local = route("codex", "a", "local");
        let desktop = route("codex", "a", "desktop");
        let a = accounts.slot(&local).unwrap();
        assert_eq!(a.route_id, accounts.slot(&local).unwrap().route_id);
        assert_ne!(a.route_id, accounts.slot(&desktop).unwrap().route_id);
        assert_ne!(
            a.route_id,
            accounts
                .slot(&route("codex", "b", "local"))
                .unwrap()
                .route_id
        );
        assert_ne!(
            a.route_id,
            accounts
                .slot(&route("claude", "a", "local"))
                .unwrap()
                .route_id
        );
        accounts.invalidate(&local.profile_key);
        assert_eq!(a.epoch.load(Ordering::Acquire), 1);
        assert_eq!(
            accounts
                .slot(&desktop)
                .unwrap()
                .epoch
                .load(Ordering::Acquire),
            1
        );
    }
}

//! Native-only route cache and scoped terminal supervisor. IPC must never accept TerminalRoute.
use crate::terminal_pty::{TerminalPty, TerminalSpec};
use serde::Serialize;
use std::{
    collections::{BTreeMap, HashMap},
    ffi::OsString,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
use uuid::Uuid;
const MAX_SLOTS: usize = 4;
const TIMEOUT: Duration = Duration::from_secs(10);
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalRoute {
    pub session_id: String,
    pub binding: String,
    pub linked: bool,
    pub thread_id: Option<String>,
    pub agent: String,
    pub workspace: PathBuf,
    pub profile: Option<PathBuf>,
    pub executable: Option<String>,
}
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TerminalHandle {
    pub id: String,
    pub scope: String,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalInfo {
    pub id: String,
    pub scope: String,
    pub agent: String,
    pub session_id: String,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalSnapshot {
    pub start_seq: u64,
    pub next_seq: u64,
    pub available_seq: u64,
    pub gap: bool,
    pub bytes: Vec<u8>,
    pub exited: Option<i32>,
    pub error: Option<String>,
}
struct Receipt {
    route: TerminalRoute,
    expires: Instant,
}
struct Slot {
    handle: TerminalHandle,
    route: TerminalRoute,
    pty: Mutex<TerminalPty>,
    closed: AtomicBool,
}
#[derive(Default)]
struct Registry {
    receipts: HashMap<String, Receipt>,
    slots: HashMap<String, Arc<Slot>>,
    starting: usize,
}
#[derive(Clone, Default)]
pub struct TerminalRuntime {
    inner: Arc<Mutex<Registry>>,
}
fn lock<T>(value: &Mutex<T>) -> Result<std::sync::MutexGuard<'_, T>, String> {
    value
        .lock()
        .map_err(|_| "Terminal state unavailable.".into())
}
fn validate(route: &TerminalRoute) -> Result<(), String> {
    if route.session_id.is_empty()
        || !matches!(route.agent.as_str(), "codex" | "claude" | "powershell")
    {
        return Err("Invalid terminal route.".into());
    }
    if !route.workspace.is_absolute() || !route.workspace.is_dir() {
        return Err("Terminal workspace must be an existing absolute directory.".into());
    }
    if route
        .profile
        .as_ref()
        .is_some_and(|p| !p.is_absolute() || !p.is_dir())
    {
        return Err("Terminal profile must be an existing absolute directory.".into());
    }
    if route.agent == "claude" && route.profile.is_none() {
        return Err("Select an explicit Claude profile before opening its console.".into());
    }
    if route.agent == "powershell" && (route.profile.is_some() || route.executable.is_some()) {
        return Err("PowerShell consoles do not take an agent profile or executable.".into());
    }
    Ok(())
}

/// PowerShell 7 (`pwsh.exe`) from PATH, falling back to Windows PowerShell.
fn powershell(
    path: Option<&std::ffi::OsStr>,
    system_root: Option<&std::path::Path>,
) -> Option<PathBuf> {
    path.into_iter()
        .flat_map(|value| std::env::split_paths(value).collect::<Vec<_>>())
        .filter(|directory| directory.is_absolute())
        .map(|directory| directory.join("pwsh.exe"))
        .find(|candidate| candidate.is_file())
        .or_else(|| {
            let fallback = system_root?
                .join("System32")
                .join("WindowsPowerShell")
                .join("v1.0")
                .join("powershell.exe");
            (fallback.is_absolute() && fallback.is_file()).then_some(fallback)
        })
}

fn powershell_spec(route: &TerminalRoute) -> Result<TerminalSpec, String> {
    let root = std::env::var_os("SystemRoot")
        .or_else(|| std::env::var_os("windir"))
        .map(PathBuf::from);
    let executable = powershell(std::env::var_os("PATH").as_deref(), root.as_deref())
        .ok_or("PowerShell was not found. Install PowerShell 7 or enable Windows PowerShell.")?;
    Ok(TerminalSpec {
        executable,
        cwd: route.workspace.clone(),
        args: vec!["-NoLogo".into(), "-NoExit".into()],
        env: BTreeMap::new(),
        remove_env: Vec::new(),
    })
}
fn spec(route: &TerminalRoute) -> Result<TerminalSpec, String> {
    validate(route)?;
    if route.agent == "powershell" {
        return powershell_spec(route);
    }
    let default = match route.agent.as_str() {
        "claude" => "claude",
        "codex" => "codex",
        _ => return Err("Choose Codex or Claude for the terminal.".into()),
    };
    let executable = route
        .executable
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(default);
    let command = crate::providers::cli_command(executable, route.agent == "claude")?;
    let command = command.as_std();
    let mut env = BTreeMap::<OsString, OsString>::new();
    if let Some(profile) = &route.profile {
        match route.agent.as_str() {
            "claude" => {
                env.insert("CLAUDE_CONFIG_DIR".into(), profile.as_os_str().into());
            }
            "codex" => {
                env.insert("CODEX_HOME".into(), profile.as_os_str().into());
            }
            _ => {}
        }
    }
    #[cfg(windows)]
    let program = crate::account_login::native_program(command.get_program())?;
    #[cfg(not(windows))]
    let program = PathBuf::from(command.get_program());
    Ok(TerminalSpec {
        executable: program,
        cwd: route.workspace.clone(),
        args: command.get_args().map(OsString::from).collect(),
        env,
        remove_env: crate::codex_desktop::REMOVED_CHILD_ENV.iter().map(OsString::from).collect(),
    })
}
impl TerminalRuntime {
    /// Called only by Rust after deriving the authoritative current route or an MCP-result route.
    /// The opaque token may cross IPC, but the paths and agent choice never come back from JS.
    pub fn pin_route(&self, route: TerminalRoute) -> Result<String, String> {
        validate(&route)?;
        let mut registry = lock(&self.inner)?;
        registry.receipts.retain(|_, r| r.expires > Instant::now());
        if registry.receipts.len() >= 32 {
            return Err("Too many pending terminal routes. Re-run the command later.".into());
        }
        let token = Uuid::new_v4().to_string();
        registry.receipts.insert(
            token.clone(),
            Receipt {
                route,
                expires: Instant::now() + Duration::from_secs(600),
            },
        );
        Ok(token)
    }
    /// Call when a discussion is deleted or its selected provider binding/profile changes.
    /// Existing consoles keep their immutable scopes; pending launches become stale.
    pub fn revoke_session(&self, session_id: &str) -> Result<(), String> {
        lock(&self.inner)?
            .receipts
            .retain(|_, r| r.route.session_id != session_id);
        Ok(())
    }
    fn slot(&self, handle: &TerminalHandle) -> Result<Arc<Slot>, String> {
        lock(&self.inner)?
            .slots
            .get(&handle.id)
            .filter(|s| s.handle.scope == handle.scope)
            .cloned()
            .ok_or_else(|| "This console is closed or its scope is no longer valid.".into())
    }
    /// `current` must be freshly derived in Rust. A stale MCP result cannot target a new profile.
    pub async fn open(
        &self,
        token: &str,
        current: &TerminalRoute,
        replace: Option<TerminalHandle>,
        cols: u16,
        rows: u16,
    ) -> Result<TerminalInfo, String> {
        validate(current)?;
        let route = {
            let mut registry = lock(&self.inner)?;
            let receipt = registry
                .receipts
                .get(token)
                .ok_or("Terminal route expired. Run the command again.")?;
            if receipt.expires <= Instant::now() || receipt.route != *current {
                return Err(
                    "The session, profile or workspace changed. Run the command again.".into(),
                );
            }
            let route = receipt.route.clone();
            if let Some(old) = &replace {
                if !registry
                    .slots
                    .get(&old.id)
                    .is_some_and(|s| s.handle.scope == old.scope)
                {
                    return Err("The console to replace is no longer available.".into());
                }
            }
            if registry.slots.len() + registry.starting >= MAX_SLOTS {
                return Err("Close a console before opening another (maximum four).".into());
            }
            registry.starting += 1;
            route
        };
        struct Reservation(Arc<Mutex<Registry>>);
        impl Drop for Reservation {
            fn drop(&mut self) {
                if let Ok(mut r) = self.0.lock() {
                    r.starting = r.starting.saturating_sub(1);
                }
            }
        }
        let reservation = Reservation(self.inner.clone());
        let launch_route = route.clone();
        let (pty, _reservation) = tokio::time::timeout(
            TIMEOUT,
            tokio::task::spawn_blocking(move || {
                let result = TerminalPty::spawn(spec(&launch_route)?, cols, rows);
                result.map(|pty| (pty, reservation))
            }),
        )
        .await
        .map_err(|_| "Opening the console timed out; the previous console is unchanged.")?
        .map_err(|e| format!("Console worker failed: {e}"))??;
        let handle = TerminalHandle {
            id: Uuid::new_v4().to_string(),
            scope: Uuid::new_v4().to_string(),
        };
        let slot = Arc::new(Slot {
            handle: handle.clone(),
            route: route.clone(),
            pty: Mutex::new(pty),
            closed: AtomicBool::new(false),
        });
        // Candidate is live before old slot is removed. If this task is cancelled earlier, Drop
        // disposes of the candidate while the old console stays registered.
        let old = {
            let mut registry = lock(&self.inner)?;
            if !registry
                .receipts
                .get(token)
                .is_some_and(|r| r.expires > Instant::now() && r.route == route)
            {
                return Err("Terminal route changed while opening. Run the command again.".into());
            }
            let old = replace.as_ref().and_then(|h| {
                registry
                    .slots
                    .get(&h.id)
                    .filter(|s| s.handle.scope == h.scope)
                    .cloned()
            });
            registry.slots.insert(handle.id.clone(), slot);
            if let Some(old) = &old {
                old.closed.store(true, Ordering::SeqCst);
                registry.slots.remove(&old.handle.id);
            }
            old
        };
        if let Some(old) = old {
            tokio::task::spawn_blocking(move || {
                if let Ok(mut p) = old.pty.lock() {
                    let _ = p.stop();
                }
            });
        }
        Ok(TerminalInfo {
            id: handle.id,
            scope: handle.scope,
            agent: route.agent,
            session_id: route.session_id,
        })
    }
    pub fn list(&self) -> Result<Vec<TerminalInfo>, String> {
        Ok(lock(&self.inner)?
            .slots
            .values()
            .map(|s| TerminalInfo {
                id: s.handle.id.clone(),
                scope: s.handle.scope.clone(),
                agent: s.route.agent.clone(),
                session_id: s.route.session_id.clone(),
            })
            .collect())
    }
    pub async fn snapshot(
        &self,
        handle: &TerminalHandle,
        after: u64,
    ) -> Result<TerminalSnapshot, String> {
        let slot = self.slot(handle)?;
        worker(move || {
            let p = lock(&slot.pty)?;
            let s = p.snapshot(after);
            Ok(TerminalSnapshot {
                start_seq: s.start_seq,
                next_seq: s.next_seq,
                available_seq: s.available_seq,
                gap: s.gap,
                bytes: s.bytes,
                exited: s.exited,
                error: s.error,
            })
        })
        .await
    }
    pub async fn write(&self, handle: &TerminalHandle, data: Vec<u8>) -> Result<(), String> {
        if data.len() > 65536 {
            return Err("Terminal input is too large.".into());
        }
        let slot = self.slot(handle)?;
        worker(move || {
            let p = lock(&slot.pty)?;
            if slot.closed.load(Ordering::SeqCst) {
                return Err("Console is closed.".into());
            }
            p.input(&data)
        })
        .await
    }
    pub async fn resize(
        &self,
        handle: &TerminalHandle,
        cols: u16,
        rows: u16,
    ) -> Result<(), String> {
        let slot = self.slot(handle)?;
        worker(move || {
            let p = lock(&slot.pty)?;
            if slot.closed.load(Ordering::SeqCst) {
                return Err("Console is closed.".into());
            }
            p.resize(cols, rows)
        })
        .await
    }
    /// App shutdown hook; marks handles closed immediately, tears down on blocking workers.
    pub fn stop_all(&self) -> Result<(), String> {
        let slots = {
            let mut r = lock(&self.inner)?;
            r.receipts.clear();
            r.slots
                .drain()
                .map(|(_, s)| {
                    s.closed.store(true, Ordering::SeqCst);
                    s
                })
                .collect::<Vec<_>>()
        };
        for slot in slots {
            std::thread::spawn(move || {
                if let Ok(mut p) = slot.pty.lock() {
                    let _ = p.stop();
                }
            });
        }
        Ok(())
    }
    pub async fn close(&self, handle: &TerminalHandle) -> Result<(), String> {
        let slot = {
            let mut r = lock(&self.inner)?;
            if !r
                .slots
                .get(&handle.id)
                .is_some_and(|s| s.handle.scope == handle.scope)
            {
                return Err("Console is closed or scope expired.".into());
            }
            let slot = r.slots.remove(&handle.id).unwrap();
            slot.closed.store(true, Ordering::SeqCst);
            slot
        };
        worker(move || lock(&slot.pty)?.stop()).await
    }
}
async fn worker<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tokio::time::timeout(TIMEOUT, tokio::task::spawn_blocking(work))
        .await
        .map_err(|_| "Terminal operation timed out.")?
        .map_err(|e| format!("Terminal worker failed: {e}"))?
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn closed_handles_fail_closed() {
        let runtime = TerminalRuntime::default();
        assert!(runtime
            .slot(&TerminalHandle {
                id: "missing".into(),
                scope: "anything".into()
            })
            .is_err());
    }
    #[test]
    fn invalid_routes_never_launch() {
        let runtime = TerminalRuntime::default();
        assert!(runtime
            .pin_route(TerminalRoute {
                session_id: "s".into(),
                binding: String::new(),
                linked: false,
                thread_id: None,
                agent: "claude".into(),
                workspace: PathBuf::from("relative"),
                profile: None,
                executable: None
            })
            .is_err());
    }
}

#[cfg(test)]
mod powershell_tests {
    use super::*;

    fn route(agent: &str, workspace: PathBuf) -> TerminalRoute {
        TerminalRoute {
            session_id: "s".into(),
            binding: String::new(),
            linked: false,
            thread_id: None,
            agent: agent.into(),
            workspace,
            profile: None,
            executable: None,
        }
    }

    #[test]
    fn powershell_prefers_pwsh_on_path_and_falls_back_to_windows_powershell() {
        let folder = tempfile::tempdir().unwrap();
        let bin = folder.path().join("bin");
        let system = folder.path().join("Windows");
        let legacy = system.join("System32/WindowsPowerShell/v1.0");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&legacy).unwrap();
        // Placeholder files only; nothing is started.
        std::fs::write(legacy.join("powershell.exe"), b"").unwrap();
        let path = std::env::join_paths([&bin]).unwrap();
        assert_eq!(
            powershell(Some(&path), Some(&system)),
            Some(legacy.join("powershell.exe"))
        );
        std::fs::write(bin.join("pwsh.exe"), b"").unwrap();
        assert_eq!(
            powershell(Some(&path), Some(&system)),
            Some(bin.join("pwsh.exe"))
        );
        assert_eq!(powershell(None, None), None);
    }

    #[test]
    fn powershell_route_needs_no_profile_and_rejects_agent_options() {
        let folder = tempfile::tempdir().unwrap();
        let plain = route("powershell", folder.path().to_owned());
        assert!(validate(&plain).is_ok());
        let mut with_profile = plain.clone();
        with_profile.profile = Some(folder.path().to_owned());
        assert!(validate(&with_profile).is_err());
        let mut with_executable = plain.clone();
        with_executable.executable = Some("cmd.exe".into());
        assert!(validate(&with_executable).is_err());
        assert!(validate(&route("cmd", folder.path().to_owned())).is_err());
        assert!(validate(&route("powershell", PathBuf::from("relative"))).is_err());
        if let Ok(spec) = spec(&plain) {
            assert_eq!(spec.args, vec![OsString::from("-NoLogo"), "-NoExit".into()]);
            assert_eq!(spec.cwd, folder.path());
            assert!(spec.env.is_empty());
            // A user's own PowerShell keeps its environment.
            assert!(spec.remove_env.is_empty());
        }
    }

    #[test]
    fn agent_consoles_do_not_inherit_api_keys_or_endpoints() {
        let folder = tempfile::tempdir().unwrap();
        let executable = folder.path().join("codex.exe");
        std::fs::write(&executable, b"synthetic").unwrap();
        let mut codex = route("codex", folder.path().to_owned());
        codex.executable = Some(executable.to_string_lossy().into_owned());
        let spec = spec(&codex).unwrap();
        for name in ["OPENAI_API_KEY", "CODEX_API_KEY", "ACCESS_TOKEN", "OPENAI_BASE_URL"] {
            assert!(spec.remove_env.contains(&OsString::from(name)), "{name}");
        }
    }
}

#[cfg(test)]
mod scope_tests {
    use super::*;
    fn route() -> TerminalRoute {
        TerminalRoute {
            session_id: "synthetic".into(),
            binding: "generation-one".into(),
            linked: false,
            thread_id: None,
            agent: "codex".into(),
            workspace: std::env::current_dir().unwrap(),
            profile: None,
            executable: Some("not-installed-synthetic".into()),
        }
    }
    #[tokio::test]
    async fn changed_profile_binding_or_thread_cannot_open_saved_receipt() {
        let runtime = TerminalRuntime::default();
        let original = route();
        let token = runtime.pin_route(original.clone()).unwrap();
        for changed in [
            TerminalRoute {
                binding: "generation-two".into(),
                ..original.clone()
            },
            TerminalRoute {
                thread_id: Some("another-thread".into()),
                ..original.clone()
            },
            TerminalRoute {
                linked: true,
                ..original.clone()
            },
        ] {
            assert!(runtime
                .open(&token, &changed, None, 80, 24)
                .await
                .unwrap_err()
                .contains("changed"));
        }
        assert!(runtime.list().unwrap().is_empty());
    }
    #[tokio::test]
    async fn expired_receipt_never_attempts_executable_resolution() {
        let runtime = TerminalRuntime::default();
        let route = route();
        let token = runtime.pin_route(route.clone()).unwrap();
        lock(&runtime.inner)
            .unwrap()
            .receipts
            .get_mut(&token)
            .unwrap()
            .expires = Instant::now() - Duration::from_secs(1);
        assert!(runtime
            .open(&token, &route, None, 80, 24)
            .await
            .unwrap_err()
            .contains("changed"));
        assert!(runtime.list().unwrap().is_empty());
    }
}

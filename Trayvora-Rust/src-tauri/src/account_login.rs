//! Explicit, interactive native CLI login. Nothing in this module starts automatically.
use std::path::Path;
#[cfg(not(windows))]
use std::process::Stdio;
use std::time::Duration;
use tokio::sync::watch;

fn route(
    agent: &str,
) -> Result<(&'static str, &'static str, &'static [&'static str], bool), String> {
    match agent {
        "codex" => Ok(("codex", "CODEX_HOME", &["login"], false)),
        "claude" => Ok((
            "claude",
            "CLAUDE_CONFIG_DIR",
            &["auth", "login", "--claudeai"],
            true,
        )),
        _ => Err("Choose Codex or Claude to sign in.".into()),
    }
}

fn sign_out_route(
    agent: &str,
) -> Result<(&'static str, &'static str, &'static [&'static str], bool), String> {
    match agent {
        "codex" => Ok(("codex", "CODEX_HOME", &["logout"], false)),
        "claude" => Ok(("claude", "CLAUDE_CONFIG_DIR", &["auth", "logout"], true)),
        _ => Err("Choose Codex or Claude to sign out.".into()),
    }
}

/// Builds the fixed, non-interactive sign-out command for the selected CLI profile.
pub(crate) fn sign_out_command(
    agent: &str,
    executable: Option<&str>,
    profile: Option<&Path>,
    workspace: &Path,
) -> Result<tokio::process::Command, String> {
    let (default_executable, profile_key, args, claude) = sign_out_route(agent)?;
    if !workspace.is_absolute() || !workspace.is_dir() {
        return Err("The sign out workspace must be an existing absolute directory.".into());
    }
    if profile.is_some_and(|p| !p.is_absolute()) {
        return Err("Choose an absolute sign out profile.".into());
    }
    let executable = executable
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(default_executable);
    let mut command = crate::providers::cli_command(executable, claude)?;
    command
        .args(args)
        .current_dir(workspace)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    if let Some(profile) = profile {
        command.env(profile_key, profile);
    }
    #[cfg(windows)]
    command.creation_flags(0x08000000);
    Ok(command)
}

/// Must only be invoked by an explicit, confirmed user Sign out action.
pub async fn sign_out(
    agent: &str,
    executable: Option<&str>,
    profile: Option<&Path>,
    workspace: &Path,
) -> Result<(), String> {
    use tokio::io::AsyncReadExt;
    let mut command = sign_out_command(agent, executable, profile, workspace)?;
    let mut child = command
        .spawn()
        .map_err(|error| format!("Could not start {agent} sign out: {error}"))?;
    #[cfg(windows)]
    let _job =
        crate::providers::ProcessJob::attach(child.id().ok_or("Sign out process ID unavailable.")?)
            .map_err(|error| format!("Could not isolate sign out process: {error}"))?;
    let mut stdout = child.stdout.take().ok_or("Sign out output unavailable.")?;
    let mut stderr = child.stderr.take().ok_or("Sign out output unavailable.")?;
    let finished = tokio::time::timeout(Duration::from_secs(60), async {
        let mut output = Vec::new();
        let mut errors = Vec::new();
        let mut stdout = (&mut stdout).take(8 * 1024);
        let mut stderr = (&mut stderr).take(8 * 1024);
        let (_, _, status) = tokio::join!(
            stdout.read_to_end(&mut output),
            stderr.read_to_end(&mut errors),
            child.wait()
        );
        (status, output, errors)
    })
    .await;
    let Ok((status, output, errors)) = finished else {
        crate::providers::terminate(&mut child).await;
        return Err("Sign out did not finish within a minute.".into());
    };
    let status = status.map_err(|error| format!("Could not wait for {agent} sign out: {error}"))?;
    if status.success() {
        return Ok(());
    }
    let detail = String::from_utf8_lossy(if errors.is_empty() { &output } else { &errors })
        .trim()
        .chars()
        .take(300)
        .collect::<String>();
    Err(format!("Sign out exited with {status}. {detail}")
        .trim()
        .to_owned())
}

/// Must only be invoked by an explicit user Sign in action.
/// The console displays provider-owned login instructions; no credentials are captured.
pub async fn sign_in(
    agent: &str,
    executable: Option<&str>,
    profile: Option<&Path>,
    workspace: &Path,
    stop: watch::Receiver<bool>,
) -> Result<(), String> {
    let (default_executable, profile_key, args, claude) = route(agent)?;
    if *stop.borrow() || stop.has_changed().is_err() {
        return Err("Sign in cancelled.".into());
    }
    if !workspace.is_absolute() || !workspace.is_dir() {
        return Err("The sign in workspace must be an existing absolute directory.".into());
    }
    if profile.is_some_and(|p| {
        !p.is_absolute() || (p.exists() && !p.is_dir()) || !p.parent().is_some_and(Path::is_dir)
    }) {
        return Err("Choose an absolute sign in profile inside an existing directory.".into());
    }
    let executable = executable
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(default_executable);
    let mut command = crate::providers::cli_command(executable, claude)?;
    command.args(args).current_dir(workspace).kill_on_drop(true);
    if let Some(profile) = profile {
        command.env(profile_key, profile);
    }
    #[cfg(windows)]
    return visible_console(command, stop).await;
    #[cfg(not(windows))]
    {
        let mut stop = stop;
        // On non-Windows inherit terminal streams; never collect credentials/login URLs.
        command
            .stdin(Stdio::inherit())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit());
        if *stop.borrow() || stop.has_changed().is_err() {
            return Err("Sign in cancelled.".into());
        }
        let mut child = command
            .spawn()
            .map_err(|e| format!("Could not open {agent} sign in: {e}"))?;
        let deadline = tokio::time::sleep(Duration::from_secs(10 * 60));
        tokio::pin!(deadline);
        loop {
            tokio::select! {
                biased;
                changed = stop.changed() => {
                    if changed.is_err() || *stop.borrow() {
                        crate::providers::terminate(&mut child).await;
                        return Err("Sign in cancelled.".into());
                    }
                }
                _ = &mut deadline => {
                    crate::providers::terminate(&mut child).await;
                    return Err("Sign in timed out after 10 minutes. Try signing in again.".into());
                }
                status = child.wait() => {
                    let status = status.map_err(|e|format!("Could not wait for {agent} sign in: {e}"))?;
                    return if status.success() { Ok(()) } else { Err(format!("{agent} sign in exited with {status}. Check its console instructions and try again.")) };
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fixed_login_routes_do_not_accept_shell_or_prompt_arguments() {
        let (exe, env, args, claude) = route("claude").unwrap();
        assert_eq!(
            (exe, env, args, claude),
            (
                "claude",
                "CLAUDE_CONFIG_DIR",
                &["auth", "login", "--claudeai"][..],
                true
            )
        );
        let (exe, env, args, claude) = route("codex").unwrap();
        assert_eq!(
            (exe, env, args, claude),
            ("codex", "CODEX_HOME", &["login"][..], false)
        );
        assert!(route("claude --dangerously-skip-permissions").is_err());
    }
    #[test]
    fn sign_out_uses_fixed_arguments_and_the_selected_profile_without_running() {
        let folder = tempfile::tempdir().unwrap();
        // Placeholder files only; the commands are built and inspected, never started.
        let claude = folder.path().join("claude.exe");
        let codex = folder.path().join("codex.exe");
        std::fs::write(&claude, b"").unwrap();
        std::fs::write(&codex, b"").unwrap();
        let profile = folder.path().join("profile");
        let check = |agent: &str, exe: &Path, args: &[&str], key: &str| {
            let command = sign_out_command(
                agent,
                Some(exe.to_str().unwrap()),
                Some(&profile),
                folder.path(),
            )
            .unwrap();
            let command = command.as_std();
            assert_eq!(Path::new(command.get_program()), exe);
            assert_eq!(
                command.get_args().collect::<Vec<_>>(),
                args.iter().map(std::ffi::OsStr::new).collect::<Vec<_>>()
            );
            assert_eq!(command.get_current_dir(), Some(folder.path()));
            assert!(command
                .get_envs()
                .any(|(name, value)| name == key && value == Some(profile.as_os_str())));
        };
        check("claude", &claude, &["auth", "logout"], "CLAUDE_CONFIG_DIR");
        check("codex", &codex, &["logout"], "CODEX_HOME");
        assert!(sign_out_command("claude --all", None, None, folder.path()).is_err());
        assert!(sign_out_command(
            "codex",
            Some(codex.to_str().unwrap()),
            None,
            Path::new("relative")
        )
        .is_err());
        assert!(sign_out_command(
            "codex",
            Some(codex.to_str().unwrap()),
            Some(Path::new("relative")),
            folder.path()
        )
        .is_err());
    }
    #[tokio::test]
    async fn early_cancellation_never_resolves_or_launches_an_executable() {
        let (_sender, receiver) = watch::channel(true);
        let result = sign_in(
            "codex",
            Some("certainly-not-installed"),
            None,
            Path::new("not-a-directory"),
            receiver,
        )
        .await;
        assert_eq!(result.unwrap_err(), "Sign in cancelled.");
    }
    #[tokio::test]
    async fn closed_cancel_channel_never_launches() {
        let (sender, receiver) = watch::channel(false);
        drop(sender);
        let result = sign_in(
            "claude",
            Some("certainly-not-installed"),
            None,
            Path::new("not-a-directory"),
            receiver,
        )
        .await;
        assert_eq!(result.unwrap_err(), "Sign in cancelled.");
    }
}

#[cfg(windows)]
fn quote_windows(value: &std::ffi::OsStr) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    // Native CommandLineToArgvW/CRT escaping, never a shell command.
    let mut result = vec![b'"' as u16];
    let mut slashes = 0;
    for c in value.encode_wide() {
        if c == b'\\' as u16 {
            slashes += 1;
            continue;
        }
        if c == b'"' as u16 {
            result.extend(std::iter::repeat_n(b'\\' as u16, slashes * 2 + 1));
        } else {
            result.extend(std::iter::repeat_n(b'\\' as u16, slashes));
        }
        slashes = 0;
        result.push(c);
    }
    result.extend(std::iter::repeat_n(b'\\' as u16, slashes * 2));
    result.push(b'"' as u16);
    result
}

#[cfg(windows)]
pub(crate) fn native_program(program: &std::ffi::OsStr) -> Result<std::path::PathBuf, String> {
    use std::path::PathBuf;
    let given = PathBuf::from(program);
    if given.is_absolute() && given.is_file() {
        return Ok(given);
    }
    if given.components().count() != 1 {
        return Err("Select an absolute sign in executable.".into());
    }
    let mut name = given;
    if name.extension().is_none() {
        name.set_extension("exe");
    }
    std::env::var_os("PATH")
        .into_iter()
        .flat_map(|list| std::env::split_paths(&list).collect::<Vec<_>>())
        .filter(|path| path.is_absolute())
        .map(|directory| directory.join(&name))
        .find(|path| path.is_file())
        .ok_or_else(|| "The native sign in executable was not found.".into())
}

#[cfg(windows)]
async fn visible_console(
    command: tokio::process::Command,
    mut stop: watch::Receiver<bool>,
) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{CloseHandle, WAIT_FAILED, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{
        CreateProcessW, GetExitCodeProcess, ResumeThread, WaitForSingleObject, CREATE_NEW_CONSOLE,
        CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, PROCESS_INFORMATION, STARTUPINFOW,
    };
    let command = command.as_std();
    if *stop.borrow() || stop.has_changed().is_err() {
        return Err("Sign in cancelled.".into());
    }
    let program = native_program(command.get_program())?;
    let native: Vec<u16> = program.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut line = quote_windows(program.as_os_str());
    for arg in command.get_args() {
        line.push(b' ' as u16);
        line.extend(quote_windows(arg));
    }
    if line.contains(&0) {
        return Err("Invalid sign in executable arguments.".into());
    }
    line.push(0);
    let cwd: Vec<u16> = command
        .get_current_dir()
        .ok_or("Sign in workspace missing")?
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect();
    // Merge overrides case-insensitively as Windows environment names require.
    let mut environment = std::collections::BTreeMap::new();
    for (key, value) in std::env::vars_os() {
        environment.insert(key.to_string_lossy().to_uppercase(), (key, value));
    }
    for (key, value) in command.get_envs() {
        let normalized = key.to_string_lossy().to_uppercase();
        if let Some(value) = value {
            environment.insert(normalized, (key.to_owned(), value.to_owned()));
        } else {
            environment.remove(&normalized);
        }
    }
    let mut block = Vec::<u16>::new();
    for (_, (key, value)) in environment {
        block.extend(key.encode_wide());
        block.push(b'=' as u16);
        block.extend(value.encode_wide());
        block.push(0);
    }
    block.push(0);
    let (process_id, process_handle, thread_handle) = {
        let mut startup: STARTUPINFOW = unsafe { std::mem::zeroed() };
        startup.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
        // Crucially no STARTF_USESTDHANDLES: Windows supplies the NEW console's handles.
        let mut process: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
        if *stop.borrow() || stop.has_changed().is_err() {
            return Err("Sign in cancelled.".into());
        }
        let created = unsafe {
            CreateProcessW(
                native.as_ptr(),
                line.as_mut_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                0,
                CREATE_NEW_CONSOLE | CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT,
                block.as_ptr().cast(),
                cwd.as_ptr(),
                &startup,
                &mut process,
            )
        };
        if created == 0 {
            return Err(format!(
                "Could not open sign in console: {}",
                std::io::Error::last_os_error()
            ));
        }
        (
            process.dwProcessId,
            process.hProcess as usize,
            process.hThread as usize,
        )
    };
    struct Process(usize);
    impl Drop for Process {
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.0 as _);
            }
        }
    }
    let handle = Process(process_handle);
    let thread = Process(thread_handle);
    let _job = match crate::providers::ProcessJob::attach(process_id) {
        Ok(job) => job,
        Err(error) => {
            unsafe {
                windows_sys::Win32::System::Threading::TerminateProcess(handle.0 as _, 1);
            }
            return Err(format!("Could not isolate sign in process: {error}"));
        }
    };
    if *stop.borrow() || stop.has_changed().is_err() {
        return Err("Sign in cancelled.".into());
    }
    if unsafe { ResumeThread(thread.0 as _) } == u32::MAX {
        return Err("Could not start the sign in console.".into());
    }
    drop(thread);
    let deadline = tokio::time::sleep(Duration::from_secs(600));
    tokio::pin!(deadline);
    let mut poll = tokio::time::interval(Duration::from_millis(100));
    loop {
        tokio::select! {
            biased;
            changed = stop.changed() => { if changed.is_err() || *stop.borrow() { return Err("Sign in cancelled.".into()); } }
            _ = &mut deadline => return Err("Sign in timed out after 10 minutes. Try again.".into()),
            _ = poll.tick() => {
                match unsafe { WaitForSingleObject(handle.0 as _, 0) } {
                    WAIT_OBJECT_0 => {
                        let mut code = 1;
                        if unsafe { GetExitCodeProcess(handle.0 as _, &mut code) } == 0 { return Err("Could not read sign in result.".into()); }
                        return if code == 0 { Ok(()) } else { Err(format!("Sign in exited with code {code}. Try again.")) };
                    }
                    WAIT_FAILED => return Err("Could not wait for sign in.".into()),
                    _ => {}
                }
            }
        }
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;
    #[test]
    fn native_argument_quoting_preserves_spaces_quotes_and_trailing_slashes() {
        let quote = |s: &str| String::from_utf16(&quote_windows(std::ffi::OsStr::new(s))).unwrap();
        assert_eq!(quote("E:\\Agent Folder\\"), "\"E:\\Agent Folder\\\\\"");
        assert_eq!(quote("a\"b"), "\"a\\\"b\"");
        assert_eq!(quote("a&b; $(x)"), "\"a&b; $(x)\"");
    }
}

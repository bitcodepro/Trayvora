//! Native PTY ownership and bounded byte transport. No session routing or UI policy lives here.
use portable_pty::{native_pty_system, ChildKiller, CommandBuilder, MasterPty, PtySize};
use serde::Serialize;
use std::{
    collections::{BTreeMap, VecDeque},
    ffi::OsString,
    io::{Read, Write},
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, SyncSender, TrySendError},
        Arc, Mutex,
    },
    thread,
    time::Duration,
};

const RING_LIMIT: usize = 1024 * 1024;
const CHUNK_LIMIT: usize = 64 * 1024;
const INPUT_QUEUE: usize = 32;

pub struct TerminalSpec {
    pub executable: PathBuf,
    pub cwd: PathBuf,
    pub args: Vec<OsString>,
    pub env: BTreeMap<OsString, OsString>,
    /// Inherited variables the child must not see (agent consoles drop API keys and endpoints).
    pub remove_env: Vec<OsString>,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub start_seq: u64,
    pub next_seq: u64,
    pub available_seq: u64,
    pub gap: bool,
    pub bytes: Vec<u8>,
    pub exited: Option<i32>,
    pub error: Option<String>,
}
#[derive(Default)]
struct Output {
    bytes: VecDeque<u8>,
    total: u64,
    exited: Option<i32>,
    pending_exit: Option<i32>,
    reader_done: bool,
    error: Option<String>,
}
impl Output {
    fn append(&mut self, bytes: &[u8]) {
        self.total = self.total.saturating_add(bytes.len() as u64);
        let bytes = if bytes.len() > RING_LIMIT {
            &bytes[bytes.len() - RING_LIMIT..]
        } else {
            bytes
        };
        let excess = (self.bytes.len() + bytes.len()).saturating_sub(RING_LIMIT);
        self.bytes.drain(..excess);
        self.bytes.extend(bytes);
    }
    fn snapshot(&self, after: u64) -> Snapshot {
        let earliest = self.total.saturating_sub(self.bytes.len() as u64);
        let gap = after < earliest || after > self.total;
        let start = if after > self.total {
            earliest
        } else {
            after.max(earliest)
        };
        let bytes: Vec<u8> = self
            .bytes
            .iter()
            .skip((start - earliest) as usize)
            .take(CHUNK_LIMIT)
            .copied()
            .collect();
        let next = start + bytes.len() as u64;
        Snapshot {
            start_seq: start,
            next_seq: next,
            available_seq: self.total,
            gap,
            bytes,
            exited: if next == self.total {
                self.exited
            } else {
                None
            },
            error: self.error.clone(),
        }
    }
}

pub struct TerminalPty {
    master: Arc<Mutex<Option<Box<dyn MasterPty + Send>>>>,
    input: Option<SyncSender<Vec<u8>>>,
    killer: Option<Box<dyn ChildKiller + Send + Sync>>,
    output: Arc<Mutex<Output>>,
    stopped: Arc<AtomicBool>,
    #[cfg(windows)]
    job: Arc<Mutex<Option<crate::providers::ProcessJob>>>,
}
fn size(cols: u16, rows: u16) -> Result<PtySize, String> {
    if !(1..=500).contains(&cols) || !(1..=500).contains(&rows) {
        return Err("Terminal dimensions must be between 1 and 500 cells.".into());
    }
    Ok(PtySize {
        cols,
        rows,
        pixel_width: 0,
        pixel_height: 0,
    })
}
fn record_error(output: &Mutex<Output>, message: &str) {
    if let Ok(mut output) = output.lock() {
        if output.error.is_none() {
            output.error = Some(message.into());
        }
    }
}
impl TerminalPty {
    /// Creates a separate candidate. The caller can retain an existing PTY until this returns.
    /// This synchronous native operation belongs on a blocking worker.
    pub fn spawn(spec: TerminalSpec, cols: u16, rows: u16) -> Result<Self, String> {
        let dimensions = size(cols, rows)?;
        if !spec.executable.is_absolute() || !spec.executable.is_file() {
            return Err("Choose an existing absolute terminal executable.".into());
        }
        if !spec.cwd.is_absolute() || !spec.cwd.is_dir() {
            return Err("Choose an existing absolute terminal workspace.".into());
        }
        if spec.args.len() > 128 || spec.args.iter().map(|arg| arg.len()).sum::<usize>() > 64 * 1024
        {
            return Err("Terminal startup arguments exceed the limit.".into());
        }
        if spec.env.len() > 256
            || spec.env.iter().any(|(key, value)| {
                key.is_empty()
                    || key.to_string_lossy().contains('=')
                    || key.len() + value.len() > 64 * 1024
            })
        {
            return Err("Terminal environment overrides are invalid.".into());
        }
        let pair = native_pty_system()
            .openpty(dimensions)
            .map_err(|_| "Could not create the native pseudoconsole.")?;
        let mut reader = pair
            .master
            .try_clone_reader()
            .map_err(|_| "Could not open terminal output.")?;
        let mut writer = pair
            .master
            .take_writer()
            .map_err(|_| "Could not open terminal input.")?;
        let master = Arc::new(Mutex::new(Some(pair.master)));
        let output = Arc::new(Mutex::new(Output::default()));
        let stopped = Arc::new(AtomicBool::new(false));
        let reader_output = output.clone();
        // Keep output drained while ConPTY closes, including its final terminal frame.
        thread::Builder::new()
            .name("trayvora-pty-read".into())
            .spawn(move || {
                let mut buffer = [0u8; 8192];
                loop {
                    match reader.read(&mut buffer) {
                        Ok(0) => break,
                        Ok(count) => {
                            if let Ok(mut output) = reader_output.lock() {
                                output.append(&buffer[..count]);
                            } else {
                                break;
                            }
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(error)
                            if matches!(
                                error.kind(),
                                std::io::ErrorKind::BrokenPipe | std::io::ErrorKind::UnexpectedEof
                            ) =>
                        {
                            break
                        }
                        Err(_) => {
                            record_error(&reader_output, "Terminal output closed unexpectedly.");
                            break;
                        }
                    }
                }
                if let Ok(mut output) = reader_output.lock() {
                    output.reader_done = true;
                    output.exited = output.pending_exit;
                }
            })
            .map_err(|_| "Could not start the terminal reader.")?;
        let mut command = CommandBuilder::new(spec.executable.as_os_str());
        command.cwd(&spec.cwd);
        command.args(spec.args);
        for name in spec.remove_env {
            command.env_remove(name);
        }
        for (name, value) in spec.env {
            command.env(name, value);
        }
        let mut child = match pair.slave.spawn_command(command) {
            Ok(child) => child,
            Err(_) => {
                close_master(&master);
                return Err("Could not start the requested terminal process.".into());
            }
        };
        drop(pair.slave);
        #[cfg(windows)]
        let job = match child
            .process_id()
            .ok_or("Terminal process ID unavailable.")
            .and_then(|pid| {
                crate::providers::ProcessJob::attach(pid)
                    .map_err(|_| "Could not isolate the terminal process tree.")
            }) {
            Ok(job) => Arc::new(Mutex::new(Some(job))),
            Err(error) => {
                let _ = child.kill();
                close_master(&master);
                return Err(error.into());
            }
        };
        let killer = child.clone_killer();
        match child.try_wait() {
            Ok(Some(_)) => {
                close_master(&master);
                return Err("The terminal process exited during startup.".into());
            }
            Err(_) => {
                let _ = child.kill();
                close_master(&master);
                return Err("Could not inspect the new terminal process.".into());
            }
            Ok(None) => {}
        }
        let (sender, receiver) = mpsc::sync_channel::<Vec<u8>>(INPUT_QUEUE);
        let writer_output = output.clone();
        let writer_stopped = stopped.clone();
        if thread::Builder::new()
            .name("trayvora-pty-write".into())
            .spawn(move || {
                while let Ok(bytes) = receiver.recv() {
                    if writer_stopped.load(Ordering::Acquire) {
                        break;
                    }
                    if writer
                        .write_all(&bytes)
                        .and_then(|_| writer.flush())
                        .is_err()
                    {
                        record_error(&writer_output, "Could not deliver terminal input.");
                        break;
                    }
                }
            })
            .is_err()
        {
            let _ = child.kill();
            close_master(&master);
            return Err("Could not start the terminal writer.".into());
        }
        let wait_output = output.clone();
        let wait_stopped = stopped.clone();
        let wait_master = master.clone();
        #[cfg(windows)]
        let wait_job = job.clone();
        if thread::Builder::new()
            .name("trayvora-pty-wait".into())
            .spawn(move || loop {
                match child.try_wait() {
                    Ok(Some(status)) => {
                        if let Ok(mut output) = wait_output.lock() {
                            output.pending_exit = Some(status.exit_code() as i32);
                        }
                        #[cfg(windows)]
                        if let Ok(mut job) = wait_job.lock() {
                            job.take();
                        }
                        close_master(&wait_master);
                        finish_drain(&wait_output);
                        break;
                    }
                    Ok(None) => {
                        if wait_stopped.load(Ordering::Acquire) {
                            let _ = child.kill();
                        }
                        thread::sleep(Duration::from_millis(25));
                    }
                    Err(_) => {
                        record_error(&wait_output, "Could not read terminal exit status.");
                        let _ = child.kill();
                        if let Ok(mut output) = wait_output.lock() {
                            output.pending_exit = Some(-1);
                        }
                        #[cfg(windows)]
                        if let Ok(mut job) = wait_job.lock() {
                            job.take();
                        }
                        close_master(&wait_master);
                        finish_drain(&wait_output);
                        break;
                    }
                }
            })
            .is_err()
        {
            let mut killer = killer;
            let _ = killer.kill();
            drop(sender);
            close_master(&master);
            return Err("Could not start the terminal process watcher.".into());
        }
        Ok(Self {
            master,
            input: Some(sender),
            killer: Some(killer),
            output,
            stopped,
            #[cfg(windows)]
            job,
        })
    }
    /// Enqueues bytes without waiting for a CLI to read its input.
    pub fn input(&self, bytes: &[u8]) -> Result<(), String> {
        if bytes.len() > CHUNK_LIMIT {
            return Err("Terminal input exceeds 64 KiB.".into());
        }
        if self.stopped.load(Ordering::Acquire) {
            return Err("This terminal has stopped.".into());
        }
        if self
            .output
            .lock()
            .map_err(|_| "Terminal state is unavailable.")?
            .exited
            .is_some()
        {
            return Err("This terminal has exited.".into());
        }
        if bytes.is_empty() {
            return Ok(());
        }
        match self
            .input
            .as_ref()
            .ok_or("Terminal input is closed.")?
            .try_send(bytes.to_vec())
        {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => Err("Terminal input is busy. Try again shortly.".into()),
            Err(TrySendError::Disconnected(_)) => Err("Terminal input is closed.".into()),
        }
    }
    pub fn resize(&self, cols: u16, rows: u16) -> Result<(), String> {
        let dimensions = size(cols, rows)?;
        if self.stopped.load(Ordering::Acquire) {
            return Err("This terminal has stopped.".into());
        }
        self.master
            .lock()
            .map_err(|_| "Terminal is unavailable.")?
            .as_ref()
            .ok_or("Terminal is closed.")?
            .resize(dimensions)
            .map_err(|_| "Could not resize the terminal.".into())
    }
    pub fn snapshot(&self, after: u64) -> Snapshot {
        match self.output.lock() {
            Ok(output) => output.snapshot(after),
            Err(_) => Snapshot {
                start_seq: after,
                next_seq: after,
                available_seq: after,
                gap: false,
                bytes: Vec::new(),
                exited: None,
                error: Some("Terminal output state is unavailable.".into()),
            },
        }
    }
    /// Kill ownership is released before ConPTY disposal; no I/O worker is joined here.
    pub fn stop(&mut self) -> Result<(), String> {
        if self.stopped.swap(true, Ordering::AcqRel) {
            return Ok(());
        }
        self.input.take();
        #[cfg(windows)]
        let tree_stopped = self
            .job
            .lock()
            .map(|mut job| job.take().is_some())
            .unwrap_or(false);
        #[cfg(not(windows))]
        let tree_stopped = false;
        let result = self.killer.as_mut().map(|killer| killer.kill()).transpose();
        self.killer.take();
        close_master(&self.master);
        if tree_stopped
            || self
                .output
                .lock()
                .is_ok_and(|output| output.exited.is_some())
        {
            return Ok(());
        }
        result
            .map(|_| ())
            .map_err(|_| "Could not stop the terminal process.".into())
    }
}
impl Drop for TerminalPty {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}
/// Closing ConPTY can block while it sends a final frame. Output reader stays alive
/// and closure runs away from UI/IPC locks.
fn dispose_master(master: Box<dyn MasterPty + Send>) {
    let _ = thread::Builder::new()
        .name("trayvora-pty-close".into())
        .spawn(move || drop(master));
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ring_reports_eviction_and_bounded_cursor_chunks() {
        let mut output = Output::default();
        output.append(&vec![b'x'; RING_LIMIT + 77]);
        let first = output.snapshot(0);
        assert!(first.gap);
        assert_eq!(first.start_seq, 77);
        assert_eq!(first.bytes.len(), CHUNK_LIMIT);
        let second = output.snapshot(first.next_seq);
        assert!(!second.gap);
        assert_eq!(second.start_seq, first.next_seq);
        assert_eq!(second.available_seq, (RING_LIMIT + 77) as u64);
        assert!(output.snapshot(second.available_seq).bytes.is_empty());
        assert!(output.snapshot(u64::MAX).gap);
    }
    #[test]
    fn ring_preserves_utf8_and_escape_bytes_without_interpretation() {
        let bytes = "🦀\u{1b}[31mred\u{1b}[0m".as_bytes();
        let mut output = Output::default();
        output.append(&bytes[..2]);
        output.append(&bytes[2..]);
        assert_eq!(output.snapshot(0).bytes, bytes);
    }
    #[test]
    fn dimensions_and_specs_are_rejected_before_start() {
        assert!(size(0, 24).is_err());
        assert!(size(80, 501).is_err());
        let result = TerminalPty::spawn(
            TerminalSpec {
                executable: PathBuf::from("relative.exe"),
                cwd: PathBuf::from("."),
                args: vec![],
                env: BTreeMap::new(),
                remove_env: Vec::new(),
            },
            80,
            24,
        );
        assert!(result.is_err());
    }
}

#[cfg(all(test, windows))]
mod native_tests {
    use super::*;
    use std::time::Instant;
    #[test]
    fn native_console_receives_input_resizes_and_stops() {
        let directory = tempfile::tempdir().unwrap();
        let executable = PathBuf::from(std::env::var_os("SystemRoot").unwrap())
            .join("System32/WindowsPowerShell/v1.0/powershell.exe");
        let mut terminal = TerminalPty::spawn(
            TerminalSpec {
                executable,
                cwd: directory.path().to_owned(),
                args: vec!["-NoLogo".into(), "-NoProfile".into(), "-NoExit".into()],
                env: BTreeMap::new(),
                remove_env: Vec::new(),
            },
            80,
            24,
        )
        .unwrap();
        answer_initial_cursor(&terminal);
        terminal.resize(100, 30).unwrap();
        let mut cursor = 0;
        let mut collected = Vec::new();
        // PowerShell can take several seconds to start on a busy machine. Type only once it shows
        // its prompt, as a user would, so a slow start is not reported as lost input.
        let mut wait_for = |stage: &str, ready: &dyn Fn(&str) -> bool| {
            let deadline = Instant::now() + Duration::from_secs(30);
            loop {
                let snapshot = terminal.snapshot(cursor);
                cursor = snapshot.next_seq;
                collected.extend(snapshot.bytes);
                if ready(&String::from_utf8_lossy(&collected)) {
                    return;
                }
                assert!(
                    Instant::now() < deadline && snapshot.exited.is_none(),
                    "Native console {stage}. Output {:?}, exit {:?}, error {:?}",
                    String::from_utf8_lossy(&collected),
                    snapshot.exited,
                    snapshot.error
                );
                thread::sleep(Duration::from_millis(10));
            }
        };
        wait_for("did not show the PowerShell prompt", &|text| {
            text.find("PS ").is_some_and(|start| text[start..].contains('>'))
        });
        terminal
            .input(b"Write-Output ('TRAYVORA_'+'PTY_FIXTURE')\r")
            .unwrap();
        wait_for("showed its prompt but did not run the typed command", &|text| {
            text.contains("TRAYVORA_PTY_FIXTURE")
        });
        terminal.stop().unwrap();
        assert!(terminal.input(b"ignored").is_err());
        terminal.stop().unwrap();
    }
}

fn close_master(master: &Mutex<Option<Box<dyn MasterPty + Send>>>) {
    if let Ok(mut master) = master.lock() {
        if let Some(master) = master.take() {
            dispose_master(master);
        }
    }
}
fn finish_drain(output: &Mutex<Output>) {
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    loop {
        if let Ok(mut output) = output.lock() {
            if output.reader_done {
                output.exited = output.pending_exit;
                return;
            }
            if std::time::Instant::now() >= deadline {
                if output.error.is_none() {
                    output.error=Some("Terminal exited before its output pipe finished closing; final output may be incomplete.".into());
                }
                output.exited = output.pending_exit;
                return;
            }
        } else {
            return;
        }
        thread::sleep(Duration::from_millis(10));
    }
}
#[cfg(test)]
mod tail_order_tests {
    use super::*;
    #[test]
    fn exit_is_hidden_until_every_buffered_chunk_is_delivered() {
        let mut output = Output::default();
        output.append(&vec![b'x'; CHUNK_LIMIT + 19]);
        output.pending_exit = Some(0);
        output.reader_done = true;
        output.exited = output.pending_exit;
        let first = output.snapshot(0);
        assert!(first.exited.is_none());
        let last = output.snapshot(first.next_seq);
        assert_eq!(last.bytes.len(), 19);
        assert_eq!(last.exited, Some(0));
    }
    #[cfg(windows)]
    #[test]
    fn child_exit_preserves_final_console_output() {
        let directory = tempfile::tempdir().unwrap();
        let executable = PathBuf::from(std::env::var_os("SystemRoot").unwrap())
            .join("System32/WindowsPowerShell/v1.0/powershell.exe");
        let mut terminal = TerminalPty::spawn(
            TerminalSpec {
                executable,
                cwd: directory.path().to_owned(),
                args: vec!["-NoLogo".into(), "-NoProfile".into(), "-NoExit".into()],
                env: BTreeMap::new(),
                remove_env: Vec::new(),
            },
            80,
            24,
        )
        .unwrap();
        answer_initial_cursor(&terminal);
        terminal
            .input(b"Write-Output ('TRAYVORA_'+'FINAL_TAIL'); exit 0\r")
            .unwrap();
        // PowerShell can take several seconds to start and exit on a busy CI machine.
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        let mut cursor = 0;
        let mut bytes = Vec::new();
        loop {
            let snapshot = terminal.snapshot(cursor);
            cursor = snapshot.next_seq;
            bytes.extend(snapshot.bytes);
            if let Some(code) = snapshot.exited {
                assert_eq!(
                    code,
                    0,
                    "Tail output {:?}, error {:?}",
                    String::from_utf8_lossy(&bytes),
                    snapshot.error
                );
                assert!(String::from_utf8_lossy(&bytes).contains("TRAYVORA_FINAL_TAIL"));
                assert_eq!(cursor, snapshot.available_seq);
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "Terminal did not finish draining output."
            );
            thread::sleep(Duration::from_millis(10));
        }
        terminal.stop().unwrap();
    }
}

#[cfg(all(test, windows))]
fn answer_initial_cursor(terminal: &TerminalPty) {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let mut cursor = 0;
    let mut output = Vec::new();
    loop {
        let snapshot = terminal.snapshot(cursor);
        cursor = snapshot.next_seq;
        output.extend(snapshot.bytes);
        if output.windows(4).any(|bytes| bytes == b"\x1b[6n") {
            terminal.input(b"\x1b[1;1R").unwrap();
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "ConPTY did not request a cursor position. Output: {:?}; error: {:?}",
            String::from_utf8_lossy(&output),
            snapshot.error
        );
        thread::sleep(Duration::from_millis(10));
    }
}

//! Delivery-scoped, read-only review. A Git revision plus exact images of already
//! dirty files lets a run start on a dirty worktree without claiming those edits.
//! Snapshots never enter the chat database, logs, index or a remote service.
use crate::{
    explorer_runtime::display,
    preview_diff, preview_runtime,
    storage::Session,
    workspace_git::{self, run},
    AppState, Engine,
};
mod disk;
mod transfer;
pub(crate) use disk::purge_disk;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fs,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex},
    time::Duration,
};

const FILE_LIMIT: usize = 384 * 1024;
const BYTE_LIMIT: usize = 4 * 1024 * 1024;
const MAX_FILES: usize = 64;
const MAX_RUNS: usize = 24;
const MAX_CACHE_BYTES: usize = 48 * 1024 * 1024;
const MAX_HANDOFF: usize = 48 * 1024;
type Image = Option<String>;
type Key = (PathBuf, String, String);

#[derive(Default, Serialize, Deserialize, Clone)]
struct Base {
    root: PathBuf,
    heads: BTreeMap<PathBuf, String>,
    dirty: BTreeMap<String, (PathBuf, Result<Image, String>)>,
    new_files: BTreeSet<String>,
    warnings: Vec<String>,
    incomplete: bool,
    branch: String,
}

#[derive(Default, Serialize, Deserialize, Clone)]
struct Changes {
    patches: BTreeMap<String, Patch>,
    warnings: Vec<String>,
    branch: String,
    baseline: bool,
    incomplete: bool,
}
#[derive(Clone, Serialize, Deserialize)]
struct Patch {
    raw: String,
    after: Image,
    added: usize,
    removed: usize,
    mixed: bool,
}
#[derive(Clone)]
enum Snapshot {
    Running(Arc<Base>),
    Done(Arc<Changes>),
    Unavailable(String),
    Preview,
}
#[derive(Clone)]
struct Run {
    key: Key,
    root: PathBuf,
    snapshot: Snapshot,
    overlap: bool,
    live: Option<Arc<Changes>>,
}
static RUNS: LazyLock<Mutex<VecDeque<Run>>> = LazyLock::new(Default::default);

fn key(engine: &Engine, session: &str, delivery: &str) -> Key {
    (engine.data_root.clone(), session.into(), delivery.into())
}
fn workspace(session: &Session) -> Result<PathBuf, String> {
    let path = session
        .effective_workspace()
        .ok_or("Choose a session workspace to track changes.")?;
    if !Path::new(path).is_absolute() {
        return Err("Choose an absolute workspace.".into());
    }
    fs::canonicalize(path).map_err(|_| "The session workspace is unavailable.".into())
}
pub(crate) fn abandon(engine: &Engine, id: &str, entry: &str) {
    let task = key(engine, id, entry);
    disk::discard(&task);
    if let Ok(mut runs) = RUNS.lock() {
        runs.retain(|r| r.key != task)
    }
}
pub(crate) fn purge(engine: &Engine, id: &str) -> Result<(), String> {
    if let Ok(mut runs) = RUNS.lock() {
        runs.retain(|r| r.key.0 != engine.data_root || r.key.1 != id)
    }
    purge_disk(&engine.data_root, id)
}

fn restore(engine: &Engine, key: &Key, root: &Path, pending: bool) {
    if RUNS.lock().map_or(true, |runs| {
        runs.iter()
            .any(|r| r.key == *key && !matches!(r.snapshot, Snapshot::Preview))
    }) {
        return;
    }
    let recovered = match disk::load(key,root,pending) {
        Ok(Some(run))=>run,
        Ok(None) if !pending=>return,
        result=>Run {
            key:key.clone(), root:root.into(), overlap:false, live:None,
            snapshot: Snapshot::Unavailable(result.err().unwrap_or_else(||
                "The original handoff snapshot is missing. Recreate the task before sharing changes.".into()
            )),
        },
    };
    if let Ok(mut runs) = RUNS.lock() {
        if engine.store.was_deleted(&key.1).unwrap_or(true) {
            return;
        }
        runs.retain(|r| r.key != *key || !matches!(r.snapshot, Snapshot::Preview));
        if !runs.iter().any(|r| r.key == *key) {
            runs.push_back(recovered);
            trim_cache(&mut runs)
        }
    }
}
pub(crate) fn pause(engine: &Engine, id: &str, entry: &str) {
    let task = key(engine, id, entry);
    let run = RUNS
        .lock()
        .ok()
        .and_then(|runs| runs.iter().find(|r| r.key == task).cloned());
    if let Some(run) = run {
        if let Err(reason) = disk::save(engine, &run) {
            disk::discard(&task);
            if let Ok(mut runs) = RUNS.lock() {
                if let Some(r) = runs.iter_mut().find(|r| r.key == task) {
                    match &mut r.snapshot {
                        Snapshot::Running(base) => Arc::make_mut(base).warnings.push(reason),
                        Snapshot::Done(changes) => Arc::make_mut(changes).warnings.push(reason),
                        _ => (),
                    }
                }
            }
        }
    }
}
// Check expired active sessions outside the snapshot lock. Calls into the
// session store may also trigger cancellation that needs to take this lock.
fn expired(engine: &Engine) -> Vec<Key> {
    let keys = RUNS
        .lock()
        .map(|runs| {
            runs.iter()
                .filter(|r| {
                    r.key.0 == engine.data_root && matches!(r.snapshot, Snapshot::Running(_))
                })
                .map(|r| r.key.clone())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    keys.into_iter()
        .filter(|(_, id, entry)| {
            engine
                .store
                .get_session(id)
                .map_or(true, |s| !validates(&s, entry))
        })
        .collect()
}
fn trim_cache(runs: &mut VecDeque<Run>) {
    let mut bytes = 0;
    let mut count = 0;
    // Prefer active runs. Never turn a lost baseline into a whole-worktree diff.
    for run in runs.iter_mut().rev() {
        if let Snapshot::Running(base) = &run.snapshot {
            bytes += base
                .dirty
                .values()
                .filter_map(|(_, image)| image.as_ref().ok()?.as_ref().map(String::len))
                .sum::<usize>();
        }
    }
    for run in runs.iter_mut().rev() {
        if let Some(live) = &run.live {
            bytes += live
                .patches
                .values()
                .map(|p| p.raw.len() + p.after.as_ref().map_or(0, String::len))
                .sum::<usize>();
            if bytes > MAX_CACHE_BYTES {
                run.live = None
            }
        }
        if let Snapshot::Done(results) = &run.snapshot {
            bytes += results
                .patches
                .values()
                .map(|p| p.raw.len() + p.after.as_ref().map_or(0, String::len))
                .sum::<usize>();
            count += 1;
            if bytes > MAX_CACHE_BYTES || count > MAX_RUNS {
                run.snapshot = Snapshot::Unavailable(
                    "This delivery snapshot has expired. Use Files for the current working tree."
                        .into(),
                );
            }
        }
    }
    while runs.len() > MAX_RUNS * 2 {
        let Some(pos) = runs
            .iter()
            .position(|r| matches!(r.snapshot, Snapshot::Unavailable(_) | Snapshot::Preview))
        else {
            break;
        };
        runs.remove(pos);
    }
}

// Do not follow symlinks, junctions or a changed ancestor. Never collect
// credentials or project metadata as part of an automatic patch transfer.
fn excluded(path: &str) -> bool {
    path.contains(['\n', '\r', '\t', '\\', ':'])
        || path.split('/').any(|s| {
            let part = s.to_ascii_lowercase();
            matches!(
                part.as_str(),
                "" | "."
                    | ".."
                    | ".git"
                    | "review-snapshots"
                    | ".ssh"
                    | ".aws"
                    | ".npmrc"
                    | ".netrc"
                    | "credentials"
                    | "credentials.json"
                    | "id_rsa"
                    | "id_ed25519"
                    | "auth.json"
                    | "secrets.json"
                    | ".pypirc"
            ) || part == ".env"
                || part.starts_with(".env.")
                || part.ends_with(".pem")
                || part.ends_with(".key")
                || part.ends_with(".pfx")
                || part.ends_with(".dpapi")
                || part.ends_with(".p12")
        })
}

fn read(root: &Path, name: &str) -> Result<Image, String> {
    if excluded(name) {
        return Err("Sensitive or unsupported file excluded.".into());
    }
    let mut full = root.to_path_buf();
    for part in name.split('/') {
        full.push(part);
        let meta = match fs::symlink_metadata(&full) {
            Ok(meta) => meta,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err("File unavailable.".into()),
        };
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if meta.file_attributes() & 0x400 != 0 {
                return Err("Reparse points are excluded.".into());
            }
        }
        if meta.is_symlink() {
            return Err("Symbolic links are excluded.".into());
        }
    }
    let (_, path) = workspace_git::selected(root, name)?;
    let meta = fs::metadata(&path).map_err(|_| "File unavailable.")?;
    if !meta.is_file() || meta.len() > FILE_LIMIT as u64 {
        return Err("Binary, special or oversized file.".into());
    }
    use std::io::Read;
    let mut data = Vec::new();
    fs::File::open(path)
        .map_err(|_| "File unavailable.")?
        .take(FILE_LIMIT as u64 + 1)
        .read_to_end(&mut data)
        .map_err(|_| "File unavailable.")?;
    as_text(data).map(Some)
}
fn as_text(data: Vec<u8>) -> Result<String, String> {
    if data.len() > FILE_LIMIT || data.contains(&0) {
        return Err("Binary or oversized file.".into());
    }
    let text = String::from_utf8(data).map_err(|_| "Non UTF-8 file.")?;
    if private_content(&text) {
        return Err("Sensitive file excluded.".into());
    }
    Ok(text)
}

fn private_content(text: &str) -> bool {
    text.lines().any(|line| {
        let lower = line.to_ascii_lowercase();
        if lower.contains("-----begin ") && lower.contains("private key-----") {
            return true;
        }
        if lower
            .split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '-')))
            .any(|part| {
                part.len() >= 24
                    && ["sk-", "ghp_", "github_pat_", "glpat-", "xoxb-", "xoxp-"]
                        .iter()
                        .any(|prefix| part.starts_with(prefix))
            })
        {
            return true;
        }
        if let Some((_, value)) = lower.split_once("authorization: bearer ") {
            if value.trim().len() >= 16 {
                return true;
            }
        }
        if let Some((key, value)) = lower.split_once(['=', ':']) {
            let key = key.trim().trim_matches(['"', '\'']);
            let value = value
                .trim()
                .trim_end_matches([',', ';'])
                .trim_matches(['"', '\'']);
            return [
                "api_key",
                "apikey",
                "password",
                "access_token",
                "secret_key",
                "client_secret",
            ]
            .iter()
            .any(|field| key.ends_with(field))
                && value.len() >= 16
                && value
                    .bytes()
                    .all(|b| b.is_ascii_graphic() && !matches!(b, b'(' | b')' | b'{' | b'}'));
        }
        false
    })
}

async fn git_line(repo: &Path, args: &[&str]) -> Result<String, String> {
    Ok(String::from_utf8(run(repo, args, 8192).await?)
        .map_err(|_| "Git output is not UTF-8.")?
        .trim_end()
        .into())
}
async fn capture(root: &Path) -> Result<Base, String> {
    let status = workspace_git::status(root).await?;
    if status.repositories.is_empty() {
        return Err(status
            .warnings
            .into_iter()
            .next()
            .unwrap_or("No Git repository found. Browse the workspace in Files.".into()));
    }
    let mut base = Base {
        root: root.into(),
        incomplete: status.truncated || !status.warnings.is_empty(),
        warnings: status.warnings,
        ..Default::default()
    };
    if status.truncated {
        base.warnings.push(
            "Repository discovery reached its limit. Some nested projects may be missing.".into(),
        )
    }
    for repo in status.repositories {
        let revision = git_line(&repo, &["rev-parse", "--verify", "HEAD"]).await?;
        if !matches!(revision.len(), 40 | 64) || !revision.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err("Invalid Git revision.".into());
        }
        if base.heads.is_empty() {
            base.branch = git_line(&repo, &["rev-parse", "--abbrev-ref", "HEAD"])
                .await
                .unwrap_or_default();
            if base.branch == "HEAD" {
                base.branch = revision[..8].into()
            }
        } else {
            base.branch = "Multiple repositories".into()
        }
        base.heads.insert(repo, revision);
    }
    let mut bytes = 0;
    for change in status.changes {
        if change
            .path
            .split('/')
            .any(|name| name.eq_ignore_ascii_case("review-snapshots"))
        {
            continue;
        }
        if base.dirty.len() >= MAX_FILES || bytes >= BYTE_LIMIT {
            return Err("Too many local edits to capture a reliable snapshot. Use Files for the working tree.".into());
        }
        if change.status == "??" || change.status.starts_with('A') {
            base.new_files.insert(change.path.clone());
        }
        let image = read(root, &change.path);
        if let Ok(Some(text)) = &image {
            bytes += text.len()
        }
        base.dirty
            .insert(change.path, (PathBuf::from(change.repository), image));
    }
    Ok(base)
}

async fn prior(base: &Base, owner: &Path, name: &str, new_file: bool) -> Result<Image, String> {
    if let Some((repo, image)) = base.dirty.get(name) {
        if repo != owner {
            return Err("Repository changed.".into());
        }
        return image.clone();
    }
    let rev = base.heads.get(owner).ok_or("Unknown repository.")?;
    let path = base.root.join(name);
    let relative = path
        .strip_prefix(owner)
        .map_err(|_| "Wrong repository.")?
        .to_str()
        .ok_or("Invalid filename.")?
        .replace('\\', "/");
    // A staged deletion followed by recreation is reported twice. A final
    // "??" entry must not erase the committed before image.
    if new_file
        && run(
            owner,
            &["ls-tree", "-z", "--name-only", rev, "--", &relative],
            8192,
        )
        .await?
        .is_empty()
    {
        return Ok(None);
    }
    let blob = format!("{rev}:{relative}");
    let bytes = run(owner, &["cat-file", "blob", &blob], FILE_LIMIT).await?;
    Ok(Some(as_text(bytes)?))
}

async fn make_patch(
    dir: &Path,
    path: &str,
    before: Image,
    after: Image,
    mixed: bool,
) -> Result<Patch, String> {
    let left = dir.join("before");
    let right = dir.join("after");
    fs::write(&left, before.as_deref().unwrap_or_default())
        .map_err(|_| "Cannot write temporary comparison.")?;
    fs::write(&right, after.as_deref().unwrap_or_default())
        .map_err(|_| "Cannot write temporary comparison.")?;
    let data = run(
        dir,
        &[
            "diff",
            "--no-index",
            "--text",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--",
            "before",
            "after",
        ],
        FILE_LIMIT,
    )
    .await?;
    let body = String::from_utf8(data).map_err(|_| "Invalid diff text.")?;
    let old_name = if before.is_some() {
        format!("a/{path}")
    } else {
        "/dev/null".into()
    };
    let new_name = if after.is_some() {
        format!("b/{path}")
    } else {
        "/dev/null".into()
    };
    let mut raw = format!("--- {old_name}\n+++ {new_name}\n");
    if let Some(begin) = body.find("\n@@ ") {
        raw.push_str(&body[begin + 1..]);
    } else if before.as_deref().unwrap_or("") != after.as_deref().unwrap_or("") {
        return Err("Git returned no text hunk.".into());
    }
    let parsed = preview_diff::parse(&raw)?;
    let added = parsed
        .unified
        .iter()
        .filter(|r| r.kind == "addition")
        .count();
    let removed = parsed
        .unified
        .iter()
        .filter(|r| r.kind == "deletion")
        .count();
    Ok(Patch {
        raw,
        after,
        added,
        removed,
        mixed,
    })
}

async fn compare(data_root: &Path, old: Option<&Base>, current: Base) -> Result<Changes, String> {
    let mut changes = Changes {
        baseline: old.is_some(),
        branch: current.branch.clone(),
        warnings: current.warnings.clone(),
        incomplete: current.incomplete,
        ..Default::default()
    };
    let clean;
    let base = match old {
        Some(base) => {
            if base.root != current.root || base.heads != current.heads {
                return Err("Git HEAD or repository membership changed during this task. Use Files for the working tree.".into());
            }
            changes.incomplete |= base.incomplete;
            changes.warnings.extend(base.warnings.clone());
            base
        }
        None => {
            clean = Base {
                root: current.root.clone(),
                heads: current.heads.clone(),
                ..Default::default()
            };
            &clean
        }
    };
    let mut candidates = BTreeMap::new();
    for (path, (repo, _)) in base.dirty.iter().chain(current.dirty.iter()) {
        candidates.insert(path, repo);
    }
    let mut size = 0;
    let mut skipped = 0;
    let mut scratch = None;
    for (name, owner) in candidates {
        if changes.patches.len() >= MAX_FILES || size >= BYTE_LIMIT {
            changes
                .warnings
                .push("Review limit reached. More files may be visible in Files.".into());
            changes.incomplete = true;
            break;
        }
        let after = match current.dirty.get(name) {
            Some((_, image)) => image.clone(),
            None => read(&current.root, name),
        };
        let before = prior(base, owner, name, current.new_files.contains(name)).await;
        let (Ok(before), Ok(after)) = (before, after) else {
            skipped += 1;
            continue;
        };
        if before == after {
            continue;
        }
        if scratch.is_none() {
            scratch = Some(
                tempfile::Builder::new()
                    .prefix("review-")
                    .tempdir_in(data_root)
                    .map_err(|_| "Cannot prepare temporary Git comparison.")?,
            );
        }
        let dir = scratch
            .as_ref()
            .ok_or("Cannot prepare Git comparison.")?
            .path();
        match make_patch(dir, name, before, after, base.dirty.contains_key(name)).await {
            Ok(patch) => {
                size += patch.raw.len() + patch.after.as_ref().map_or(0, String::len);
                changes.patches.insert(name.clone(), patch);
            }
            Err(_) => skipped += 1,
        }
    }
    if skipped != 0 {
        changes.incomplete = true;
        changes.warnings.push(format!(
            "{skipped} sensitive, binary, large or unreadable file(s) excluded."
        ));
    }
    changes.warnings.sort();
    changes.warnings.dedup();
    Ok(changes)
}

pub(crate) async fn begin(engine: &Engine, id: &str, entry: &str, resuming: bool) {
    let Ok(session) = engine.store.get_session(id) else {
        return;
    };
    let Ok(root) = workspace(&session) else {
        return;
    };
    let key = key(engine, id, entry);
    if resuming {
        restore(engine, &key, &root, true);
        // Never silently rebase a paused handoff to the current disk state.
        return;
    }
    let stale = expired(engine);
    {
        let Ok(mut runs) = RUNS.lock() else { return };
        runs.retain(|r| !stale.contains(&r.key));
        // A UI read of a newly queued delivery can win the race with begin().
        // A working-tree preview is never an authoritative task baseline.
        runs.retain(|r| r.key != key || !matches!(r.snapshot, Snapshot::Preview));
        if runs.iter().any(|r| r.key == key) {
            return;
        }
        let mut overlap = false;
        for r in runs.iter_mut() {
            if matches!(r.snapshot, Snapshot::Running(_))
                && (r.root.starts_with(&root) || root.starts_with(&r.root))
            {
                overlap = true;
                r.overlap = true;
            }
        }
        runs.push_back(Run {
            key: key.clone(),
            root: root.clone(),
            snapshot: Snapshot::Running(Arc::new(Base::default())),
            overlap,
            live: None,
        });
        trim_cache(&mut runs);
    }
    let result = tokio::time::timeout(Duration::from_secs(6), capture(&root)).await;
    let snapshot = match result {
        Ok(Ok(base)) => Snapshot::Running(Arc::new(base)),
        Ok(Err(reason)) => Snapshot::Unavailable(reason),
        Err(_) => Snapshot::Unavailable("Git timed out before the task began.".into()),
    };
    if let Ok(mut runs) = RUNS.lock() {
        if let Some(r) = runs.iter_mut().find(|r| r.key == key) {
            r.snapshot = snapshot
        }
    }
}

async fn compute(
    engine: &Engine,
    root: &Path,
    base: Option<&Base>,
) -> Result<Arc<Changes>, String> {
    let operation = async {
        let now = capture(root).await?;
        compare(&engine.data_root, base, now).await.map(Arc::new)
    };
    tokio::time::timeout(Duration::from_secs(10), operation)
        .await
        .map_err(|_| "Git comparison timed out.")?
}

pub(crate) async fn end(engine: &Engine, id: &str, entry: &str) {
    let key = key(engine, id, entry);
    let base = {
        let Ok(runs) = RUNS.lock() else { return };
        let Some(r) = runs.iter().find(|r| r.key == key) else {
            return;
        };
        let Snapshot::Running(base) = &r.snapshot else {
            return;
        };
        base.clone()
    };
    let result = compute(engine, &base.root, Some(&base)).await;
    if let Ok(mut runs) = RUNS.lock() {
        if let Some(r) = runs.iter_mut().find(|r| r.key == key) {
            r.snapshot = match result {
                Ok(value) => Snapshot::Done(value),
                Err(reason) => Snapshot::Unavailable(reason),
            };
            r.live = None;
        }
        trim_cache(&mut runs);
    }
    pause(engine, id, entry);
}

async fn snapshot(
    engine: &Engine,
    key: &Key,
    root: &Path,
    allow_fallback: bool,
) -> Result<(Arc<Changes>, bool), String> {
    if key.2 == WORKTREE {
        if !allow_fallback {
            return Err("Worktree comparisons cannot be relayed.".into());
        }
        let result = Arc::new(compare_copies(&engine.data_root, root).await?);
        let mut runs = RUNS.lock().map_err(|_| "Review cache unavailable.")?;
        runs.retain(|r| r.key != *key);
        runs.push_back(Run {
            key: key.clone(),
            root: root.into(),
            snapshot: Snapshot::Done(result.clone()),
            overlap: false,
            live: None,
        });
        trim_cache(&mut runs);
        return Ok((result, false));
    }
    if let Ok(session) = engine.store.get_session(&key.1) {
        let entry = session.queue.iter().find(|entry| entry.id == key.2);
        // On resume the queue clears pending_handoff before calling begin().
        // Do not mistake the paused baseline for a finished patch in that gap.
        if !entry.is_some_and(|e| e.status == crate::queue::Status::Running) {
            restore(
                engine,
                key,
                root,
                entry.is_some_and(|e| e.pending_handoff.is_some()),
            );
        }
    }
    let mut warning = None;
    let base =
        {
            let runs = RUNS.lock().map_err(|_| "Review cache unavailable.")?;
            match runs.iter().find(|r| r.key == *key) {
                Some(r) if r.root != root => return Err(
                    "The session workspace has changed. Open Files to browse the new workspace."
                        .into(),
                ),
                Some(r) => match &r.snapshot {
                    Snapshot::Done(value) => return Ok((value.clone(), r.overlap)),
                    Snapshot::Running(base) if base.root.as_os_str().is_empty() => {
                        return Err("Capturing initial state…".into())
                    }
                    Snapshot::Running(base) => Some(base.clone()),
                    Snapshot::Preview => None,
                    Snapshot::Unavailable(reason) => {
                        warning = Some(reason.clone());
                        None
                    }
                },
                None => None,
            }
        };
    if base.is_none() && !allow_fallback {
        return Err(warning.unwrap_or_else(|| "No delivery snapshot is available.".into()));
    }
    let mut result = compute(engine, root, base.as_deref()).await?;
    if let Some(message) = warning {
        if let Some(data) = Arc::get_mut(&mut result) {
            data.warnings.push(message)
        }
    }
    let mut runs = RUNS.lock().map_err(|_| "Review cache unavailable.")?;
    let mut overlap = false;
    if let Some(r) = runs.iter_mut().find(|r| r.key == *key) {
        if let Snapshot::Done(value) = &r.snapshot {
            return Ok((value.clone(), r.overlap));
        }
        if base.is_none() && matches!(r.snapshot, Snapshot::Running(_)) {
            return Err("Capturing initial state...".into());
        }
        overlap = r.overlap;
        r.live = Some(result.clone());
    } else if base.is_some() {
        return Err("This task was cancelled or removed.".into());
    } else if !key.2.is_empty() {
        runs.push_back(Run {
            key: key.clone(),
            root: root.into(),
            snapshot: Snapshot::Preview,
            overlap: false,
            live: Some(result.clone()),
        });
    }
    trim_cache(&mut runs);
    Ok((result, overlap))
}

fn stale(root: &Path, name: &str, patch: &Patch) -> bool {
    !matches!(read(root,name),Ok(current) if current==patch.after)
}
fn different_workspace(session: &Session, delivery: &str, root: &Path) -> bool {
    session
        .messages
        .iter()
        .filter(|message| {
            message.role == "assistant" && message.delivery_id.as_deref() == Some(delivery)
        })
        .filter_map(|message| message.source_workspace.as_deref())
        .any(|reported| !crate::queue::same_workspace(root, Path::new(reported)))
}

pub(crate) async fn review_patch(engine: &Engine, id: &str, entry: &str) -> Result<String, String> {
    let session = engine.store.get_session(id)?;
    let root = workspace(&session)?;
    if !validates(&session, entry) || different_workspace(&session, entry, &root) {
        return Err("The agents worked in different folders. Review the session workspace before sharing a patch.".into());
    }
    let (snapshot, overlap) = snapshot(engine, &key(engine, id, entry), &root, false).await?;
    if !snapshot.baseline || snapshot.incomplete || overlap {
        return Err("Cannot reliably isolate this task's patch. Check Changes for details.".into());
    }
    if snapshot.patches.is_empty() {
        return Err("No text changes have been captured for this task.".into());
    }
    let mut text = String::new();
    for (name, patch) in &snapshot.patches {
        if stale(&root, name, patch) {
            return Err("Files changed after capture. Review the working tree first.".into());
        }
        if text.len() + patch.raw.len() > MAX_HANDOFF {
            return Err("The complete patch exceeds the 48 KB handoff limit.".into());
        }
        text.push_str(&patch.raw);
    }
    if workspace(&engine.store.get_session(id)?)? != root {
        return Err("The workspace has changed.".into());
    }
    Ok(text)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Evidence {
    baseline: bool,
    branch: String,
    files: Vec<File>,
    checks: Vec<Check>,
    findings: Vec<Finding>,
    warnings: Vec<String>,
}
#[derive(Serialize)]
struct File {
    path: String,
    added: usize,
    removed: usize,
    stale: bool,
    mixed: bool,
    deleted: bool,
    stamp: String,
}
#[derive(Serialize)]
struct Check {
    label: &'static str,
    command: String,
    status: String,
    output: Option<String>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Finding {
    reference: String,
    revision: String,
    state: ReviewState,
    editable: bool,
    agent: String,
    message_id: String,
    path: String,
    line: usize,
    text: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ReviewState {
    Open,
    Updated,
    Verified,
    Disputed,
    Stale,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ReviewMark {
    stamp: String,
    state: ReviewState,
}

fn review_state(mark: Option<&ReviewMark>, stamp: &str, stale: bool) -> ReviewState {
    if stale || mark.is_some_and(|m| m.stamp != stamp) {
        ReviewState::Stale
    } else {
        mark.map_or(ReviewState::Open, |m| m.state)
    }
}

#[cfg(test)]
#[test]
fn verification_belongs_to_exact_file_revision() {
    let mark = ReviewMark {
        stamp: "last".into(),
        state: ReviewState::Verified,
    };
    assert_eq!(review_state(None, "last", false), ReviewState::Open);
    assert_eq!(
        review_state(Some(&mark), "last", false),
        ReviewState::Verified
    );
    assert_eq!(review_state(Some(&mark), "next", false), ReviewState::Stale);
    assert_eq!(review_state(Some(&mark), "last", true), ReviewState::Stale);
}

// An explicit user assessment is distinct from a provider returning a reply.
// Re-read the task and check its exact on-disk image before accepting the mark.
#[tauri::command]
pub(crate) async fn mark_finding(
    engine: AppState<'_>,
    app: tauri::AppHandle,
    id: String,
    delivery_id: String,
    reference: String,
    revision: String,
    state: ReviewState,
) -> Result<(), String> {
    if state == ReviewState::Stale {
        return Err("Stale is determined by the file version.".into());
    }
    let session = engine.store.get_session(&id)?;
    let root = workspace(&session)?;
    let evidence = session_changes(engine.clone(), id.clone(), delivery_id.clone()).await?;
    let item = evidence
        .findings
        .iter()
        .find(|f| f.reference == reference)
        .ok_or("This reference is no longer available.")?;
    if !item.editable || item.revision != revision {
        return Err(
            "This file has changed or has no reliable task snapshot. Review it again.".into(),
        );
    }
    let (updated, ()) = engine.store.update_session(&id, |room| {
        if workspace(room)? != root || room.revision != session.revision {
            return Err("This discussion changed. Refresh the review and try again.".into());
        }
        if state == ReviewState::Open {
            room.review_marks.remove(&reference);
        } else {
            room.review_marks.insert(
                reference,
                ReviewMark {
                    stamp: revision,
                    state,
                },
            );
        }
        Ok(())
    })?;
    crate::publish_session(&app, &updated);
    Ok(())
}

fn check_label(command: &str) -> Option<&'static str> {
    let lower = command.to_ascii_lowercase();
    let mut tokens = lower
        .split(|c: char| {
            c.is_whitespace() || matches!(c, '"' | '\'' | ';' | '|' | '&' | '/' | '\\')
        })
        .filter(|s| !s.is_empty());
    let first = tokens.next()?;
    if matches!(
        first,
        "echo" | "printf" | "write-host" | "cat" | "rg" | "grep"
    ) {
        return None;
    }
    let mut seen_runner = false;
    for word in std::iter::once(first).chain(tokens) {
        match word.trim_end_matches(".exe") {
            "cargo" | "npm" | "pnpm" | "bun" | "yarn" | "gradle" | "gradlew" | "mvn" | "go"
            | "dotnet" | "deno" | "make" | "just" => seen_runner = true,
            "vitest" | "jest" | "pytest" | "nextest" | "playwright" | "mocha" => {
                return Some("Tests")
            }
            "tsc" | "mypy" | "pyright" | "vue-tsc" => return Some("Type check"),
            "clippy" | "eslint" | "ruff" | "biome" => return Some("Lint"),
            "test" | "tests" | "test:unit" | "test:e2e" | "test:ci" if seen_runner => {
                return Some("Tests")
            }
            "typecheck" | "type-check" | "check" if seen_runner => return Some("Type check"),
            "lint" if seen_runner => return Some("Lint"),
            "build" | "compile" if seen_runner => return Some("Build"),
            _ => (),
        }
    }
    None
}
fn checks(session: &Session, id: &str) -> Vec<Check> {
    let mut result = vec![];
    for message in session
        .messages
        .iter()
        .filter(|m| m.delivery_id.as_deref() == Some(id))
    {
        for activity in &message.activity_details {
            let Some(command) = &activity.command else {
                continue;
            };
            let Some(label) = check_label(command) else {
                continue;
            };
            let status =
                if activity.exit_code.is_some_and(|n| n != 0) || activity.status == "failed" {
                    "failed"
                } else if activity.status == "completed" {
                    "completed"
                } else if activity.status == "running" && message.status == "running" {
                    "running"
                } else {
                    "unknown"
                };
            result.push(Check {
                label,
                command: command.clone(),
                status: status.into(),
                output: activity.error.clone().or_else(|| activity.output.clone()),
            });
        }
    }
    result.drain(..result.len().saturating_sub(24));
    result
}
fn find_reference(text: &str, paths: &BTreeMap<String, Patch>) -> Option<(String, usize)> {
    for (pos, _) in text.match_indices(':').chain(text.match_indices("#L")) {
        let suffix = text[pos..].trim_start_matches(':').trim_start_matches("#L");
        let line = suffix
            .chars()
            .take_while(char::is_ascii_digit)
            .collect::<String>()
            .parse::<usize>()
            .ok();
        let Some(line @ 1..) = line else { continue };
        let prefix = text[..pos]
            .trim_end_matches(['\u{60}', ' '])
            .replace('\\', "/");
        let Some(leaf) = prefix
            .rsplit(['/', ' ', '\u{60}', '[', '('])
            .next()
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let mut matches = paths
            .keys()
            .filter(|name| name.rsplit('/').next() == Some(leaf));
        let Some(first) = matches.next() else {
            continue;
        };
        if matches.next().is_none() {
            return Some((first.clone(), line));
        }
        if let Some(exact) = paths
            .keys()
            .filter(|name| prefix.ends_with(name.as_str()))
            .max_by_key(|name| name.len())
        {
            return Some((exact.clone(), line));
        }
    }
    None
}
fn findings(session: &Session, id: &str, changes: &Changes) -> Vec<Finding> {
    let mut result = vec![];
    for message in session
        .messages
        .iter()
        .filter(|m| m.delivery_id.as_deref() == Some(id) && m.role == "assistant")
    {
        for text in message
            .content
            .lines()
            .filter(|s| s.contains(':') || s.contains("#L"))
            .take(128)
        {
            if text.len() > 8192 {
                continue;
            }
            if let Some((path, line)) = find_reference(text, &changes.patches) {
                let reference = format!(
                    "{:x}",
                    Sha256::digest(
                        serde_json::to_vec(&(id, &message.id, &path, line, text))
                            .unwrap_or_default()
                    )
                );
                result.push(Finding {
                    reference,
                    revision: String::new(),
                    state: ReviewState::Open,
                    editable: false,
                    message_id: message.id.clone(),
                    agent: message.agent.clone(),
                    path,
                    line,
                    text: text.trim().chars().take(720).collect(),
                });
                if result.len() == 50 {
                    return result;
                }
            }
        }
    }
    result
}

fn stamp(patch: &Patch) -> String {
    let mut hash = Sha256::new();
    hash.update(patch.raw.as_bytes());
    hash.update([0]);
    hash.update(patch.after.as_deref().unwrap_or_default().as_bytes());
    format!("{:x}", hash.finalize())
}
// The queue drops terminal deliveries whenever another task is enqueued. A
// completed user post alone is insufficient: failed/cancelled turns can also
// leave one. Check the replies for the *same* delivery, including relay steps.
fn finished(session: &Session, id: &str) -> bool {
    if let Some(entry) = session.queue.iter().find(|entry| entry.id == id) {
        return entry.status == crate::queue::Status::Complete;
    }
    let mut task = false;
    let mut reply = false;
    for message in session
        .messages
        .iter()
        .filter(|m| m.delivery_id.as_deref() == Some(id))
    {
        match message.role.as_str() {
            "user" if !task => task = true,
            "assistant" => reply = true,
            _ => continue,
        }
        if message.status != "complete" || message.error.is_some() {
            return false;
        }
    }
    task && reply
}

fn validates(session: &Session, entry: &str) -> bool {
    entry == WORKTREE
        || !entry.is_empty()
            && (session.queue.iter().any(|q| q.id == entry)
                || session
                    .messages
                    .iter()
                    .any(|m| m.delivery_id.as_deref() == Some(entry)))
}
#[tauri::command]
pub(crate) async fn session_changes(
    engine: AppState<'_>,
    id: String,
    delivery_id: String,
) -> Result<Evidence, String> {
    let session = engine.store.get_session(&id)?;
    if !validates(&session, &delivery_id) {
        return Err("Choose a task from this session.".into());
    }
    let mut evidence = Evidence {
        baseline: false,
        branch: String::new(),
        files: vec![],
        checks: checks(&session, &delivery_id),
        findings: vec![],
        warnings: vec![],
    };
    let root = match workspace(&session) {
        Ok(path) => path,
        Err(msg) => {
            evidence.warnings.push(msg);
            return Ok(evidence);
        }
    };
    let (snapshot, overlap) =
        match snapshot(&engine, &key(&engine, &id, &delivery_id), &root, true).await {
            Ok(data) => data,
            Err(msg) => {
                evidence.warnings.push(msg);
                return Ok(evidence);
            }
        };
    let current = engine.store.get_session(&id)?;
    if !validates(&current, &delivery_id) || workspace(&current)? != root {
        return Err("This session has changed. Refresh the workspace.".into());
    }
    let multiple = different_workspace(&current, &delivery_id, &root);
    evidence.baseline = snapshot.baseline;
    evidence.branch.clone_from(&snapshot.branch);
    evidence.warnings.clone_from(&snapshot.warnings);
    if multiple {
        evidence.warnings.push(
            "An agent worked in another folder. This comparison only covers the session workspace."
                .into(),
        );
    }
    if overlap {
        evidence
            .warnings
            .push("Another task used this workspace at the same time. Changes can be mixed.".into())
    }
    if !snapshot.baseline && evidence.warnings.is_empty() {
        evidence
            .warnings
            .push("No task snapshot available. These are all current working tree edits.".into())
    }
    evidence.findings = findings(&current, &delivery_id, &snapshot);
    for (name, patch) in &snapshot.patches {
        evidence.files.push(File {
            path: name.clone(),
            added: patch.added,
            removed: patch.removed,
            deleted: patch.after.is_none(),
            stale: stale(&root, name, patch),
            mixed: patch.mixed || overlap || multiple,
            stamp: stamp(patch),
        });
    }
    let finished = finished(&current, &delivery_id);
    for item in &mut evidence.findings {
        if let Some(file) = evidence.files.iter().find(|file| file.path == item.path) {
            item.revision.clone_from(&file.stamp);
            let invalid = file.stale || file.mixed || !evidence.baseline;
            item.state = review_state(
                current.review_marks.get(&item.reference),
                &item.revision,
                invalid,
            );
            item.editable = finished && !invalid;
        }
    }
    Ok(evidence)
}

#[derive(Serialize)]
#[serde(untagged)]
pub(crate) enum PatchView {
    File(preview_runtime::Snapshot),
    Quote(String),
}

#[tauri::command]
pub(crate) async fn session_patch(
    engine: AppState<'_>,
    id: String,
    delivery_id: String,
    path: String,
    revision: String,
    source: bool,
    selection: Option<preview_runtime::Selection>,
) -> Result<PatchView, String> {
    let session = engine.store.get_session(&id)?;
    let root = workspace(&session)?;
    if !validates(&session, &delivery_id) {
        return Err("Choose a task from this session.".into());
    }
    let key = key(&engine, &id, &delivery_id);
    let snapshot = {
        let runs = RUNS.lock().map_err(|_| "Review cache unavailable.")?;
        let run = runs
            .iter()
            .find(|r| r.key == key && r.root == root)
            .ok_or("Refresh the file list to review changes.")?;
        match &run.snapshot {
            Snapshot::Done(value) => Some(value.clone()),
            _ => run.live.clone(),
        }
    }
    .ok_or("Refresh the changes to load this patch.")?;
    let result = tauri::async_runtime::spawn_blocking(move || {
        let patch = snapshot
            .patches
            .get(&path)
            .filter(|p| stamp(p) == revision)
            .ok_or("This patch changed. Refresh the file list.")?;
        if source {
            Ok(preview_runtime::make_source(
                &path,
                patch.after.as_deref().ok_or("This file was deleted.")?,
            ))
        } else {
            preview_runtime::make_diff(&path, &patch.raw)
        }
    })
    .await
    .map_err(|e| e.to_string())??;
    let current = engine.store.get_session(&id)?;
    if workspace(&current)? != root || !validates(&current, &delivery_id) {
        return Err("The session changed. Reopen this file.".into());
    }
    match selection {
        Some(range) => preview_runtime::review_quote(&result, source, range).map(PatchView::Quote),
        None => Ok(PatchView::File(result)),
    }
}

const WORKTREE: &str = "__worktree__";

async fn compare_copies(data: &Path, copy: &Path) -> Result<Changes, String> {
    let fail = "Open the isolated worktree discussion to compare with its original.";
    let name = copy
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or(fail)?;
    let (label, suffix) = name.rsplit_once("-trayvora-").ok_or(fail)?;
    if suffix.len() != 10
        || !suffix.bytes().all(|b| b.is_ascii_hexdigit())
        || matches!(label, "" | "." | "..")
    {
        return Err(fail.into());
    }
    let original = copy.with_file_name(label);
    // Do not accept arbitrary filesystem paths from IPC. Both sibling paths
    // must name real worktrees registered in the very same Git repository.
    if fs::canonicalize(&original).map_err(|_| fail)? != original {
        return Err(fail.into());
    }
    let common = git_line(
        copy,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )
    .await?;
    let original_common = git_line(
        &original,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )
    .await?;
    if fs::canonicalize(common).map_err(|_| fail)?
        != fs::canonicalize(original_common).map_err(|_| fail)?
    {
        return Err(fail.into());
    }
    let registered = run(
        &original,
        &["worktree", "list", "--porcelain", "-z"],
        128 * 1024,
    )
    .await?;
    if !registered
        .split(|b| *b == 0)
        .filter_map(|r| std::str::from_utf8(r).ok()?.strip_prefix("worktree "))
        .any(|path| fs::canonicalize(path).is_ok_and(|path| path == copy))
    {
        return Err(fail.into());
    }
    let (mut base, current) = tokio::try_join!(capture(&original), capture(copy))?;
    if base.heads.len() != 1
        || current.heads.len() != 1
        || !base.heads.contains_key(&original)
        || !current.heads.contains_key(copy)
    {
        return Err("Comparison requires a single repository in both worktrees.".into());
    }
    let revision = base.heads.remove(&original).ok_or(fail)?;
    base.heads.insert(copy.into(), revision);
    base.root = copy.into();
    for (repo, _) in base.dirty.values_mut() {
        *repo = copy.into()
    }
    let mut result = compare(data, Some(&base), current).await?;
    for patch in result.patches.values_mut() {
        patch.mixed = false
    }
    result.baseline = false;
    result.warnings.push(format!(
        "Before: {label}. After: {name}. Includes uncommitted edits in both folders."
    ));
    Ok(result)
}

/// Only a file explicitly reviewed in the sibling checkout can be transferred.
/// Nothing is staged. Git checks context without mutating the original file.
async fn take_file(data: &Path, copy: &Path, path: &str, revision: &str) -> Result<(), String> {
    take_file_checked(data, copy, path, revision, || {}).await
}

async fn take_file_checked(
    data: &Path,
    copy: &Path,
    path: &str,
    revision: &str,
    before_commit: impl FnOnce(),
) -> Result<(), String> {
    let invalid = "Select a regular text file in a verified worktree comparison.";
    if excluded(path)
        || path.contains(['*', '?', '[', ']', '"'])
        || path
            .split('/')
            .any(|s| s.ends_with(['.', ' ']) || s.starts_with('.'))
    {
        return Err(invalid.into());
    }
    let changes = compare_copies(data, copy).await?;
    let patch = changes.patches.get(path).ok_or(invalid)?;
    if changes.incomplete || stamp(patch) != revision || stale(copy, path, patch) {
        return Err("The comparison has changed. Refresh and review the file again.".into());
    }
    let name = copy
        .file_name()
        .and_then(|s| s.to_str())
        .and_then(|s| s.rsplit_once("-trayvora-"))
        .ok_or(invalid)?
        .0;
    let original = copy.with_file_name(name);
    let after = patch
        .after
        .as_deref()
        .ok_or("File deletion is not transferred. Review it separately.")?;
    let at_start = read(&original, path)?;
    let status = run(
        &original,
        &[
            "status",
            "--porcelain=v1",
            "--ignored",
            "--untracked-files=all",
            "--",
            path,
        ],
        65536,
    )
    .await?;
    if !status.is_empty() {
        return Err(
            "The original file has local changes. Keep them and resolve this file manually.".into(),
        );
    }
    let tracked = run(&original, &["ls-tree", "-z", "HEAD", "--", path], 8192).await?;
    if tracked.is_empty() {
        if at_start.is_some() {
            return Err(invalid.into());
        }
    } else {
        if !tracked.starts_with(b"100644 ") && !tracked.starts_with(b"100755 ") {
            return Err(invalid.into());
        }
        let blob = run(
            &original,
            &["cat-file", "blob", &format!("HEAD:{path}")],
            FILE_LIMIT,
        )
        .await?;
        if Some(as_text(blob)?) != at_start {
            return Err(
                "The original does not exactly match HEAD. Apply the file manually.".into(),
            );
        }
    }
    // Generate and store the patch locally. Never take patch contents from IPC.
    let scratch = tempfile::Builder::new()
        .prefix("transfer-")
        .tempdir_in(data)
        .map_err(|_| "Cannot prepare the selected patch.")?;
    // Reconstruct the delta from the exact original we will guard. This catches
    // a changed HEAD outside the patch context during the comparison.
    let checked = make_patch(
        scratch.path(),
        path,
        at_start.clone(),
        patch.after.clone(),
        false,
    )
    .await?;
    if checked.raw != patch.raw {
        return Err("The working copy changed. Review again.".into());
    }
    let delta = scratch.path().join("selected.diff");
    fs::write(&delta, &patch.raw).map_err(|_| "Cannot prepare the selected patch.")?;
    let delta = display(&delta);
    let only = format!("--include={path}");
    run(
        &original,
        &[
            "apply",
            "--check",
            "--whitespace=nowarn",
            &only,
            "--",
            &delta,
        ],
        8192,
    )
    .await
    .map_err(|_| "The patch no longer applies cleanly. No files were transferred.")?;
    if git_line(&original, &["rev-parse", "HEAD"]).await?
        != git_line(copy, &["rev-parse", "HEAD"]).await?
        || stale(copy, path, patch)
    {
        return Err("The working copy changed. Review again.".into());
    }
    // A real git apply can succeed with concurrent changes outside the hunks.
    // Never ask it to write. Commit only the fully reviewed image.
    before_commit();
    transfer::commit(&original, path, at_start.as_deref(), after)
}

#[tauri::command]
pub(crate) async fn take_worktree_file(
    engine: AppState<'_>,
    id: String,
    workspace_path: String,
    path: String,
    revision: String,
) -> Result<(), String> {
    let room = engine.store.get_session(&id)?;
    let root = workspace(&room)?;
    if display(&root) != workspace_path
        || room
            .queue
            .iter()
            .any(|q| q.status == crate::queue::Status::Running)
    {
        return Err(
            "Wait for this task to stop and check the workspace before transferring a file.".into(),
        );
    }
    take_file(&engine.data_root, &root, &path, &revision).await
}

async fn isolated(root: &Path) -> Result<String, String> {
    let (owner, _) = workspace_git::safe_status(root).await?;
    if owner != root {
        return Err("Choose a repository root to create an isolated working copy.".into());
    }
    let config = run(root, &["config", "--null", "--list"], 128 * 1024).await?;
    if config
        .split(|b| *b == 0)
        .any(|line| line.starts_with(b"filter."))
    {
        return Err("External repository filters are not supported for isolated checkouts.".into());
    }
    let revision = git_line(root, &["rev-parse", "--verify", "HEAD"]).await?;
    if !matches!(revision.len(), 40 | 64) || !revision.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("Invalid Git revision.".into());
    }
    let label = root
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("No workspace name.")?;
    let parent = root
        .parent()
        .ok_or("The workspace has no parent directory.")?;
    let unique = uuid::Uuid::new_v4().simple().to_string();
    let target = parent.join(format!("{label}-trayvora-{}", &unique[..10]));
    let hooks = parent.join(format!(".trayvora-no-hooks-{unique}"));
    if target.try_exists().map_err(|e| e.to_string())?
        || hooks.try_exists().map_err(|e| e.to_string())?
    {
        return Err("A directory with this name already exists.".into());
    }
    let path = display(&target);
    run(
        root,
        &[
            "-c",
            &format!("core.hooksPath={}", display(&hooks)),
            "-c",
            "submodule.recurse=false",
            "worktree",
            "add",
            "--detach",
            "--",
            &path,
            &revision,
        ],
        65536,
    )
    .await
    .map_err(|e| format!("{e} Check the destination before retrying: {path}"))?;
    Ok(path)
}
#[tauri::command]
pub(crate) async fn isolate_worktree(
    engine: AppState<'_>,
    id: String,
    workspace_path: String,
) -> Result<String, String> {
    let root = workspace(&engine.store.get_session(&id)?)?;
    if display(&root) != workspace_path {
        return Err("The workspace changed. Check the selected session.".into());
    }
    isolated(&root).await
}

#[cfg(test)]
mod tests {
    use super::*;
    async fn project(root: &Path) -> PathBuf {
        fs::create_dir_all(root).unwrap();
        let root = fs::canonicalize(root).unwrap();
        run(&root, &["init", "--quiet"], 4096).await.unwrap();
        fs::write(root.join("app.rs"), "fn main() {}\n").unwrap();
        fs::write(root.join("old.rs"), "original\n").unwrap();
        run(&root, &["add", "app.rs", "old.rs"], 4096)
            .await
            .unwrap();
        run(
            &root,
            &[
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "commit",
                "--quiet",
                "-m",
                "Fixture",
            ],
            4096,
        )
        .await
        .unwrap();
        root
    }
    #[tokio::test]
    async fn compares_against_exact_dirty_text_and_freezes_the_captured_patch() {
        let dir = tempfile::tempdir().unwrap();
        let root = project(&dir.path().join("project")).await;
        fs::write(root.join("old.rs"), "local before task\n").unwrap();
        fs::write(root.join("unrelated.txt"), "preexisting change\n").unwrap();
        let base = capture(&root).await.unwrap();
        fs::write(root.join("old.rs"), "local before task\nextra\n").unwrap();
        fs::write(root.join("app.rs"), "fn start() {}\n").unwrap();
        fs::write(root.join("created.txt"), "new file\n").unwrap();
        let changes = compare(dir.path(), Some(&base), capture(&root).await.unwrap())
            .await
            .unwrap();
        assert!(changes.baseline);
        assert_eq!(changes.patches.len(), 3, "{:?}", changes.warnings);
        assert!(!changes.patches.contains_key("unrelated.txt"));
        let mixed = &changes.patches["old.rs"];
        assert!(mixed.mixed);
        assert_eq!((mixed.added, mixed.removed), (1, 0));
        assert!(mixed.raw.contains("+extra"));
        assert!(!mixed.raw.contains("+local before task"));
        let app = &changes.patches["app.rs"];
        assert_eq!((app.added, app.removed), (1, 1));
        assert!(!stale(&root, "app.rs", app));
        fs::write(root.join("app.rs"), "after task\n").unwrap();
        assert!(stale(&root, "app.rs", app));
        assert!(!app.raw.contains("after task"));
        assert_eq!(
            find_reference("Please check app.rs:12 for a race.", &changes.patches),
            Some(("app.rs".into(), 12))
        );
        assert_eq!(
            find_reference("file not present:19", &changes.patches),
            None
        );
    }

    #[tokio::test]
    async fn nested_repository_deletion_and_sensitive_files_are_distinct() {
        let dir = tempfile::tempdir().unwrap();
        let root = project(&dir.path().join("outer")).await;
        let nested = project(&root.join("inner")).await;
        let base = capture(&root).await.unwrap();
        fs::remove_file(nested.join("old.rs")).unwrap();
        fs::write(nested.join(".env"), "synthetic\n").unwrap();
        let current = capture(&root).await.unwrap();
        let changes = compare(dir.path(), Some(&base), current).await.unwrap();
        assert_eq!(changes.patches.len(), 1);
        let removed = &changes.patches["inner/old.rs"];
        assert!(removed.after.is_none());
        assert_eq!(removed.removed, 1);
        assert!(changes.incomplete);
        assert!(!removed.raw.contains("synthetic"));
        assert!(read(&nested, "../old.rs").is_err());
        assert!(read(&nested, ".git/config").is_err());
        assert!(read(&nested, ".env").is_err());
    }

    #[tokio::test]
    async fn isolated_checkout_excludes_dirty_edits_and_compares_both_directions() {
        let dir = tempfile::tempdir().unwrap();
        let root = project(&dir.path().join("project with spaces")).await;
        fs::write(root.join("app.rs"), "user version\n").unwrap();
        let copy = fs::canonicalize(isolated(&root).await.unwrap()).unwrap();
        assert_ne!(copy, root);
        assert_eq!(
            fs::read_to_string(copy.join("app.rs")).unwrap().trim(),
            "fn main() {}"
        );
        fs::write(copy.join("app.rs"), "copy version\n").unwrap();
        let changes = compare_copies(dir.path(), &copy).await.unwrap();
        assert!(changes.patches["app.rs"].raw.contains("-user version"));
        assert!(changes.patches["app.rs"].raw.contains("+copy version"));
        assert_eq!(
            fs::read_to_string(root.join("app.rs")).unwrap(),
            "user version\n"
        );
        assert!(compare_copies(dir.path(), &root).await.is_err());
    }
    #[tokio::test]
    async fn transfer_rechecks_dirty_files_stamps_and_destination() {
        let dir = tempfile::tempdir().unwrap();
        let root = project(&dir.path().join("original")).await;
        let copy = fs::canonicalize(isolated(&root).await.unwrap()).unwrap();
        fs::write(copy.join("app.rs"), "fn modified() {}\n").unwrap();
        fs::write(copy.join("other.rs"), "other\n").unwrap();
        let changes = compare_copies(dir.path(), &copy).await.unwrap();
        let old = stamp(&changes.patches["app.rs"]);
        assert!(take_file(dir.path(), &copy, "../app.rs", &old)
            .await
            .is_err());
        assert!(take_file(dir.path(), &copy, "app.rs", "wrong")
            .await
            .is_err());
        fs::write(root.join("app.rs"), "uncommitted\n").unwrap();
        let dirty = compare_copies(dir.path(), &copy).await.unwrap();
        assert!(take_file(
            dir.path(),
            &copy,
            "app.rs",
            &stamp(&dirty.patches["app.rs"])
        )
        .await
        .is_err());
        assert_eq!(
            fs::read_to_string(root.join("app.rs")).unwrap(),
            "uncommitted\n"
        );
        fs::write(root.join("app.rs"), "fn main() {}\n").unwrap();
        take_file(dir.path(), &copy, "app.rs", &old).await.unwrap();
        assert_eq!(
            fs::read_to_string(root.join("app.rs")).unwrap(),
            "fn modified() {}\n"
        );
        assert!(!root.join("other.rs").exists());
        assert!(run(&root, &["diff", "--cached", "--name-only"], 8192)
            .await
            .unwrap()
            .is_empty());
    }
    #[test]
    fn finished_review_survives_queue_pruning_but_not_incomplete_or_failed_turns() {
        let mut room: Session = serde_json::from_value(serde_json::json!({
            "id":"test","title":"review","updatedAt":0
        }))
        .unwrap();
        let mut entry =
            crate::queue::Entry::new("codex".into(), "review".into(), vec![], Default::default())
                .unwrap();
        let id = entry.id.clone();
        let mut user = crate::message("user", "codex", "review".into(), "complete");
        user.delivery_id = Some(id.clone());
        let mut reply = crate::message("assistant", "codex", "file.rs:1 check".into(), "complete");
        reply.delivery_id = Some(id.clone());
        room.messages = vec![user, reply.clone()];
        entry.status = crate::queue::Status::Running;
        room.queue.push(entry);
        assert!(!finished(&room, &id));
        room.queue[0].status = crate::queue::Status::Complete;
        assert!(finished(&room, &id));
        room.queue.clear();
        let room = serde_json::from_slice::<Session>(&serde_json::to_vec(&room).unwrap()).unwrap();
        assert!(finished(&room, &id));
        assert!(!finished(&room, "different"));
        let mut room = room;
        reply.status = "failed".into();
        room.messages.push(reply);
        assert!(!finished(&room, &id));
        room.messages.pop();
        room.messages[0].error = Some("Stopped".into());
        assert!(!finished(&room, &id));
    }

    #[tokio::test]
    async fn transfer_refuses_an_edit_outside_the_hunk_after_git_check() {
        let dir = tempfile::tempdir().unwrap();
        let root = project(&dir.path().join("concurrent")).await;
        let original = root.join("app.rs");
        let before = format!("first line\n{}last line\n", "unchanged\n".repeat(20));
        fs::write(&original, &before).unwrap();
        run(
            &root,
            &[
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "commit",
                "-am",
                "Long file",
                "--quiet",
            ],
            4096,
        )
        .await
        .unwrap();
        let copy = fs::canonicalize(isolated(&root).await.unwrap()).unwrap();
        fs::write(
            copy.join("app.rs"),
            before.replace("first line", "agent's change"),
        )
        .unwrap();
        let changes = compare_copies(dir.path(), &copy).await.unwrap();
        let revision = stamp(&changes.patches["app.rs"]);
        let concurrent = before.replace("last line", "editor's unrelated change");
        let result = take_file_checked(dir.path(), &copy, "app.rs", &revision, || {
            fs::write(&original, &concurrent).unwrap();
        })
        .await;
        assert!(result.is_err());
        assert_eq!(fs::read_to_string(original).unwrap(), concurrent);
    }

    #[test]
    fn recognizes_verification_commands_without_promoting_echo_or_read_operations() {
        assert_eq!(check_label("pnpm test checkout --run"), Some("Tests"));
        assert!(private_content(
            "api_key = \"long_synthetic_example_value\""
        ));
        assert!(!private_content("let key = load_api_key();"));
        assert_eq!(check_label("cargo clippy"), Some("Lint"));
        assert_eq!(check_label("npx tsc --noEmit"), Some("Type check"));
        assert_eq!(check_label("echo cargo test"), None);
        assert_eq!(check_label("git status --short"), None);
    }
}

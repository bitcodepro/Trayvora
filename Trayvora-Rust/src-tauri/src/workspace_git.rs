use serde::Serialize;
use std::{
    collections::{BTreeMap, VecDeque},
    path::{Component, Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{io::AsyncReadExt, process::Command};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitChange {
    pub path: String,
    pub status: String,
    pub repository: String,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitStatus {
    #[serde(skip)]
    pub(crate) repositories: Vec<PathBuf>,
    pub changes: Vec<GitChange>,
    pub warnings: Vec<String>,
    pub truncated: bool,
}

pub(crate) async fn git(
    directory: &Path,
    args: &[&std::ffi::OsStr],
    limit: usize,
) -> Result<Vec<u8>, String> {
    let mut command = Command::new(git_executable()?);
    command
        .arg("--literal-pathspecs")
        .args(["-c", "core.fsmonitor=false"])
        .arg("-C")
        .arg(directory)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env(
            "GIT_CONFIG_GLOBAL",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        )
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    for key in [
        "GIT_DIR",
        "GIT_COMMON_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_CONFIG_COUNT",
        "GIT_CONFIG_PARAMETERS",
    ] {
        command.env_remove(key);
    }
    #[cfg(windows)]
    command.creation_flags(0x08000000);
    let mut child = command
        .spawn()
        .map_err(|error| format!("Could not start Git: {error}"))?;
    let stdout = child.stdout.take().ok_or("Git stdout unavailable")?;
    let stderr = child.stderr.take().ok_or("Git stderr unavailable")?;
    let operation = async {
        let mut out = Vec::new();
        let mut err = Vec::new();
        let mut out_reader = stdout.take(limit as u64 + 1);
        let mut err_reader = stderr.take(32_769);
        tokio::try_join!(
            out_reader.read_to_end(&mut out),
            err_reader.read_to_end(&mut err)
        )
        .map_err(|error| error.to_string())?;
        if out.len() > limit || err.len() > 32_768 {
            return Err("Git output exceeded its preview limit.".into());
        }
        let status = child.wait().await.map_err(|error| error.to_string())?;
        if !(status.success()
            || (status.code() == Some(1)
                && args.starts_with(&[
                    std::ffi::OsStr::new("diff"),
                    std::ffi::OsStr::new("--no-index"),
                ])))
        {
            return Err(format!(
                "Git could not read this repository (exit {}).",
                status.code().unwrap_or(-1)
            ));
        }
        Ok(out)
    };
    match tokio::time::timeout(Duration::from_secs(8), operation).await {
        Ok(Ok(out)) => Ok(out),
        result => {
            let _ = child.kill().await;
            Err(match result {
                Ok(Err(error)) => error,
                _ => "Git status timed out.".into(),
            })
        }
    }
}
fn git_executable() -> Result<PathBuf, String> {
    let native_name = if cfg!(windows) { "git.exe" } else { "git" };
    let is_native = |path: &Path| {
        path.is_absolute()
            && path.is_file()
            && (!cfg!(windows)
                || path
                    .extension()
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("exe")))
    };
    if let Some(value) = std::env::var_os("VOICEAGENT_GIT_EXE") {
        let path = PathBuf::from(value);
        return if is_native(&path) {
            Ok(path)
        } else {
            Err("Choose an absolute path to the native Git executable.".into())
        };
    }
    std::env::var_os("PATH")
        .into_iter()
        .flat_map(|value| std::env::split_paths(&value).collect::<Vec<_>>())
        .map(|directory| directory.join(native_name))
        .find(|path| is_native(path))
        .ok_or_else(|| "Git executable is unavailable.".into())
}

fn args(values: &[&str]) -> Vec<std::ffi::OsString> {
    values.iter().map(std::ffi::OsString::from).collect()
}
pub(crate) async fn run(
    directory: &Path,
    values: &[&str],
    limit: usize,
) -> Result<Vec<u8>, String> {
    let values = args(values);
    git(
        directory,
        &values
            .iter()
            .map(|value| value.as_os_str())
            .collect::<Vec<_>>(),
        limit,
    )
    .await
}
fn path_text(path: &Path) -> Result<String, String> {
    path.to_str()
        .map(|value| value.replace('\\', "/"))
        .ok_or("Path is not UTF-8.".into())
}
pub(crate) fn selected(root: &Path, relative: &str) -> Result<(PathBuf, PathBuf), String> {
    let base = std::fs::canonicalize(root).map_err(|error| error.to_string())?;
    let relative_path = Path::new(relative);
    if relative.is_empty()
        || relative.contains(':')
        || relative_path
            .components()
            .any(|part| !matches!(part, Component::Normal(_)))
    {
        return Err("Choose a file inside the selected workspace.".into());
    }
    let path = base.join(relative_path);
    let mut ancestor = path.as_path();
    loop {
        match std::fs::canonicalize(ancestor) {
            Ok(canonical) => {
                if !canonical.starts_with(&base) {
                    return Err("Path leaves the selected workspace.".into());
                }
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                ancestor = ancestor.parent().ok_or("File has no workspace parent.")?;
            }
            Err(error) => return Err(error.to_string()),
        }
    }
    Ok((base, path))
}
async fn repository(folder: &Path) -> Result<PathBuf, String> {
    let bytes = run(folder, &["rev-parse", "--show-toplevel"], 32_768).await?;
    let path = std::str::from_utf8(&bytes)
        .map_err(|_| "Git returned a non-UTF-8 repository path.")?
        .trim();
    std::fs::canonicalize(path).map_err(|error| error.to_string())
}
pub(crate) async fn safe_status(folder: &Path) -> Result<(PathBuf, Vec<u8>), String> {
    let root = repository(folder).await?;
    // Git status may invoke configured clean/process filters. Refuse them before inspection.
    let config = run(&root, &["config", "--null", "--list"], 128 * 1024).await?;
    if config.split(|byte| *byte == 0).any(|entry| {
        let name = entry
            .split(|byte| *byte == b'\n')
            .next()
            .unwrap_or_default();
        name.starts_with(b"filter.") && (name.ends_with(b".clean") || name.ends_with(b".process"))
    }) {
        return Err("Git status is unavailable because this repository configures external content filters.".into());
    }
    let bytes = run(
        folder,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--no-renames",
            "--ignore-submodules=dirty",
            "--",
            ".",
        ],
        512 * 1024,
    )
    .await?;
    Ok((root, bytes))
}
fn parse(root: &Path, owner: &Path, output: &[u8]) -> Vec<GitChange> {
    let mut result = Vec::new();
    for record in output.split(|byte| *byte == 0) {
        if record.len() < 4 || record[2] != b' ' {
            continue;
        }
        let Ok(relative) = std::str::from_utf8(&record[3..]) else {
            continue;
        };
        if relative.contains(':')
            || Path::new(relative)
                .components()
                .any(|part| !matches!(part, Component::Normal(_)))
        {
            continue;
        }
        let full = owner.join(relative);
        let Ok(relative) = full.strip_prefix(root) else {
            continue;
        };
        let Ok(path) = path_text(relative) else {
            continue;
        };
        if selected(root, &path).is_err() {
            continue;
        }
        result.push(GitChange {
            path,
            status: String::from_utf8_lossy(&record[..2]).into_owned(),
            repository: owner.to_string_lossy().into_owned(),
        });
    }
    result
}

pub async fn status(root: &Path) -> Result<GitStatus, String> {
    let root = std::fs::canonicalize(root).map_err(|error| error.to_string())?;
    if !root.is_dir() {
        return Err("Choose a workspace directory.".into());
    }
    let mut repositories = Vec::new();
    let mut warnings = Vec::new();
    let mut changes = BTreeMap::new();
    let mut truncated = false;
    let mut repos = Vec::new();
    if root
        .ancestors()
        .any(|directory| directory.join(".git").exists())
    {
        repos.push(root.clone());
    }
    let mut queue = VecDeque::from([(root.clone(), 0usize)]);
    let mut visited = 0;
    while let Some((directory, depth)) = queue.pop_front() {
        visited += 1;
        if visited > 1200 || repos.len() >= 17 {
            truncated = true;
            break;
        }
        if depth > 0 && directory.join(".git").exists() {
            repos.push(directory.clone());
        }
        if depth >= 4 {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(directory) else {
            continue;
        };
        for entry in entries.flatten() {
            if entry.file_name() == ".git" {
                continue;
            }
            let path = entry.path();
            let Ok(metadata) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if metadata.file_attributes() & 0x400 != 0 {
                    continue;
                }
            }
            if !metadata.is_dir() || metadata.file_type().is_symlink() {
                continue;
            }
            if queue.len() + visited >= 1200 {
                truncated = true;
                break;
            }
            queue.push_back((path, depth + 1));
        }
    }
    let deadline = tokio::time::Instant::now() + Duration::from_secs(12);
    for folder in repos {
        let result = match tokio::time::timeout_at(deadline, safe_status(&folder)).await {
            Ok(result) => result,
            Err(_) => {
                truncated = true;
                break;
            }
        };
        match result {
            Ok((owner, output)) => {
                if !folder.starts_with(&owner) {
                    warnings.push("Git returned an unrelated repository root.".into());
                    continue;
                }
                repositories.push(owner.clone());
                if folder != root {
                    if let Ok(prefix) = folder
                        .strip_prefix(&root)
                        .map_err(|_| ())
                        .and_then(|path| path_text(path).map_err(|_| ()))
                    {
                        for candidate in [prefix.clone(), prefix + "/"] {
                            if changes
                                .get(&candidate)
                                .is_some_and(|change: &GitChange| change.status == "??")
                            {
                                changes.remove(&candidate);
                            }
                        }
                    }
                }
                for change in parse(&root, &owner, &output) {
                    changes.insert(change.path.clone(), change);
                }
            }
            Err(error) => warnings.push(format!(
                "{}: {error}",
                folder.file_name().unwrap_or_default().to_string_lossy()
            )),
        }
    }
    Ok(GitStatus {
        repositories,
        changes: changes.into_values().collect(),
        warnings,
        truncated,
    })
}

pub async fn read_diff(root: &Path, relative: &str) -> Result<String, String> {
    let (_base, path) = selected(root, relative)?;
    let mut parent = path.parent().ok_or("File has no parent.")?;
    while !parent.is_dir() {
        parent = parent.parent().ok_or("File parent unavailable.")?;
    }
    let (owner, _) = safe_status(parent).await?;
    if !path.starts_with(&owner) {
        return Err("File is outside its repository.".into());
    }
    let file = path
        .strip_prefix(&owner)
        .map_err(|error| error.to_string())?;
    let mut values = args(&[
        "diff",
        "--no-ext-diff",
        "--no-textconv",
        "--no-color",
        "--unified=3",
        "HEAD",
        "--",
    ]);
    values.push(file.as_os_str().to_owned());
    let has_head = run(&owner, &["rev-parse", "--verify", "HEAD"], 32_768)
        .await
        .is_ok();
    let bytes = if has_head {
        git(
            &owner,
            &values
                .iter()
                .map(|value| value.as_os_str())
                .collect::<Vec<_>>(),
            2 * 1024 * 1024,
        )
        .await?
    } else {
        Vec::new()
    };
    if !bytes.is_empty() {
        return String::from_utf8(bytes).map_err(|_| "Diff is not UTF-8 text.".into());
    }
    let values = vec![
        "ls-files".as_ref(),
        "--error-unmatch".as_ref(),
        "--".as_ref(),
        file.as_os_str(),
    ];
    if has_head && git(&owner, &values, 32_768).await.is_ok() {
        return Ok("No changes.".into());
    }
    if !path.is_file() {
        return Err("The selected file is not tracked and does not exist.".into());
    }
    let metadata = std::fs::metadata(&path).map_err(|error| error.to_string())?;
    if metadata.len() > 2 * 1024 * 1024 {
        return Err("File exceeds the 2 MiB diff limit.".into());
    }
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(&path)
        .map_err(|error| error.to_string())?
        .take(2 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() > 2 * 1024 * 1024 {
        return Err("File exceeds the 2 MiB diff limit.".into());
    }
    let text = String::from_utf8(bytes)
        .map_err(|_| "Untracked file cannot be previewed as UTF-8 text.")?;
    let count = text.lines().count();
    let mut diff = format!(
        "--- /dev/null\n+++ b/{}\n@@ -0,0 +1,{} @@\n",
        path_text(file)?,
        count
    );
    for line in text.lines() {
        diff.push('+');
        diff.push_str(line);
        diff.push('\n');
    }
    if !text.is_empty() && !text.ends_with('\n') {
        diff.push_str("\\ No newline at end of file\n");
    }
    if diff.len() > 2 * 1024 * 1024 {
        return Err("Diff exceeds the 2 MiB preview limit.".into());
    }
    Ok(diff)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn init(root: &Path) {
        for values in [
            vec!["init"],
            vec!["config", "user.name", "Fixture"],
            vec!["config", "user.email", "fixture@example.invalid"],
        ] {
            assert!(std::process::Command::new("git")
                .arg("-C")
                .arg(root)
                .args(values)
                .output()
                .unwrap()
                .status
                .success());
        }
        std::fs::write(root.join("tracked[1].txt"), "Before\n").unwrap();
        for values in [vec!["add", "."], vec!["commit", "-m", "Fixture"]] {
            assert!(std::process::Command::new("git")
                .arg("-C")
                .arg(root)
                .args(values)
                .output()
                .unwrap()
                .status
                .success());
        }
    }
    #[tokio::test]
    async fn nested_repository_owns_its_changes_inside_outer_workspace() {
        let temp = tempfile::tempdir().unwrap();
        init(temp.path());
        let selected = temp.path().join("projects");
        std::fs::create_dir_all(&selected).unwrap();
        let inner = selected.join("nested");
        std::fs::create_dir_all(&inner).unwrap();
        init(&inner);
        std::fs::write(inner.join("tracked[1].txt"), "After\n").unwrap();
        let result = status(&selected).await.unwrap();
        assert!(result
            .changes
            .iter()
            .any(|change| change.path == "nested/tracked[1].txt"
                && change.repository == std::fs::canonicalize(&inner).unwrap().to_string_lossy()));
        let diff = read_diff(&selected, "nested/tracked[1].txt").await.unwrap();
        assert!(diff.contains("+After"));
        assert!(diff.contains("-Before"));
    }
    #[tokio::test]
    async fn untracked_spaces_and_traversal_are_handled() {
        let temp = tempfile::tempdir().unwrap();
        init(temp.path());
        std::fs::write(temp.path().join("a name.txt"), "New line\n").unwrap();
        assert!(status(temp.path())
            .await
            .unwrap()
            .changes
            .iter()
            .any(|change| change.path == "a name.txt" && change.status == "??"));
        assert!(read_diff(temp.path(), "a name.txt")
            .await
            .unwrap()
            .contains("+New line"));
        assert!(read_diff(temp.path(), "../outside").await.is_err());
    }
}

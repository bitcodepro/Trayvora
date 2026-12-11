//! Optional Revqora MCP server for Git requests to Trayvora's own Codex (C# CodexSession.RevqoraExecutable,
//! AppServerConnection.Start and PortableEnvironment). It is off unless `revqora.exe` is configured.
use std::path::{Path, PathBuf};

/// Environment variable naming the installed `revqora.exe`, as in Trayvora Classic.
pub const ENVIRONMENT: &str = "VOICEAGENT_REVQORA_EXE";

/// Folder of the Revqora build Trayvora Classic detects beside its portable folder.
const PORTABLE_FOLDER: [&str; 2] = ["ChessDatabase", "Revqora-0.1.25-win-x64"];

/// The read-only tools Codex may call (C# CodexSession.RevqoraTools).
pub const TOOLS: [&str; 12] = [
    "list_repositories",
    "workspace_overview",
    "repository_status",
    "list_branches",
    "compare_branches",
    "search_commits",
    "commit_details",
    "file_diff",
    "list_stashes",
    "list_worktrees",
    "list_pull_requests",
    "pull_request",
];

/// Shown when a Revqora request cannot start because the executable is not configured.
pub const MISSING: &str =
    "Set VOICEAGENT_REVQORA_EXE to the installed revqora.exe on E: and restart Trayvora.";

/// Put before a Git request routed to Revqora (C# VoiceOverlay.SendAsync).
pub const REQUEST_PREFIX: &str = "Use the Revqora MCP tools for the Git request. Discover repositories with list_repositories before selecting a repository when needed. If the relevant tool is unavailable, say so. User request:\n";

/// The configured `revqora.exe`: the environment variable, otherwise the portable Revqora build
/// next to Trayvora's folder. `None` leaves Revqora off.
pub fn executable() -> Option<PathBuf> {
    let configured = std::env::var_os(ENVIRONMENT).filter(|value| !value.is_empty());
    match configured {
        Some(value) => accepted(Path::new(&value)),
        None => std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(Path::to_path_buf))
            .and_then(|folder| detect(&folder)),
    }
}

/// C# PortableEnvironment looks in `ChessDatabase` of the folder two levels above the app folder.
/// The Rust executable sits one level higher in its folder, so both levels are checked.
fn detect(app_folder: &Path) -> Option<PathBuf> {
    app_folder.ancestors().skip(1).take(2).find_map(|workspace| {
        let mut candidate = workspace.to_path_buf();
        candidate.extend(PORTABLE_FOLDER);
        accepted(&candidate.join("revqora.exe"))
    })
}

/// The C# checks: an existing, fully qualified `revqora.exe` on drive E:.
fn accepted(path: &Path) -> Option<PathBuf> {
    let name_matches = path
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("revqora.exe"));
    let on_drive_e = path
        .to_str()
        .is_some_and(|text| text.len() > 3 && text[..3].eq_ignore_ascii_case(r"E:\"));
    (path.is_absolute() && name_matches && on_drive_e && path.is_file())
        .then(|| std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf()))
}

/// `-c` overrides that start Revqora as a required stdio MCP server limited to [`TOOLS`]
/// (C# AppServerConnection.Start).
pub fn config_overrides(executable: &Path) -> Vec<String> {
    vec![
        "mcp_servers.revqora.enabled=true".into(),
        format!(
            "mcp_servers.revqora.command={}",
            serde_json::json!(executable.to_string_lossy())
        ),
        "mcp_servers.revqora.args=[\"--mcp\"]".into(),
        format!(
            "mcp_servers.revqora.enabled_tools={}",
            serde_json::json!(TOOLS)
        ),
        "mcp_servers.revqora.required=true".into(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A disposable folder beside the sources, so it is on the checkout's drive.
    fn scratch() -> tempfile::TempDir {
        tempfile::Builder::new()
            .prefix("revqora-test-")
            .tempdir_in(env!("CARGO_MANIFEST_DIR"))
            .unwrap()
    }

    #[test]
    fn overrides_start_only_the_read_only_revqora_tools() {
        let overrides = config_overrides(Path::new(r"E:\tools\revqora.exe"));
        assert_eq!(
            overrides,
            [
                "mcp_servers.revqora.enabled=true",
                r#"mcp_servers.revqora.command="E:\\tools\\revqora.exe""#,
                r#"mcp_servers.revqora.args=["--mcp"]"#,
                r#"mcp_servers.revqora.enabled_tools=["list_repositories","workspace_overview","repository_status","list_branches","compare_branches","search_commits","commit_details","file_diff","list_stashes","list_worktrees","list_pull_requests","pull_request"]"#,
                "mcp_servers.revqora.required=true",
            ]
        );
    }

    #[test]
    fn only_an_existing_revqora_exe_on_drive_e_is_accepted() {
        let folder = scratch();
        let file = folder.path().join("revqora.exe");
        std::fs::write(&file, b"placeholder, never started").unwrap();
        // The checkout is on drive E: only on some machines.
        let on_e = file.to_string_lossy().to_ascii_uppercase().starts_with(r"E:\");
        assert_eq!(accepted(&file).is_some(), on_e);
        assert!(accepted(Path::new("revqora.exe")).is_none());
        assert!(accepted(Path::new(r"E:\missing\revqora.exe")).is_none());
        let other = folder.path().join("other.exe");
        std::fs::write(&other, b"placeholder").unwrap();
        assert!(accepted(&other).is_none());
    }

    #[test]
    fn portable_build_is_found_one_or_two_levels_above_the_app_folder() {
        let root = scratch();
        let app = root.path().join("Trayvora").join("app");
        std::fs::create_dir_all(&app).unwrap();
        assert!(detect(&app).is_none());
        let mut build = root.path().to_path_buf();
        build.extend(PORTABLE_FOLDER);
        std::fs::create_dir_all(&build).unwrap();
        std::fs::write(build.join("revqora.exe"), b"placeholder, never started").unwrap();
        let on_e = root.path().to_string_lossy().to_ascii_uppercase().starts_with(r"E:\");
        // Two levels above `app` (C# layout) and one level above `Trayvora` (Rust layout).
        assert_eq!(detect(&app).is_some(), on_e);
        assert_eq!(detect(&root.path().join("Trayvora")).is_some(), on_e);
        assert!(detect(&root.path().join("Trayvora").join("app").join("deeper")).is_none());
    }
}

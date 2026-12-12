use crate::{
    explorer_runtime, html_preview, media_image, storage::Message, workspace, AppState, Engine,
};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
};
use tauri::{ipc::Response, Url};

#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum ImageTarget {
    Workspace {
        root_id: String,
        relative: String,
    },
    Attachment {
        attachment_id: String,
    },
    Link {
        reference: String,
        message_id: Option<String>,
    },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LocalTarget {
    root_id: String,
    relative: String,
    line: Option<usize>,
}

#[derive(Serialize)]
struct ImageHeader {
    mime: &'static str,
    width: u32,
    height: u32,
    title: String,
}

fn percent_decode(value: &str) -> Result<String, String> {
    let mut bytes = Vec::with_capacity(value.len());
    let mut iter = value.bytes();
    while let Some(byte) = iter.next() {
        if byte == b'%' {
            let hi = iter.next().and_then(|byte| (byte as char).to_digit(16));
            let lo = iter.next().and_then(|byte| (byte as char).to_digit(16));
            if let (Some(hi), Some(lo)) = (hi, lo) {
                bytes.push(((hi << 4) | lo) as u8);
            } else {
                return Err("This file link contains invalid URL encoding.".into());
            }
        } else {
            bytes.push(byte);
        }
    }
    String::from_utf8(bytes).map_err(|_| "This file link is not UTF-8.".into())
}

fn line_anchor(value: &str) -> Option<usize> {
    let value = value.strip_prefix('L').unwrap_or(value);
    let first = value.split('-').next()?.parse::<usize>().ok()?;
    (first > 0).then_some(first)
}

fn reference_path(raw: &str) -> Result<(PathBuf, Option<usize>), String> {
    if raw.len() > 16_384 {
        return Err("This file link is too long.".into());
    }
    let raw = raw.trim().trim_start_matches('<').trim_end_matches('>');
    if raw
        .get(..5)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("file:"))
    {
        let mut url = Url::parse(raw).map_err(|_| "Invalid file URL.")?;
        let line = url.fragment().and_then(line_anchor);
        url.set_query(None);
        url.set_fragment(None);
        return Ok((
            url.to_file_path().map_err(|_| "Invalid file URL path.")?,
            line,
        ));
    }
    if raw.contains("://") || raw.starts_with("//") || raw.starts_with(r"\\") {
        return Err("Choose a local file inside this discussion's workspace.".into());
    }
    let (name, fragment) = raw
        .split_once('#')
        .map_or((raw, None), |(name, anchor)| (name, line_anchor(anchor)));
    let (name, line) = if fragment.is_some() {
        (name, fragment)
    } else if let Some((file, line)) = name
        .rsplit_once(':')
        .and_then(|(file, line)| line_anchor(line).map(|line| (file, line)))
    {
        (file, Some(line))
    } else {
        (name, None)
    };
    let name = percent_decode(name)?;
    if name.is_empty() || name.contains('\0') {
        return Err("The file link has no valid path.".into());
    }
    Ok((PathBuf::from(name), line))
}

fn tracked_path(root: &Path, candidate: &Path) -> Result<PathBuf, String> {
    use std::path::Component;
    let relative = candidate
        .strip_prefix(root)
        .map_err(|_| "This file is outside the discussion's workspace.")?;
    let mut parts = Vec::new();
    for part in relative.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir if parts.pop().is_some() => {}
            Component::Normal(name) if !name.eq_ignore_ascii_case(".git") => parts.push(name),
            _ => return Err("Choose a regular file inside the workspace.".into()),
        }
    }
    let mut expected = root.to_owned();
    for part in parts {
        expected.push(part);
        let metadata =
            std::fs::symlink_metadata(&expected).map_err(|_| "The local file is unavailable.")?;
        #[cfg(windows)]
        let reparse = {
            use std::os::windows::fs::MetadataExt;
            metadata.file_attributes() & 0x400 != 0
        };
        #[cfg(not(windows))]
        let reparse = false;
        if reparse || metadata.file_type().is_symlink() {
            return Err("This preview link points through a symbolic link.".into());
        }
    }
    let path = std::fs::canonicalize(&expected).map_err(|_| "The local file is unavailable.")?;
    if !path.starts_with(root) || !path.is_file() {
        return Err("Choose a regular file inside the workspace.".into());
    }
    Ok(path)
}

fn absolute_suffix(root: &Path, target: &Path) -> Option<PathBuf> {
    // Compare path names before touching the target. An out-of-scope UNC URL must
    // not initiate an SMB connection merely by appearing in an assistant reply.
    let base = PathBuf::from(explorer_runtime::display(root));
    let target = PathBuf::from(explorer_runtime::display(target));
    let mut remaining = target.components();
    for part in base.components() {
        let found = remaining.next()?;
        let expected = part.as_os_str();
        let found = found.as_os_str();
        let same = if cfg!(windows) {
            expected.eq_ignore_ascii_case(found)
        } else {
            expected == found
        };
        if !same {
            return None;
        }
    }
    Some(remaining.as_path().to_owned())
}

fn source_workspace(message: &Message) -> Option<&Path> {
    if message.role != "assistant" || !matches!(message.agent.as_str(), "codex" | "claude") {
        return None;
    }
    let path = message.source_workspace.as_deref().or_else(|| {
        let route = message
            .decision_audience
            .as_ref()?
            .routes
            .iter()
            .find(|route| route.agent == message.agent)?;
        // The older Codex Desktop route stored the discussion preference, not the cwd of its thread.
        if message.agent == "codex" && (route.linked || message.remote_thread_id.is_some()) {
            return None;
        }
        route.workspace.as_deref()
    })?;
    let path = Path::new(path);
    path.is_absolute().then_some(path)
}

fn resolve_link(
    engine: &Engine,
    id: &str,
    raw: &str,
    message_id: Option<&str>,
) -> Result<LocalTarget, String> {
    let session = engine.store.get_session(id)?;
    let authored_in = message_id
        .and_then(|id| session.messages.iter().find(|message| message.id == id))
        .and_then(source_workspace);
    resolve_scoped_link(
        raw,
        explorer_runtime::media_roots(engine, &session)?,
        authored_in,
    )
}

fn resolve_scoped_link(
    raw: &str,
    roots: Vec<String>,
    authored_in: Option<&Path>,
) -> Result<LocalTarget, String> {
    let (path, line) = reference_path(raw)?;
    let mut matched = HashSet::new();
    let mut selected = None;
    if path.components().any(|part| matches!(part, std::path::Component::Normal(name) if name.to_string_lossy().contains(':'))) {
        return Err("This file link has an invalid path.".into());
    }
    let relative = if path.is_absolute() {
        None
    } else {
        let name = path.to_str().ok_or("The file path is not UTF-8.")?;
        Some(workspace::relative_key(
            name.trim_start_matches("./").trim_start_matches(r".\"),
        )?)
    };
    let authored_file = authored_in
        .zip(relative.as_ref())
        .map(|(base, file)| base.join(file));
    for root in roots {
        let base = Path::new(&root);
        let candidate = if let Some(file) = &authored_file {
            let Some(suffix) = absolute_suffix(base, file) else {
                continue;
            };
            base.join(suffix)
        } else if let Some(name) = &relative {
            base.join(name)
        } else if let Some(suffix) = absolute_suffix(base, &path) {
            base.join(suffix)
        } else {
            continue;
        };
        if let Ok(found) = tracked_path(base, &candidate) {
            matched.insert(found.clone());
            let depth = base.components().count();
            if selected.as_ref().is_none_or(|(score, _, _)| depth > *score) {
                let relative = found
                    .strip_prefix(base)
                    .ok()
                    .and_then(Path::to_str)
                    .ok_or("This file path is not UTF-8.")?
                    .replace('\\', "/");
                selected = Some((depth, root, relative));
            }
        }
    }
    if relative.is_some() && authored_file.is_none() && matched.len() > 1 {
        return Err("More than one workspace contains this file. Choose it from Files.".into());
    }
    let (_, root_id, relative) = selected.ok_or(if authored_file.is_some() {
        "The file is unavailable in the agent's original workspace. Check that the folder is attached in Files."
    } else {
        "The file is unavailable in this discussion's workspaces."
    })?;
    Ok(LocalTarget {
        root_id,
        relative,
        line,
    })
}

#[tauri::command]
pub(crate) async fn resolve_preview_link(
    engine: AppState<'_>,
    id: String,
    reference: String,
    message_id: Option<String>,
) -> Result<LocalTarget, String> {
    let engine = engine.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        resolve_link(&engine, &id, &reference, message_id.as_deref())
    })
    .await
    .map_err(|error| error.to_string())?
}

async fn local_file(
    engine: &Arc<Engine>,
    id: String,
    root_id: String,
    relative: String,
) -> Result<(PathBuf, PathBuf), String> {
    let root = explorer_runtime::resolve(engine, id, root_id).await?;
    let relative = workspace::relative_key(&relative)?;
    tauri::async_runtime::spawn_blocking(move || {
        let path = tracked_path(&root, &root.join(relative))?;
        Ok((root, path))
    })
    .await
    .map_err(|error| error.to_string())?
}

fn kind(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "png" | "jpeg" | "jpg" | "gif" | "webp" | "apng" => "image",
        "htm" | "html" => "html",
        _ => "source",
    }
}

#[tauri::command]
pub(crate) async fn workspace_preview_kind(
    engine: AppState<'_>,
    id: String,
    root_id: String,
    relative: String,
) -> Result<&'static str, String> {
    let (_, path) = local_file(engine.inner(), id, root_id, relative).await?;
    Ok(kind(&path))
}

fn image_reply(
    bytes: Vec<u8>,
    info: media_image::ImageInfo,
    title: String,
    thumbnail: bool,
) -> Result<Response, String> {
    let (mime, bytes) = if thumbnail {
        ("image/png", media_image::thumbnail(&bytes, &info)?)
    } else {
        (info.mime, bytes)
    };
    let header = serde_json::to_vec(&ImageHeader {
        mime,
        width: info.width,
        height: info.height,
        title,
    })
    .map_err(|error| error.to_string())?;
    let mut body = Vec::with_capacity(4 + header.len() + bytes.len());
    body.extend_from_slice(&(header.len() as u32).to_le_bytes());
    body.extend_from_slice(&header);
    body.extend_from_slice(&bytes);
    Ok(Response::new(body))
}

#[tauri::command]
pub(crate) async fn read_preview_image(
    engine: AppState<'_>,
    id: String,
    target: ImageTarget,
    thumbnail: bool,
) -> Result<Response, String> {
    let _slot = engine
        .media_slots
        .acquire()
        .await
        .map_err(|_| "Image preview is closing.")?;
    let file = match target {
        ImageTarget::Workspace { root_id, relative } => {
            let (_, file) = local_file(engine.inner(), id, root_id, relative).await?;
            file
        }
        ImageTarget::Attachment { attachment_id } => {
            let engine = engine.inner().clone();
            return tauri::async_runtime::spawn_blocking(move || {
                engine.store.get_session(&id)?;
                let title = engine
                    .attachments
                    .list(&id)?
                    .into_iter()
                    .find(|attachment| attachment.id == attachment_id)
                    .map(|attachment| attachment.name)
                    .ok_or("This attachment is unavailable in this discussion.")?;
                let file = engine.attachments.path(&id, &attachment_id)?;
                let (info, bytes) = media_image::read(&file)?;
                image_reply(bytes, info, title, thumbnail)
            })
            .await
            .map_err(|error| error.to_string())?;
        }
        ImageTarget::Link {
            reference,
            message_id,
        } => {
            let snapshot = engine.inner().clone();
            let session = id.clone();
            let target = tauri::async_runtime::spawn_blocking(move || {
                resolve_link(&snapshot, &session, &reference, message_id.as_deref())
            })
            .await
            .map_err(|error| error.to_string())??;
            let (_, file) = local_file(engine.inner(), id, target.root_id, target.relative).await?;
            file
        }
    };
    tauri::async_runtime::spawn_blocking(move || {
        let title = file
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let (info, bytes) = media_image::read(&file)?;
        image_reply(bytes, info, title, thumbnail)
    })
    .await
    .map_err(|error| error.to_string())?
}

fn bounded_text(path: &Path, limit: usize) -> Result<String, String> {
    let file = std::fs::File::open(path).map_err(|error| error.to_string())?;
    if !file
        .metadata()
        .map_err(|error| error.to_string())?
        .is_file()
    {
        return Err("Choose an existing file.".into());
    }
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() > limit {
        return Err("This HTML resource exceeds the preview size limit.".into());
    }
    String::from_utf8(bytes).map_err(|_| "The HTML preview requires UTF-8 text.".into())
}

fn asset_path(root: &Path, parent: &Path, raw: &str) -> Option<PathBuf> {
    if raw.len() > 2048 || raw.starts_with(['/', '\\']) || raw.contains(['#', '?', ':', '\0']) {
        return None;
    }
    let decoded = percent_decode(raw).ok()?;
    if decoded.starts_with(['/', '\\']) || decoded.contains([':', '\0']) {
        return None;
    }
    tracked_path(root, &parent.join(decoded)).ok()
}

fn render_html(root: &Path, file: &Path) -> Result<String, String> {
    let source = bounded_text(file, 2 * 1024 * 1024)?;
    let parent = file
        .parent()
        .ok_or("The HTML file has no containing folder.")?;
    let mut seen = 0u8;
    let mut remaining = 2 * 1024 * 1024;
    html_preview::sanitize_with_assets(&source, |asset, reference| {
        if seen >= 24 || remaining < 256 {
            return None;
        }
        seen += 1;
        let path = asset_path(root, parent, reference)?;
        let length = std::fs::metadata(&path).ok()?.len();
        let data = match asset {
            html_preview::AssetKind::Stylesheet
                if path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("css")) =>
            {
                let css = bounded_text(&path, remaining.min(128 * 1024)).ok()?;
                html_preview::stylesheet_with_fonts(&css, &mut |kind, reference| {
                    if kind != html_preview::AssetKind::Font || seen >= 24 || remaining < 256 {
                        return None;
                    }
                    seen += 1;
                    let font = asset_path(root, path.parent()?, reference)?;
                    let data = preview_font(&font, remaining.min(512 * 1024))?;
                    remaining = remaining.checked_sub(data.len())?;
                    Some(data)
                })
            }
            html_preview::AssetKind::Image if length <= remaining.min(512 * 1024) as u64 => {
                let (info, bytes) = media_image::read(&path).ok()?;
                if bytes.len() > 512 * 1024 {
                    return None;
                }
                format!("data:{};base64,{}", info.mime, STANDARD.encode(bytes))
            }
            html_preview::AssetKind::Font => preview_font(&path, remaining.min(512 * 1024))?,
            _ => return None,
        };
        remaining = remaining.checked_sub(data.len())?;
        Some(data)
    })
}

fn preview_font(path: &Path, limit: usize) -> Option<String> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    let (mime, signature): (&str, &[u8]) = match extension.as_str() {
        "woff" => ("font/woff", b"wOFF"),
        "woff2" => ("font/woff2", b"wOF2"),
        "ttf" => ("font/ttf", b"\x00\x01\x00\x00"),
        "otf" => ("font/otf", b"OTTO"),
        _ => return None,
    };
    let file = std::fs::File::open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() > limit || !bytes.starts_with(signature) {
        return None;
    }
    Some(format!("data:{mime};base64,{}", STANDARD.encode(bytes)))
}

#[tauri::command]
pub(crate) async fn open_html_preview(
    engine: AppState<'_>,
    id: String,
    root_id: String,
    relative: String,
) -> Result<String, String> {
    let (root, file) = local_file(engine.inner(), id, root_id, relative).await?;
    if kind(&file) != "html" {
        return Err("Choose an HTML file.".into());
    }
    tauri::async_runtime::spawn_blocking(move || render_html(&root, &file))
        .await
        .map_err(|error| error.to_string())?
}

#[tauri::command]
pub(crate) async fn open_attachment_html(
    engine: AppState<'_>,
    id: String,
    attachment_id: String,
) -> Result<String, String> {
    let engine = engine.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        engine.store.get_session(&id)?;
        let record = engine
            .attachments
            .list(&id)?
            .into_iter()
            .find(|attachment| attachment.id == attachment_id)
            .ok_or("This attachment is unavailable in this discussion.")?;
        if kind(Path::new(&record.name)) != "html" {
            return Err("Choose an HTML attachment.".into());
        }
        let path = engine.attachments.path(&id, &attachment_id)?;
        let source = bounded_text(&path, 2 * 1024 * 1024)?;
        html_preview::sanitize(&source)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub(crate) async fn render_html_snippet(
    engine: AppState<'_>,
    id: String,
    source: String,
) -> Result<String, String> {
    let engine = engine.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        engine.store.get_session(&id)?;
        html_preview::sanitize(&source)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[cfg(windows)]
fn shell_open(value: &std::ffi::OsStr) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    let open = [b'o' as u16, b'p' as u16, b'e' as u16, b'n' as u16, 0];
    let path: Vec<u16> = value.encode_wide().chain(std::iter::once(0)).collect();
    if path[..path.len() - 1].contains(&0) {
        return Err("Invalid browser target.".into());
    }
    let status = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            open.as_ptr(),
            path.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            1,
        )
    } as isize;
    if status <= 32 {
        return Err(format!(
            "Windows could not open the browser (code {status})."
        ));
    }
    Ok(())
}

#[cfg(not(windows))]
fn shell_open(_value: &std::ffi::OsStr) -> Result<(), String> {
    Err("Opening a browser from the preview is available on Windows.".into())
}

#[tauri::command]
pub(crate) fn open_original_codex_chat(
    window: tauri::WebviewWindow,
    engine: AppState<'_>,
    id: String,
    message_id: Option<String>,
) -> Result<(), String> {
    if window.label() != "main" {
        return Err("Open linked chats from the main window.".into());
    }
    let session = engine.store.get_session(&id)?;
    let thread = match message_id {
        Some(message_id) => session
            .messages
            .iter()
            .find(|message| message.id == message_id && message.agent == "codex")
            .and_then(|message| message.remote_thread_id.as_ref()),
        None => session.provider_sessions.get("codex-desktop"),
    }
    .ok_or("This discussion has no saved Codex Desktop chat.")?;
    let thread =
        uuid::Uuid::parse_str(thread).map_err(|_| "The saved Codex Desktop chat ID is invalid.")?;
    if thread.is_nil() {
        return Err("The saved Codex Desktop chat ID is invalid.".into());
    }
    shell_open(std::ffi::OsStr::new(&format!("codex://threads/{thread}")))
}

fn browser_url(reference: &str) -> Result<Url, String> {
    let url = Url::parse(reference).map_err(|_| "Invalid web address.")?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("Choose a normal HTTP or HTTPS link.".into());
    }
    Ok(url)
}

#[tauri::command]
pub(crate) async fn open_external_web_link(reference: String) -> Result<(), String> {
    if reference.len() > 16_384 {
        return Err("This web address is too long.".into());
    }
    let url = browser_url(&reference)?;
    tauri::async_runtime::spawn_blocking(move || shell_open(std::ffi::OsStr::new(url.as_str())))
        .await
        .map_err(|error| error.to_string())?
}

#[tauri::command]
pub(crate) async fn open_html_in_browser(
    engine: AppState<'_>,
    id: String,
    root_id: String,
    relative: String,
) -> Result<(), String> {
    let (_, path) = local_file(engine.inner(), id, root_id, relative).await?;
    if kind(&path) != "html" {
        return Err("Choose an HTML file.".into());
    }
    let url = Url::from_file_path(explorer_runtime::display(&path))
        .map_err(|_| "Could not open this HTML file in a browser.")?;
    tauri::async_runtime::spawn_blocking(move || shell_open(std::ffi::OsStr::new(url.as_str())))
        .await
        .map_err(|error| error.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_normal_web_urls_can_be_opened_externally() {
        assert!(browser_url("https://example.invalid/").is_ok());
        for url in [
            "javascript:alert(1)",
            "file:///C:/test",
            "https://user:pass@example.invalid/",
        ] {
            assert!(browser_url(url).is_err());
        }
    }
    #[test]
    fn outside_absolute_targets_do_not_enter_workspace_resolution() {
        let folder = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(folder.path()).unwrap();
        let target = root.join("new.rs");
        assert_eq!(
            absolute_suffix(&root, &target),
            Some(PathBuf::from("new.rs"))
        );
        assert_eq!(
            absolute_suffix(&root, &root.with_extension("outside").join("new.rs")),
            None
        );
        assert!(tracked_path(&root, &root.join("../external.rs")).is_err());
    }

    #[test]
    fn local_references_keep_spaces_and_line_anchors() {
        let (path, line) = reference_path("./src/space%20name.rs#L7-L9").unwrap();
        assert_eq!(path, PathBuf::from("./src/space name.rs"));
        assert_eq!(line, Some(7));
        assert!(reference_path("https://example.invalid/a.png").is_err());
    }

    #[test]
    fn relative_links_use_the_original_author_workspace_without_expanding_scope() {
        let folder = tempfile::tempdir().unwrap();
        let room = folder.path().join("room");
        let author = room.join("author");
        let other = folder.path().join("other");
        std::fs::create_dir_all(&author).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        for root in [&room, &author, &other] {
            std::fs::write(root.join("reference.md"), "fixture").unwrap();
        }
        let scoped = |path: &Path| path.canonicalize().unwrap().to_str().unwrap().to_owned();
        let roots = vec![scoped(&room), scoped(&other)];
        let result = resolve_scoped_link("reference.md#L7", roots.clone(), Some(&author)).unwrap();
        assert_eq!(result.root_id, scoped(&room));
        assert_eq!(result.relative, "author/reference.md");
        assert_eq!(result.line, Some(7));
        assert!(resolve_scoped_link("reference.md", roots, None).is_err());

        let result = resolve_scoped_link("reference.md", vec![scoped(&other)], Some(&author));
        assert!(result.err().unwrap().contains("original workspace"));
        assert!(resolve_scoped_link("reference.md", vec![scoped(&other)], None).is_ok());

        std::fs::remove_file(author.join("reference.md")).unwrap();
        let result = resolve_scoped_link("reference.md", vec![scoped(&room)], Some(&author));
        assert!(result.err().unwrap().contains("original workspace"));
    }

    #[test]
    fn historical_claude_workspace_is_valid_but_older_codex_desktop_preference_is_not() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().to_str().unwrap();
        let mut reply = crate::message("assistant", "claude", String::new(), "complete");
        reply.decision_audience = Some(crate::decisions::Audience {
            routes: vec![crate::decisions::Route {
                agent: "claude".into(),
                binding: "old".into(),
                profile: None,
                thread: None,
                linked: true,
                workspace: Some(path.into()),
                executable: None,
            }],
        });
        assert_eq!(source_workspace(&reply), Some(folder.path()));

        reply.agent = "codex".into();
        reply.decision_audience.as_mut().unwrap().routes[0].agent = "codex".into();
        assert_eq!(source_workspace(&reply), None);
        reply.source_workspace = Some(path.into());
        assert_eq!(source_workspace(&reply), Some(folder.path()));
    }
}

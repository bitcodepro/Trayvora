use crate::{
    collaboration, explorer_runtime, lock, preview_diff, preview_syntax, publish_session, queue,
    queue_runtime, storage::Session, workspace, workspace_git, AppState,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};
use tauri::AppHandle;
use uuid::Uuid;

const DISPLAY_LIMIT: usize = 400 * 1024;
const MAX_ROWS: usize = 8_000;
const MAX_QUOTE_BYTES: usize = 120_000;
/// Larger text files are shown one page at a time.
const MAX_TEXT_BYTES: u64 = 32 * 1024 * 1024;
const MAX_LINE_CHARS: usize = 12_000;
/// Lines shown above the requested line when a page starts there.
const PAGE_CONTEXT: usize = 35;

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Row {
    kind: &'static str,
    text: String,
    tokens: Vec<preview_syntax::Token>,
    old_line: Option<usize>,
    new_line: Option<usize>,
}

#[derive(Clone, Serialize)]
struct SplitRow {
    left: Option<Row>,
    right: Option<Row>,
}

#[derive(Clone, Serialize)]
pub(crate) struct Snapshot {
    id: String,
    path: String,
    language: &'static str,
    truncated: bool,
    line_endings_changed: bool,
    rows: Vec<Row>,
    split: Vec<SplitRow>,
    folds: Vec<preview_syntax::Fold>,
    /// Absolute number of the first displayed source line.
    #[serde(rename = "firstLine")]
    first_line: usize,
    /// True when the file is larger than the displayed page.
    paged: bool,
    #[serde(rename = "hasMore")]
    has_more: bool,
    #[serde(rename = "focusLine", skip_serializing_if = "Option::is_none")]
    focus_line: Option<usize>,
}

#[derive(Clone, PartialEq, Eq)]
struct ViewScope {
    primary: Option<String>,
    added: Vec<String>,
    codex: Option<String>,
    claude: Option<crate::claude_binding::ClaudeBinding>,
}

impl From<&Session> for ViewScope {
    fn from(session: &Session) -> Self {
        Self {
            primary: session.effective_workspace().map(str::to_owned),
            added: session.explorer_folders.clone(),
            codex: session.provider_sessions.get("codex-desktop").cloned(),
            claude: session.claude_binding.clone(),
        }
    }
}

struct CachedPreview {
    discussion: String,
    root_id: String,
    scope: ViewScope,
    diff: bool,
    view: Snapshot,
}

#[derive(Default)]
pub(crate) struct PreviewCache(Mutex<VecDeque<Arc<CachedPreview>>>);

pub(crate) fn make_source(path: &str, source: &str) -> Snapshot {
    let cap = floor_boundary(source, DISPLAY_LIMIT);
    let lines = source[..cap]
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .take(MAX_ROWS + 1)
        .collect::<Vec<_>>();
    let truncated = cap < source.len() || lines.len() > MAX_ROWS;
    source_rows(path, lines, 1, truncated)
}

fn source_rows(path: &str, mut lines: Vec<&str>, first_line: usize, truncated: bool) -> Snapshot {
    lines.truncate(MAX_ROWS);
    let syntax = preview_syntax::analyze(path, &lines);
    let rows = lines
        .into_iter()
        .zip(syntax.lines)
        .enumerate()
        .map(|(row, (text, tokens))| Row {
            kind: "source",
            text: text.to_owned(),
            tokens,
            old_line: None,
            new_line: Some(first_line + row),
        })
        .collect();
    Snapshot {
        id: Uuid::new_v4().to_string(),
        path: path.to_owned(),
        language: syntax.language,
        truncated,
        rows,
        split: vec![],
        line_endings_changed: false,
        folds: syntax.folds,
        first_line,
        paged: false,
        has_more: false,
        focus_line: None,
    }
}

/// One page of a text file: the requested line with some context, within the display limits.
pub(crate) struct SourcePage {
    lines: Vec<String>,
    first_line: usize,
    has_more: bool,
    clipped: bool,
}

pub(crate) fn read_source_page(
    path: &std::path::Path,
    line: usize,
    limit: usize,
    max_rows: usize,
) -> Result<SourcePage, String> {
    let line = line.max(1);
    let file =
        std::fs::File::open(path).map_err(|error| format!("Cannot open this file: {error}"))?;
    let size = file
        .metadata()
        .map_err(|error| format!("Cannot open this file: {error}"))?
        .len();
    if size > MAX_TEXT_BYTES {
        return Err("Preview supports text files up to 32 MiB.".into());
    }
    drop(file);
    // Show the file from the top when the line is on the first page, otherwise start just above it.
    let page = read_page(path, 1, 0, line, limit, max_rows)?;
    if page.first_line + page.lines.len() > line {
        return Ok(page);
    }
    let first = line.saturating_sub(PAGE_CONTEXT).max(1);
    read_page(path, first, line, line, limit, max_rows)
}

/// Reads from line `first` until `max_rows` lines, or `limit` bytes once `include` is shown.
fn read_page(
    path: &std::path::Path,
    first: usize,
    include: usize,
    line: usize,
    limit: usize,
    max_rows: usize,
) -> Result<SourcePage, String> {
    use std::io::BufRead;
    let file =
        std::fs::File::open(path).map_err(|error| format!("Cannot open this file: {error}"))?;
    let mut reader = std::io::BufReader::new(file);
    let mut lines = Vec::new();
    let mut bytes = 0;
    let mut clipped = false;
    let mut buffer = Vec::new();
    let mut number = 0;
    let mut has_more = false;
    loop {
        buffer.clear();
        if reader
            .read_until(b'\n', &mut buffer)
            .map_err(|error| format!("Cannot read this file: {error}"))?
            == 0
        {
            break;
        }
        number += 1;
        if buffer.contains(&0) {
            return Err("This is a binary file.".into());
        }
        if number < first {
            continue;
        }
        if lines.len() >= max_rows || (bytes >= limit && number > include) {
            has_more = true;
            break;
        }
        let text =
            std::str::from_utf8(&buffer).map_err(|_| "Cannot preview this file as UTF-8 text.")?;
        let text = text.strip_suffix('\n').unwrap_or(text);
        let text = text.strip_suffix('\r').unwrap_or(text);
        let shown = match text.char_indices().nth(MAX_LINE_CHARS) {
            Some((end, _)) => {
                clipped = true;
                &text[..end]
            }
            None => text,
        };
        bytes += shown.len() + 1;
        lines.push(shown.to_owned());
    }
    if !has_more && line > number.max(1) {
        return Err(format!(
            "The file has {number} lines; line {line} does not exist."
        ));
    }
    Ok(SourcePage {
        lines,
        first_line: first,
        has_more,
        clipped,
    })
}

fn page_snapshot(path: &str, page: SourcePage, focus: Option<usize>) -> Snapshot {
    let paged = page.first_line > 1 || page.has_more;
    let mut view = source_rows(
        path,
        page.lines.iter().map(String::as_str).collect(),
        page.first_line,
        page.clipped,
    );
    view.paged = paged;
    view.has_more = page.has_more;
    view.focus_line = focus;
    view
}

fn diff_cell(path: &str, line: preview_diff::DiffLine) -> Row {
    let kind = match line.kind {
        "addition" => "added",
        "deletion" => "removed",
        value => value,
    };
    let tokens = if matches!(kind, "added" | "removed" | "context") {
        preview_syntax::tokens(path, &line.text)
    } else {
        vec![]
    };
    Row {
        kind,
        text: line.text,
        tokens,
        old_line: line.old_line,
        new_line: line.new_line,
    }
}

pub(crate) fn make_diff(path: &str, text: &str) -> Result<Snapshot, String> {
    let language = preview_syntax::analyze(path, &[]).language;
    let document = preview_diff::parse(text)?;
    let mut size = 0;
    let mut rows = vec![];
    let mut split = vec![];
    let mut truncated = false;
    for row in document.unified {
        size += row.text.len() + 1;
        if size > DISPLAY_LIMIT || rows.len() >= MAX_ROWS {
            truncated = true;
            break;
        }
        rows.push(diff_cell(path, row));
    }
    size = 0;
    for row in document.split {
        size += row.left.as_ref().map_or(0, |row| row.text.len() + 1);
        size += row.right.as_ref().map_or(0, |row| row.text.len() + 1);
        if size > 2 * DISPLAY_LIMIT || split.len() >= MAX_ROWS {
            truncated = true;
            break;
        }
        split.push(SplitRow {
            left: row.left.map(|line| diff_cell(path, line)),
            right: row.right.map(|line| diff_cell(path, line)),
        });
    }
    Ok(Snapshot {
        id: Uuid::new_v4().to_string(),
        path: path.to_owned(),
        language,
        truncated,
        rows,
        split,
        line_endings_changed: document.line_endings_changed,
        folds: vec![],
        first_line: 1,
        paged: false,
        has_more: false,
        focus_line: None,
    })
}

struct ByteLimit(usize);
impl ByteLimit {
    fn take<'a>(&mut self, text: &'a str) -> (&'a str, bool) {
        let count = floor_boundary(text, self.0);
        self.0 -= count;
        (&text[..count], count < text.len())
    }
}

fn floor_boundary(text: &str, limit: usize) -> usize {
    let mut end = text.len().min(limit);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    end
}

#[tauri::command]
pub(crate) async fn open_code_preview(
    engine: AppState<'_>,
    id: String,
    root_id: String,
    relative: String,
    diff: bool,
    line: Option<usize>,
) -> Result<Snapshot, String> {
    let relative = workspace::relative_key(&relative)?;
    if relative.is_empty() {
        return Err("Choose a file to preview.".into());
    }
    let initial = ViewScope::from(&engine.store.get_session(&id)?);
    let root = explorer_runtime::resolve(engine.inner(), id.clone(), root_id.clone()).await?;
    let diff_text = if diff {
        Some(workspace_git::read_diff(&root, &relative).await?)
    } else {
        None
    };
    let view = tauri::async_runtime::spawn_blocking(move || match diff_text {
        Some(text) => make_diff(&relative, &text),
        None => {
            let file = workspace::resolve_file(&root.to_string_lossy(), &relative)?;
            let page = read_source_page(&file, line.unwrap_or(1), DISPLAY_LIMIT, MAX_ROWS)?;
            Ok(page_snapshot(&relative, page, line))
        }
    })
    .await
    .map_err(|error| error.to_string())??;
    if initial != ViewScope::from(&engine.store.get_session(&id)?) {
        return Err("The workspace changed before the file was opened. Open it again.".into());
    }
    let mut cache = lock(&engine.previews.0)?;
    cache.push_back(Arc::new(CachedPreview {
        discussion: id,
        root_id,
        scope: initial,
        diff,
        view: view.clone(),
    }));
    while cache.len() > 4 {
        cache.pop_front();
    }
    Ok(view)
}

/// Opens a file the user chose anywhere on a local drive, read-only. It is not cached for questions.
#[tauri::command]
pub(crate) async fn open_local_preview(
    path: std::path::PathBuf,
    line: Option<usize>,
) -> Result<Snapshot, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let parent = path.parent().ok_or("Choose a file to preview.")?;
        workspace::local_folder(parent)?;
        let metadata = std::fs::symlink_metadata(&path).map_err(|_| "Choose an existing file.")?;
        #[cfg(windows)]
        let reparse = {
            use std::os::windows::fs::MetadataExt;
            metadata.file_attributes() & 0x400 != 0
        };
        #[cfg(not(windows))]
        let reparse = metadata.file_type().is_symlink();
        if reparse || !metadata.is_file() {
            return Err("Choose a regular file without links.".into());
        }
        let label =
            explorer_runtime::display(&std::path::absolute(&path).map_err(|e| e.to_string())?);
        let page = read_source_page(&path, line.unwrap_or(1), DISPLAY_LIMIT, MAX_ROWS)?;
        Ok(page_snapshot(&label, page, line))
    })
    .await
    .map_err(|error| error.to_string())?
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Side {
    Source,
    Unified,
    Left,
    Right,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Selection {
    side: Side,
    start_row: usize,
    start_offset: usize,
    end_row: usize,
    end_offset: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Question {
    Draft,
    What,
    How,
}

#[derive(Serialize)]
pub(crate) struct QuestionOutcome {
    session: Session,
    truncated: bool,
}

struct Quote {
    text: String,
    label: String,
    truncated: bool,
}

fn utf16_to_byte(text: &str, offset: usize) -> Result<usize, String> {
    let mut units = 0;
    for (byte, character) in text.char_indices() {
        if units == offset {
            return Ok(byte);
        }
        units += character.len_utf16();
        if units > offset {
            break;
        }
    }
    if units == offset {
        Ok(text.len())
    } else {
        Err("This selection no longer matches the preview.".into())
    }
}

fn selected_row(view: &Snapshot, side: Side, index: usize) -> Option<&Row> {
    match side {
        Side::Source | Side::Unified => view.rows.get(index),
        Side::Left => view.split.get(index)?.left.as_ref(),
        Side::Right => view.split.get(index)?.right.as_ref(),
    }
}

fn range_label(side: Side, first: usize, last: usize) -> String {
    let label = match side {
        Side::Source => "line",
        Side::Left => "original line",
        Side::Right => "working line",
        Side::Unified => "diff row",
    };
    if first == last {
        format!("{label} {first}")
    } else {
        format!("{label}s {first}–{last}")
    }
}

fn capture(
    view: &Snapshot,
    diff: bool,
    selection: Selection,
    limit: usize,
) -> Result<Quote, String> {
    let Selection {
        side,
        start_row,
        start_offset,
        end_row,
        end_offset,
    } = selection;
    if (side == Side::Source) == diff || (start_row, start_offset) > (end_row, end_offset) {
        return Err("Select text in the displayed source or diff.".into());
    }
    let first = selected_row(view, side, start_row).ok_or("Select a visible line.")?;
    let last = selected_row(view, side, end_row).ok_or("Select a visible line.")?;
    let caret = start_row == end_row && start_offset == end_offset;
    let start_byte = utf16_to_byte(&first.text, start_offset)?;
    let end_byte = utf16_to_byte(&last.text, end_offset)?;
    let mut text = String::new();
    let mut budget = ByteLimit(limit);
    let mut truncated = false;
    let number = |row: &Row, i: usize| match side {
        Side::Source | Side::Right => row.new_line.unwrap_or(i + 1),
        Side::Left => row.old_line.unwrap_or(i + 1),
        Side::Unified => i + 1,
    };
    let start = number(first, start_row);
    let mut end = start;
    for index in start_row..=end_row {
        let Some(row) = selected_row(view, side, index) else {
            continue;
        };
        if index == end_row && end_offset == 0 && index != start_row {
            break;
        }
        let slice = if caret {
            row.text.as_str()
        } else {
            let from = if index == start_row { start_byte } else { 0 };
            let to = if index == end_row {
                end_byte
            } else {
                row.text.len()
            };
            &row.text[from..to]
        };
        if index != start_row {
            if budget.0 == 0 {
                truncated = true;
                break;
            }
            text.push('\n');
            budget.0 -= 1;
        }
        let marker = if side == Side::Unified {
            match row.kind {
                "added" => "+",
                "removed" => "-",
                "context" => " ",
                _ => "",
            }
        } else {
            ""
        };
        if marker.len() > budget.0 {
            truncated = true;
            break;
        }
        text.push_str(marker);
        budget.0 -= marker.len();
        let (portion, clipped) = budget.take(slice);
        text.push_str(portion);
        end = number(row, index);
        if clipped {
            truncated = true;
            break;
        }
    }
    Ok(Quote {
        text,
        label: range_label(side, start, end),
        truncated,
    })
}

/// Quote exactly the displayed review snapshot using the same UTF-16 and
/// blank-line handling as a file opened from the Explorer.
pub(crate) fn review_quote(
    view: &Snapshot,
    source: bool,
    selection: Selection,
) -> Result<String, String> {
    let quote = capture(view, !source, selection, MAX_QUOTE_BYTES)?;
    if quote.truncated {
        return Err("Selection exceeds 120 KB. Choose a smaller range.".into());
    }
    Ok(quote_text(&view.path, &quote, &Question::Draft))
}

fn quote_text(path: &str, quote: &Quote, action: &Question) -> String {
    let intro = match action {
        Question::Draft => "",
        Question::What => "What is the selected code or change?\n\n",
        Question::How => "How does the selected code or change work?\n\n",
    };
    let excerpt = if quote.text.is_empty() {
        "(blank line)".into()
    } else {
        quote
            .text
            .split('\n')
            .map(|line| format!("> {line}"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let clipped = if quote.truncated {
        " (excerpt truncated)"
    } else {
        ""
    };
    format!(
        "{intro}Selected from {path}, {}{clipped}:\n\n{excerpt}",
        quote.label
    )
}

#[tauri::command]
pub(crate) async fn ask_about_preview(
    app: AppHandle,
    engine: AppState<'_>,
    id: String,
    preview_id: String,
    agent: String,
    action: Question,
    selection: Selection,
) -> Result<QuestionOutcome, String> {
    if !matches!(agent.as_str(), "codex" | "claude") {
        return Err("Choose Codex or Claude for this question.".into());
    }
    let cached = lock(&engine.previews.0)?
        .iter()
        .find(|saved| saved.discussion == id && saved.view.id == preview_id)
        .cloned()
        .ok_or("This preview expired. Reopen the file before asking.")?;
    let quote = capture(&cached.view, cached.diff, selection, MAX_QUOTE_BYTES)?;
    let text = quote_text(&cached.view.path, &quote, &action);
    explorer_runtime::resolve(engine.inner(), id.clone(), cached.root_id.clone()).await?;
    let ensure_scope = |session: &Session| {
        if cached.scope != ViewScope::from(session) {
            return Err("The workspace changed. Reopen the file before asking.".into());
        }
        Ok(())
    };
    let session = if matches!(action, Question::Draft) {
        let (session, ()) = engine.store.update_session(&id, |session| {
            ensure_scope(session)?;
            let draft = session.draft.get_or_insert_with(|| queue::Draft {
                text: String::new(),
                recipient: agent.clone(),
                delivery: collaboration::Delivery::default(),
                attachment_ids: vec![],
            });
            let next = if draft.text.trim().is_empty() {
                text
            } else {
                format!("{}\n\n{text}", draft.text)
            };
            if next.len() > 256 * 1024 {
                return Err("The current draft and selection exceed 256 KB.".into());
            }
            draft.text = next;
            draft.recipient = agent;
            draft.delivery = collaboration::Delivery::default();
            Ok(())
        })?;
        publish_session(&app, &session);
        session
    } else {
        let entry = queue::Entry::new(agent, text, vec![], collaboration::Delivery::default())?;
        queue_runtime::enqueue_checked(&app, engine.inner(), &id, entry, ensure_scope)?
    };
    Ok(QuestionOutcome {
        session,
        truncated: quote.truncated,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn at(
        side: Side,
        start_row: usize,
        start_offset: usize,
        end_row: usize,
        end_offset: usize,
    ) -> Selection {
        Selection {
            side,
            start_row,
            start_offset,
            end_row,
            end_offset,
        }
    }
    #[test]
    fn caret_on_blank_line_never_uses_previous_lines() {
        let view = make_source("sample.rs", "before\n\nafter");
        let quote = capture(&view, false, at(Side::Source, 1, 0, 1, 0), 30).unwrap();
        assert_eq!(quote.label, "line 2");
        assert!(quote.text.is_empty());
        assert!(!quote_text("sample.rs", &quote, &Question::Draft).contains("before"));
    }
    #[test]
    fn utf16_offsets_preserve_surrogates_and_exclude_unselected_next_line() {
        let view = make_source("sample.rs", "A😃B\nfollowing");
        assert!(capture(&view, false, at(Side::Source, 0, 2, 0, 3), 40).is_err());
        let quote = capture(&view, false, at(Side::Source, 0, 1, 1, 0), 40).unwrap();
        assert_eq!(quote.label, "line 1");
        assert_eq!(quote.text, "😃B");
    }
    #[test]
    fn truncation_labels_only_lines_in_the_excerpt() {
        let view = make_source("sample.cs", "abc\nDEFG\nlast line");
        let quote = capture(&view, false, at(Side::Source, 0, 0, 2, 9), 6).unwrap();
        assert!(quote.truncated);
        assert_eq!(quote.text, "abc\nDE");
        assert_eq!(quote.label, "lines 1–2");
    }
    fn numbered(count: usize) -> tempfile::NamedTempFile {
        use std::io::Write;
        let mut file = tempfile::NamedTempFile::new().unwrap();
        for number in 1..=count {
            writeln!(file, "line {number}").unwrap();
        }
        file.flush().unwrap();
        file
    }

    #[test]
    fn small_files_are_shown_whole_from_line_one() {
        let file = numbered(20);
        let view = page_snapshot(
            "small.txt",
            read_source_page(file.path(), 15, 4096, 100).unwrap(),
            Some(15),
        );
        assert!(!view.paged && !view.has_more && !view.truncated);
        assert_eq!(view.first_line, 1);
        assert_eq!(view.rows.len(), 20);
        assert_eq!(view.rows[14].new_line, Some(15));
        assert_eq!(view.rows[14].text, "line 15");
        assert_eq!(view.focus_line, Some(15));
    }

    #[test]
    fn large_file_pages_keep_absolute_line_numbers() {
        let file = numbered(1_000);
        // A page of at most 100 lines that starts above the requested line.
        let page = read_source_page(file.path(), 500, 1 << 20, 100).unwrap();
        let view = page_snapshot("large.txt", page, Some(500));
        assert!(view.paged && view.has_more);
        assert_eq!(view.first_line, 500 - PAGE_CONTEXT);
        assert_eq!(view.rows.len(), 100);
        let target = &view.rows[500 - view.first_line];
        assert_eq!(target.new_line, Some(500));
        assert_eq!(target.text, "line 500");
        // A quote from the page names the file's own line number.
        let row = 500 - view.first_line;
        let quote = capture(&view, false, at(Side::Source, row, 0, row, 0), 100).unwrap();
        assert_eq!(quote.label, "line 500");
        assert_eq!(quote.text, "line 500");
        // The last page ends at the end of the file.
        let last = read_source_page(file.path(), 1_000, 1 << 20, 100).unwrap();
        assert!(!last.has_more);
        assert_eq!(last.lines.last().map(String::as_str), Some("line 1000"));
        // The byte limit ends a page after the requested line.
        let small = read_source_page(file.path(), 1, 64, 100).unwrap();
        assert!(small.has_more && small.lines.len() < 100);
        // "Next lines" asks for the line after the page plus the context and continues there.
        let shown = small.lines.len();
        let next = read_source_page(file.path(), shown + 1 + PAGE_CONTEXT, 64, 100).unwrap();
        assert_eq!(next.first_line, shown + 1);
        assert_eq!(next.lines[0], format!("line {}", shown + 1));
        assert!(read_source_page(file.path(), 1_001, 1 << 20, 100).is_err());
    }

    #[test]
    fn binary_and_long_lines_are_handled() {
        use std::io::Write;
        let mut binary = tempfile::NamedTempFile::new().unwrap();
        binary.write_all(b"text\n\0binary\n").unwrap();
        assert_eq!(
            read_source_page(binary.path(), 1, 4096, 100)
                .err()
                .as_deref(),
            Some("This is a binary file.")
        );
        let mut long = tempfile::NamedTempFile::new().unwrap();
        long.write_all("é".repeat(MAX_LINE_CHARS + 10).as_bytes())
            .unwrap();
        let page = read_source_page(long.path(), 1, 1 << 20, 100).unwrap();
        assert!(page.clipped);
        assert_eq!(page.lines[0].chars().count(), MAX_LINE_CHARS);
    }

    #[test]
    fn split_quotes_from_the_selected_side() {
        let view = make_diff("example.rs", "@@ -7 +9 @@\n-let old = 1;\n+let new = 2;\n").unwrap();
        let old = capture(&view, true, at(Side::Left, 1, 0, 1, 0), 200).unwrap();
        let new = capture(&view, true, at(Side::Right, 1, 0, 1, 0), 200).unwrap();
        assert_eq!(old.label, "original line 7");
        assert_eq!(new.label, "working line 9");
        assert_eq!(old.text, "let old = 1;");
        assert_eq!(new.text, "let new = 2;");
    }
}

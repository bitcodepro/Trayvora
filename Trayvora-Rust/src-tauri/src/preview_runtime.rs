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
    let mut lines = source[..cap]
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .take(MAX_ROWS + 1)
        .collect::<Vec<_>>();
    let truncated = cap < source.len() || lines.len() > MAX_ROWS;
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
            new_line: Some(row + 1),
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
    }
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
            let text = workspace::read_file(&root.to_string_lossy(), &relative)?;
            Ok(make_source(&relative, &text))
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

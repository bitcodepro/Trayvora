use serde::Serialize;

const MAX_BYTES: usize = 4 * 1024 * 1024;
const MAX_ROWS: usize = 100_000;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DiffLine {
    pub kind: &'static str,
    pub text: String,
    pub old_line: Option<usize>,
    pub new_line: Option<usize>,
    crlf: bool,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SplitRow {
    pub left: Option<DiffLine>,
    pub right: Option<DiffLine>,
}
#[derive(Debug, Serialize)]
pub struct DiffDocument {
    pub unified: Vec<DiffLine>,
    pub split: Vec<SplitRow>,
    pub line_endings_changed: bool,
}

fn range(value: &str, prefix: char) -> Result<(usize, usize), String> {
    let value = value
        .strip_prefix(prefix)
        .ok_or("Invalid diff hunk range.")?;
    let (start, count) = value.split_once(',').unwrap_or((value, "1"));
    let start = start
        .parse::<usize>()
        .map_err(|_| "Invalid diff hunk line number.")?;
    let count = count
        .parse::<usize>()
        .map_err(|_| "Invalid diff hunk line count.")?;
    if start.checked_add(count).is_none() || (count > 0 && start == 0) {
        return Err("Diff hunk line range is out of bounds.".into());
    }
    Ok((start, count))
}
fn hunk(line: &str) -> Result<(usize, usize, usize, usize), String> {
    let body = line
        .strip_prefix("@@ ")
        .ok_or("Invalid diff hunk header.")?;
    let (ranges, _) = body.split_once(" @@").ok_or("Invalid diff hunk header.")?;
    let mut parts = ranges.split_whitespace();
    let (old, old_count) = range(parts.next().ok_or("Missing old diff range.")?, '-')?;
    let (new, new_count) = range(parts.next().ok_or("Missing new diff range.")?, '+')?;
    if parts.next().is_some() {
        return Err("Unexpected diff range.".into());
    }
    Ok((old, old_count, new, new_count))
}
fn flush(split: &mut Vec<SplitRow>, removed: &mut Vec<DiffLine>, added: &mut Vec<DiffLine>) {
    let left = std::mem::take(removed);
    let right = std::mem::take(added);
    let mut left = left.into_iter();
    let mut right = right.into_iter();
    loop {
        let a = left.next();
        let b = right.next();
        if a.is_none() && b.is_none() {
            break;
        }
        split.push(SplitRow { left: a, right: b });
    }
}

/// Parses single- or multi-file unified diffs, validating each hunk's advertised line counts.
pub fn parse(raw: &str) -> Result<DiffDocument, String> {
    if raw.len() > MAX_BYTES {
        return Err("Diff exceeds the 4 MB display limit.".into());
    }
    let mut document = DiffDocument {
        unified: vec![],
        split: vec![],
        line_endings_changed: false,
    };
    let mut removed = Vec::new();
    let mut added = Vec::new();
    let mut active: Option<(usize, usize, usize, usize)> = None;
    for raw_line in raw.split_terminator('\n') {
        let crlf = raw_line.ends_with('\r');
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if document.unified.len() >= MAX_ROWS {
            return Err("Diff exceeds the row display limit.".into());
        }
        let row = if line.starts_with("@@") {
            if active.is_some_and(|(_, a, _, b)| a != 0 || b != 0) {
                return Err("Diff hunk ended before its advertised line counts.".into());
            }
            active = Some(hunk(line)?);
            DiffLine {
                kind: "hunk",
                crlf: false,
                text: line.into(),
                old_line: None,
                new_line: None,
            }
        } else if line == "\\ No newline at end of file" {
            DiffLine {
                kind: "meta",
                crlf: false,
                text: line.into(),
                old_line: None,
                new_line: None,
            }
        } else if let Some((old, old_left, new, new_left)) =
            active.as_mut().filter(|(_, a, _, b)| *a != 0 || *b != 0)
        {
            let (prefix, text) = line
                .split_at_checked(1)
                .ok_or("Missing diff line marker.")?;
            let row = match prefix {
                " " if *old_left > 0 && *new_left > 0 => {
                    let row = DiffLine {
                        kind: "context",
                        crlf,
                        text: text.into(),
                        old_line: Some(*old),
                        new_line: Some(*new),
                    };
                    *old += 1;
                    *new += 1;
                    *old_left -= 1;
                    *new_left -= 1;
                    row
                }
                "-" if *old_left > 0 => {
                    let row = DiffLine {
                        kind: "deletion",
                        crlf,
                        text: text.into(),
                        old_line: Some(*old),
                        new_line: None,
                    };
                    *old += 1;
                    *old_left -= 1;
                    row
                }
                "+" if *new_left > 0 => {
                    let row = DiffLine {
                        kind: "addition",
                        crlf,
                        text: text.into(),
                        old_line: None,
                        new_line: Some(*new),
                    };
                    *new += 1;
                    *new_left -= 1;
                    row
                }
                _ => return Err("Invalid line marker or line count in diff hunk.".into()),
            };
            row
        } else {
            if line.starts_with(['+', '-', ' '])
                && !line.starts_with("+++ ")
                && !line.starts_with("--- ")
            {
                return Err("Diff content appears outside an advertised hunk.".into());
            }
            active = None;
            DiffLine {
                kind: "meta",
                crlf: false,
                text: line.into(),
                old_line: None,
                new_line: None,
            }
        };
        match row.kind {
            "deletion" => removed.push(row.clone()),
            "addition" => added.push(row.clone()),
            _ => {
                flush(&mut document.split, &mut removed, &mut added);
                document.split.push(SplitRow {
                    left: Some(row.clone()),
                    right: Some(row.clone()),
                });
            }
        }
        document.unified.push(row);
    }
    if active.is_some_and(|(_, a, _, b)| a != 0 || b != 0) {
        return Err("Diff ended before its advertised line counts.".into());
    }
    flush(&mut document.split, &mut removed, &mut added);
    document.line_endings_changed = document.split.iter().any(|row| {
        row.left
            .as_ref()
            .zip(row.right.as_ref())
            .is_some_and(|(left, right)| {
                left.kind == "deletion"
                    && right.kind == "addition"
                    && left.text == right.text
                    && left.crlf != right.crlf
            })
    });
    Ok(document)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preserves_line_ending_only_changes_in_diff_metadata() {
        let diff = parse("@@ -1 +1 @@\n-same\r\n+same\n").unwrap();
        assert!(diff.line_endings_changed);
        assert_eq!(diff.split[1].left.as_ref().unwrap().text, "same");
    }
    #[test]
    fn aligns_replacement_runs_and_preserves_context_numbers() {
        let parsed=parse("diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -2,3 +2,4 @@ function\n same\n-old\n-old2\n+new\n+new2\n+new3\n").unwrap();
        let rows = &parsed.split;
        let changes = rows
            .iter()
            .filter(|r| {
                r.left.as_ref().is_some_and(|l| l.kind == "deletion")
                    || r.right.as_ref().is_some_and(|l| l.kind == "addition")
            })
            .collect::<Vec<_>>();
        assert_eq!(changes.len(), 3);
        assert_eq!(changes[0].left.as_ref().unwrap().old_line, Some(3));
        assert_eq!(changes[0].right.as_ref().unwrap().new_line, Some(3));
        assert!(changes[2].left.is_none());
        assert_eq!(changes[2].right.as_ref().unwrap().text, "new3");
    }
    #[test]
    fn distant_hunks_do_not_create_fake_changes() {
        let parsed = parse("@@ -1 +1 @@\n-a\n+b\n@@ -900 +900 @@\n-x\n+y\n").unwrap();
        assert_eq!(parsed.unified.len(), 6);
        assert_eq!(
            parsed
                .split
                .last()
                .unwrap()
                .right
                .as_ref()
                .unwrap()
                .new_line,
            Some(900)
        );
    }
    #[test]
    fn supports_empty_file_and_nonterminated_lines() {
        let parsed = parse("@@ -0,0 +1 @@\n+hello\n\\ No newline at end of file\n").unwrap();
        assert_eq!(parsed.unified[1].new_line, Some(1));
        assert!(parsed.unified[1].old_line.is_none());
    }
    #[test]
    fn validates_counts_and_headers() {
        for raw in [
            "@@ -1,2 +1 @@\n-a\n+b\n",
            "@@ invalid @@\n",
            "@@ -1 +1 @@\n?a\n",
            "@@ -1 +1 @@\n-a\n+b\n+excess\n",
        ] {
            assert!(parse(raw).is_err(), "{raw}");
        }
    }
}

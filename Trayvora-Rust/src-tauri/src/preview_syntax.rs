use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Token {
    pub text: String,
    pub kind: &'static str,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Fold {
    pub start: usize,
    pub end: usize,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyntaxResult {
    pub language: &'static str,
    pub lines: Vec<Vec<Token>>,
    pub folds: Vec<Fold>,
}
pub fn language(path: &str) -> &'static str {
    let extension = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match extension.as_str() {
        "cs" => "csharp",
        "py" | "pyi" => "python",
        "rs" => "rust",
        "js" | "mjs" | "cjs" | "jsx" => "javascript",
        "ts" | "tsx" => "typescript",
        "css" | "scss" | "less" => "css",
        "html" | "htm" => "html",
        "xml" | "xaml" | "axaml" | "csproj" | "fsproj" | "vbproj" | "props" | "targets"
        | "slnx" | "svg" => "xml",
        "yaml" | "yml" => "yaml",
        "json" | "jsonl" => "json",
        "sql" => "sql",
        "md" | "markdown" => "markdown",
        _ => "text",
    }
}
#[derive(Default)]
struct State {
    block: Option<&'static str>,
    string: Option<String>,
}
fn push(tokens: &mut Vec<Token>, text: &str, kind: &'static str) {
    if text.is_empty() {
        return;
    }
    if let Some(last) = tokens.last_mut().filter(|last| last.kind == kind) {
        last.text.push_str(text);
    } else {
        tokens.push(Token {
            text: text.into(),
            kind,
        });
    }
}
fn keyword(word: &str) -> bool {
    matches!(
        word.to_ascii_lowercase().as_str(),
        "abstract"
            | "as"
            | "async"
            | "await"
            | "bool"
            | "break"
            | "case"
            | "catch"
            | "class"
            | "const"
            | "continue"
            | "def"
            | "default"
            | "delete"
            | "do"
            | "else"
            | "enum"
            | "except"
            | "export"
            | "extends"
            | "false"
            | "final"
            | "finally"
            | "fn"
            | "for"
            | "from"
            | "function"
            | "if"
            | "implements"
            | "import"
            | "in"
            | "interface"
            | "internal"
            | "let"
            | "match"
            | "mod"
            | "namespace"
            | "new"
            | "none"
            | "null"
            | "override"
            | "package"
            | "private"
            | "protected"
            | "pub"
            | "public"
            | "raise"
            | "return"
            | "self"
            | "static"
            | "string"
            | "struct"
            | "super"
            | "switch"
            | "throw"
            | "trait"
            | "true"
            | "try"
            | "type"
            | "use"
            | "using"
            | "var"
            | "void"
            | "where"
            | "while"
            | "with"
            | "yield"
            | "select"
            | "insert"
            | "update"
            | "table"
            | "create"
            | "alter"
            | "drop"
            | "join"
            | "left"
            | "right"
            | "inner"
            | "outer"
            | "on"
            | "and"
            | "or"
            | "not"
            | "is"
            | "order"
            | "group"
            | "by"
            | "having"
            | "values"
            | "into"
            | "begin"
            | "end"
            | "then"
            | "when"
    )
}
fn advance(text: &str, at: usize) -> usize {
    at + text[at..].chars().next().unwrap().len_utf8()
}
fn quoted_end(text: &str, start: usize, delimiter: &str) -> Option<usize> {
    let mut at = start;
    while at < text.len() {
        if text[at..].starts_with('\\') {
            at = advance(text, at);
            if at < text.len() {
                at = advance(text, at);
            }
            continue;
        }
        if text[at..].starts_with(delimiter) {
            return Some(at + delimiter.len());
        }
        at = advance(text, at);
    }
    None
}
fn tokenize(text: &str, language: &str, state: &mut State) -> Vec<Token> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < text.len() {
        if let Some(close) = state.block {
            if let Some(end) = text[at..].find(close) {
                let end = at + end + close.len();
                push(&mut out, &text[at..end], "comment");
                at = end;
                state.block = None;
            } else {
                push(&mut out, &text[at..], "comment");
                break;
            }
            continue;
        }
        if let Some(delimiter) = state.string.clone() {
            if let Some(end) = quoted_end(text, at, &delimiter) {
                push(&mut out, &text[at..end], "string");
                at = end;
                state.string = None;
            } else {
                push(&mut out, &text[at..], "string");
                break;
            }
            continue;
        }
        let rest = &text[at..];
        let comment = if matches!(language, "html" | "xml") && rest.starts_with("<!--") {
            Some(("<!--", "-->"))
        } else if rest.starts_with("/*") && !matches!(language, "python" | "yaml" | "json") {
            Some(("/*", "*/"))
        } else {
            None
        };
        if let Some((open, close)) = comment {
            if let Some(end) = rest[open.len()..].find(close) {
                let end = at + open.len() + end + close.len();
                push(&mut out, &text[at..end], "comment");
                at = end;
            } else {
                push(&mut out, rest, "comment");
                state.block = Some(close);
                break;
            }
            continue;
        }
        if rest.starts_with("//")
            && matches!(
                language,
                "csharp" | "rust" | "javascript" | "typescript" | "text"
            )
            || rest.starts_with('#') && matches!(language, "python" | "yaml" | "text")
            || rest.starts_with("--") && language == "sql"
        {
            push(&mut out, rest, "comment");
            break;
        }
        if matches!(language, "html" | "xml") && rest.starts_with('<') {
            let mut end = at + 1;
            let mut quote = None;
            while end < text.len() {
                let c = text[end..].chars().next().unwrap();
                if let Some(q) = quote {
                    if c == q {
                        quote = None;
                    }
                } else if matches!(c, '\'' | '"') {
                    quote = Some(c);
                } else if c == '>' {
                    end += 1;
                    break;
                }
                end = advance(text, end);
            }
            push(&mut out, &text[at..end], "tag");
            at = end;
            continue;
        }
        let delimiter = if language == "python" && rest.starts_with("\"\"\"") {
            Some("\"\"\"")
        } else if language == "python" && rest.starts_with("'''") {
            Some("'''")
        } else if rest.starts_with('"') {
            Some("\"")
        } else if rest.starts_with('\'')
            && (language != "rust" || rest[1..].find('\'').is_some_and(|end| end <= 8))
        {
            Some("'")
        } else if rest.starts_with('`')
            && matches!(language, "javascript" | "typescript" | "markdown")
        {
            Some("`")
        } else {
            None
        };
        if let Some(delimiter) = delimiter {
            if let Some(end) = quoted_end(text, at + delimiter.len(), delimiter) {
                push(&mut out, &text[at..end], "string");
                at = end;
            } else {
                push(&mut out, rest, "string");
                if delimiter.len() > 1 || delimiter == "`" {
                    state.string = Some(delimiter.into());
                }
                break;
            }
            continue;
        }
        let c = rest.chars().next().unwrap();
        let end = if c.is_alphanumeric() || c == '_' {
            let mut end = advance(text, at);
            while end < text.len()
                && text[end..]
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_alphanumeric() || c == '_')
            {
                end = advance(text, end);
            }
            end
        } else {
            advance(text, at)
        };
        let word = &text[at..end];
        let kind = if c.is_numeric() {
            "number"
        } else if keyword(word) {
            "keyword"
        } else if "{}[]():;,.=+-*/<>!&|".contains(c) {
            "punctuation"
        } else {
            "plain"
        };
        push(&mut out, word, kind);
        at = end;
    }
    out
}
fn add_fold(folds: &mut Vec<Fold>, start: usize, end: usize) {
    if end > start && folds.len() < 20_000 {
        folds.push(Fold { start, end });
    }
}
pub fn analyze(path: &str, lines: &[&str]) -> SyntaxResult {
    const MAX_BYTES: usize = 4 * 1024 * 1024;
    let language = language(path);
    let mut state = State::default();
    let mut result = Vec::new();
    let mut folds = Vec::new();
    let mut braces = Vec::new();
    let mut tags: Vec<(String, usize)> = Vec::new();
    let mut indents: Vec<(usize, usize)> = Vec::new();
    let mut previous: Option<(usize, usize)> = None;
    let mut headings: Vec<(usize, usize)> = Vec::new();
    let mut sql = Vec::new();
    let mut bytes = 0usize;
    let mut token_count = 0usize;
    for (index, line) in lines.iter().enumerate() {
        bytes = bytes.saturating_add(line.len());
        if index >= 100_000 || bytes > MAX_BYTES || line.len() > 64 * 1024 || token_count > 100_000
        {
            result.push(vec![Token {
                text: (*line).into(),
                kind: "plain",
            }]);
            continue;
        }
        let number = index + 1;
        let tokens = tokenize(line, language, &mut state);
        token_count += tokens.len();
        for token in &tokens {
            if language == "sql" && token.kind == "keyword" {
                if token.text.eq_ignore_ascii_case("begin")
                    || token.text.eq_ignore_ascii_case("case")
                {
                    sql.push(number);
                } else if token.text.eq_ignore_ascii_case("end") {
                    if let Some(start) = sql.pop() {
                        add_fold(&mut folds, start, number);
                    }
                }
            }
            if token.kind == "punctuation" {
                for c in token.text.chars() {
                    match c {
                        '{' | '[' | '(' => braces.push((c, number)),
                        '}' | ']' | ')' => {
                            let opening = match c {
                                '}' => '{',
                                ']' => '[',
                                _ => '(',
                            };
                            if braces.last().is_some_and(|(c, _)| *c == opening) {
                                let (_, start) = braces.pop().unwrap();
                                add_fold(&mut folds, start, number);
                            }
                        }
                        _ => {}
                    }
                }
            }
            if token.kind == "tag" {
                for fragment in token.text.split_inclusive('>') {
                    let fragment = fragment.trim();
                    if fragment.starts_with("<!") || fragment.starts_with("<?") {
                        continue;
                    }
                    let closing = fragment.starts_with("</");
                    let name = fragment
                        .trim_start_matches('<')
                        .trim_start_matches('/')
                        .split(|c: char| c.is_whitespace() || c == '>' || c == '/')
                        .next()
                        .unwrap_or("")
                        .to_ascii_lowercase();
                    if name.is_empty() {
                        continue;
                    }
                    if closing {
                        if tags.last().is_some_and(|(tag, _)| tag == &name) {
                            let (_, start) = tags.pop().unwrap();
                            add_fold(&mut folds, start, number);
                        }
                    } else if !fragment.ends_with("/>")
                        && !(language == "html"
                            && matches!(
                                name.as_str(),
                                "area"
                                    | "base"
                                    | "br"
                                    | "col"
                                    | "embed"
                                    | "hr"
                                    | "img"
                                    | "input"
                                    | "link"
                                    | "meta"
                                    | "param"
                                    | "source"
                                    | "track"
                                    | "wbr"
                            ))
                    {
                        tags.push((name, number));
                    }
                }
            }
        }
        if matches!(language, "python" | "yaml")
            && !line.trim().is_empty()
            && tokens.iter().any(|token| token.kind != "comment")
        {
            let indent = line
                .chars()
                .take_while(|c| c.is_whitespace())
                .map(|c| if c == '\t' { 4 } else { 1 })
                .sum::<usize>();
            while indents.last().is_some_and(|(level, _)| indent <= *level) {
                let (_, start) = indents.pop().unwrap();
                add_fold(&mut folds, start, number - 1);
            }
            if let Some((level, start)) = previous {
                if indent > level {
                    indents.push((level, start));
                }
            }
            previous = Some((indent, number));
        }
        if language == "markdown" && line.starts_with('#') {
            let level = line.chars().take_while(|c| *c == '#').count();
            if level <= 6 && line.chars().nth(level).is_some_and(char::is_whitespace) {
                while headings.last().is_some_and(|(prior, _)| *prior >= level) {
                    let (_, start) = headings.pop().unwrap();
                    add_fold(&mut folds, start, number - 1);
                }
                headings.push((level, number));
            }
        }
        result.push(tokens);
    }
    for (_, start) in indents.into_iter().chain(headings) {
        add_fold(&mut folds, start, lines.len());
    }
    folds.sort_by_key(|fold| (fold.start, fold.end));
    folds.dedup();
    SyntaxResult {
        language,
        lines: result,
        folds,
    }
}
pub fn tokens(path: &str, text: &str) -> Vec<Token> {
    analyze(path, &text.split_inclusive('\n').collect::<Vec<_>>())
        .lines
        .into_iter()
        .flatten()
        .collect()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preserves_unicode_and_multiline_comments() {
        let text = "class Пример {\n/* {\n} */\n string value = \"}\";\n}\n";
        let analyzed = analyze("file.cs", &text.lines().collect::<Vec<_>>());
        assert!(analyzed.folds.contains(&Fold { start: 1, end: 5 }));
        assert!(!analyzed.folds.contains(&Fold { start: 2, end: 3 }));
        assert_eq!(
            tokens("file.cs", text)
                .iter()
                .map(|token| token.text.as_str())
                .collect::<String>(),
            text
        );
    }
    #[test]
    fn python_indentation_and_triple_strings() {
        let source = [
            "class Thing:",
            "    def method(self):",
            "        value = \"\"\"{",
            "        }\"\"\"",
            "        return value",
            "next_value = 1",
        ];
        let result = analyze("x.py", &source);
        assert!(result.folds.contains(&Fold { start: 1, end: 5 }));
        assert!(result.folds.contains(&Fold { start: 2, end: 5 }));
        assert!(!result.folds.iter().any(|fold| fold.start == 3));
    }
    #[test]
    fn xml_tags_and_common_fallback() {
        let result = analyze(
            "x.csproj",
            &[
                "<Project>",
                "<ItemGroup>",
                "<Thing Value=\"}\" />",
                "</ItemGroup>",
                "</Project>",
            ],
        );
        assert_eq!(result.language, "xml");
        assert!(result.folds.contains(&Fold { start: 1, end: 5 }));
        assert!(result.folds.contains(&Fold { start: 2, end: 4 }));
        assert!(tokens("unknown.extension", "public static Thing")
            .iter()
            .any(|token| token.kind == "keyword"));
    }
    #[test]
    fn detects_supported_languages() {
        for (file, expected) in [
            ("x.rs", "rust"),
            ("x.tsx", "typescript"),
            ("x.js", "javascript"),
            ("x.css", "css"),
            ("x.html", "html"),
            ("x.yml", "yaml"),
            ("x.json", "json"),
            ("x.sql", "sql"),
        ] {
            assert_eq!(analyze(file, &[]).language, expected);
        }
    }
}

use html5ever::tendril::StrTendril;
use html5ever::tokenizer::{BufferQueue, TagKind, Token, TokenSink, TokenSinkResult, Tokenizer};
use std::cell::RefCell;
const LIMIT: usize = 2 * 1024 * 1024;
const CSS_LIMIT: usize = 256 * 1024;
const CSP: &str = "<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; script-src 'none'; style-src 'unsafe-inline'; img-src data:; font-src data:; connect-src 'none'; frame-src 'none'; object-src 'none'; form-action 'none'; base-uri 'none'\">";
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssetKind {
    Image,
    Stylesheet,
    Font,
}
#[derive(Default)]
struct State {
    output: String,
    blocked: Option<String>,
    css: Option<String>,
    overflow: bool,
}
struct Sink<F> {
    state: RefCell<State>,
    load: RefCell<F>,
}
fn escaped(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}
fn style(s: &str) -> String {
    s.split(';')
        .filter_map(|part| {
            let (key, value) = part.split_once(':')?;
            let key = key.trim().to_ascii_lowercase();
            let value = value.trim();
            if !matches!(
                key.as_str(),
                "color"
                    | "background-color"
                    | "font-size"
                    | "font-family"
                    | "font-weight"
                    | "font-style"
                    | "text-align"
                    | "text-decoration"
                    | "line-height"
                    | "white-space"
                    | "padding"
                    | "margin"
                    | "border"
                    | "border-color"
                    | "border-width"
                    | "border-style"
                    | "border-radius"
                    | "width"
                    | "max-width"
                    | "height"
                    | "display"
                    | "gap"
                    | "grid-template-columns"
                    | "flex-direction"
                    | "justify-content"
                    | "align-items"
                    | "opacity"
                    | "position"
                    | "top"
                    | "right"
                    | "bottom"
                    | "left"
                    | "overflow"
                    | "min-height"
                    | "min-width"
                    | "max-height"
                    | "vertical-align"
                    | "box-shadow"
                    | "box-sizing"
                    | "padding-top"
                    | "padding-right"
                    | "padding-bottom"
                    | "padding-left"
                    | "margin-top"
                    | "margin-right"
                    | "margin-bottom"
                    | "margin-left"
            ) || value.len() > 256
                || value.is_empty()
                || !value
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || " #.,%+-_'\"/".contains(c))
            {
                return None;
            }
            Some(format!("{key}:{value}"))
        })
        .collect::<Vec<_>>()
        .join(";")
}
#[cfg(test)]
fn stylesheet(s: &str) -> String {
    stylesheet_with_fonts(s, &mut |_, _| None)
}
pub(crate) fn stylesheet_with_fonts(
    s: &str,
    load: &mut impl FnMut(AssetKind, &str) -> Option<String>,
) -> String {
    if s.len() > CSS_LIMIT {
        return String::new();
    }
    // Validate each rule independently so a blocked declaration does not erase safe styles.
    let mut cleaned = String::new();
    let mut rest = s;
    while let Some((before, after)) = rest.split_once("/*") {
        cleaned.push_str(before);
        cleaned.push(' ');
        let Some((_, next)) = after.split_once("*/") else {
            rest = "";
            break;
        };
        rest = next;
    }
    cleaned.push_str(rest);
    cleaned
        .split('}')
        .filter_map(|rule| {
            let (selector, declarations) = rule.split_once('{')?;
            let selector = selector.trim();
            if selector.eq_ignore_ascii_case("@font-face") && !declarations.contains('{') {
                return font_face(declarations, load);
            }
            if selector.is_empty()
                || selector.len() > 512
                || declarations.contains('{')
                || !selector
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || " .#,:*+>~_-\t\r\n".contains(c))
            {
                return None;
            }
            let declarations = style(declarations);
            (!declarations.is_empty()).then(|| format!("{selector}{{{declarations}}}"))
        })
        .collect()
}
// Rebuild font rules rather than passing arbitrary CSS URL syntax to the browser.
fn font_face(s: &str, load: &mut impl FnMut(AssetKind, &str) -> Option<String>) -> Option<String> {
    let mut family = None;
    let mut source = None;
    let mut extra = Vec::new();
    let mut parentheses = 0usize;
    for declaration in s.split(|character| {
        match character {
            '(' => parentheses = parentheses.saturating_add(1),
            ')' => parentheses = parentheses.saturating_sub(1),
            _ => {}
        }
        character == ';' && parentheses == 0
    }) {
        let Some((key, value)) = declaration.split_once(':') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim();
        match key.as_str() {
            "font-family" => {
                let value = value.trim_matches(['\'', '"']);
                if !value.is_empty()
                    && value.len() <= 128
                    && value
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || " _-".contains(c))
                {
                    family = Some(value.to_owned());
                }
            }
            "src" => {
                if !value.starts_with("url(") {
                    continue;
                }
                let Some((path, suffix)) = value[4..].split_once(')') else {
                    continue;
                };
                if !matches!(
                    suffix.trim(),
                    "" | "format('woff')"
                        | "format(\"woff\")"
                        | "format('woff2')"
                        | "format(\"woff2\")"
                        | "format('truetype')"
                        | "format(\"truetype\")"
                        | "format('opentype')"
                        | "format(\"opentype\")"
                ) {
                    continue;
                }
                let path = path.trim().trim_matches(['\'', '"']);
                let data = if font_data(path) {
                    Some(path.to_owned())
                } else if local(path) {
                    load(AssetKind::Font, path).filter(|value| font_data(value))
                } else {
                    None
                };
                if data.is_some() {
                    source = data;
                }
            }
            "font-weight" | "font-style" | "font-display" => {
                if value.len() <= 32 && value.chars().all(|c| c.is_ascii_alphanumeric() || c == ' ')
                {
                    extra.push(format!("{key}:{value}"));
                }
            }
            _ => {}
        }
    }
    Some(format!(
        "@font-face{{font-family:'{}';src:url('{}');{}}}",
        family?,
        source?,
        extra.join(";")
    ))
}
fn font_data(s: &str) -> bool {
    use base64::Engine;
    if s.len() > 768 * 1024 {
        return false;
    }
    let Some((header, data)) = s.split_once(',') else {
        return false;
    };
    let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(data) else {
        return false;
    };
    match header {
        "data:font/woff;base64" => bytes.starts_with(b"wOFF"),
        "data:font/woff2;base64" => bytes.starts_with(b"wOF2"),
        "data:font/ttf;base64" => bytes.starts_with(b"\x00\x01\x00\x00"),
        "data:font/otf;base64" => bytes.starts_with(b"OTTO"),
        _ => false,
    }
}
fn local(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 4096
        && !s.starts_with(['/', '\\', '#'])
        && !s.contains([':', '\0', '\r', '\n'])
}
fn image(s: &str) -> bool {
    use base64::Engine;
    if s.len() > 4 * 1024 * 1024 {
        return false;
    }
    let Some((header, data)) = s.split_once(',') else {
        return false;
    };
    let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(data) else {
        return false;
    };
    match header {
        "data:image/png;base64" => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        "data:image/jpeg;base64" => bytes.starts_with(b"\xff\xd8\xff"),
        "data:image/gif;base64" => bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a"),
        "data:image/webp;base64" => bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP"),
        _ => false,
    }
}
fn allowed(s: &str) -> bool {
    matches!(
        s,
        "div"
            | "span"
            | "p"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "section"
            | "article"
            | "header"
            | "footer"
            | "main"
            | "aside"
            | "nav"
            | "table"
            | "thead"
            | "tbody"
            | "tfoot"
            | "tr"
            | "td"
            | "th"
            | "caption"
            | "colgroup"
            | "col"
            | "ul"
            | "ol"
            | "li"
            | "dl"
            | "dt"
            | "dd"
            | "pre"
            | "code"
            | "blockquote"
            | "strong"
            | "em"
            | "b"
            | "i"
            | "u"
            | "s"
            | "small"
            | "sup"
            | "sub"
            | "br"
            | "hr"
            | "a"
            | "figure"
            | "figcaption"
    )
}
impl<F: FnMut(AssetKind, &str) -> Option<String>> TokenSink for Sink<F> {
    type Handle = ();
    fn process_token(&self, token: Token, _line: u64) -> TokenSinkResult<()> {
        let mut s = self.state.borrow_mut();
        if s.output.len() > LIMIT * 4 {
            s.overflow = true;
            return TokenSinkResult::Continue;
        }
        match token {
            Token::TagToken(tag) => {
                let name = tag.name.as_ref();
                if let Some(blocked) = s.blocked.as_deref() {
                    if tag.kind == TagKind::EndTag && name == blocked {
                        s.blocked = None;
                        if let Some(css) = s.css.take() {
                            let css = stylesheet_with_fonts(&css, &mut *self.load.borrow_mut());
                            if !css.is_empty() {
                                s.output.push_str(&format!("<style>{css}</style>"));
                            }
                        }
                    }
                    return TokenSinkResult::Continue;
                }
                if tag.kind == TagKind::StartTag
                    && matches!(
                        name,
                        "script"
                            | "style"
                            | "iframe"
                            | "object"
                            | "embed"
                            | "template"
                            | "svg"
                            | "math"
                            | "noscript"
                            | "textarea"
                            | "title"
                            | "xmp"
                            | "plaintext"
                    )
                {
                    s.blocked = Some(name.into());
                    if name == "style" {
                        s.css = Some(String::new());
                    }
                    return if matches!(name, "script" | "style" | "xmp" | "iframe" | "noscript") {
                        TokenSinkResult::RawData(if name == "script" {
                            html5ever::tokenizer::states::RawKind::ScriptData
                        } else {
                            html5ever::tokenizer::states::RawKind::Rawtext
                        })
                    } else {
                        TokenSinkResult::Continue
                    };
                }
                if tag.kind == TagKind::StartTag && matches!(name, "img" | "link") {
                    let attr = |key: &str| {
                        tag.attrs
                            .iter()
                            .find(|a| {
                                a.name.ns.is_empty() && AsRef::<str>::as_ref(&a.name.local) == key
                            })
                            .map(|a| a.value.as_ref())
                    };
                    if name == "img" {
                        if let Some(path) = attr("src").filter(|v| local(v)) {
                            if let Some(data) = (self.load.borrow_mut())(AssetKind::Image, path)
                                .filter(|v| image(v))
                            {
                                s.output.push_str(&format!(
                                    "<img src=\"{}\" alt=\"{}\">",
                                    escaped(&data),
                                    escaped(attr("alt").filter(|v| v.len() <= 512).unwrap_or(""))
                                ));
                            }
                        }
                    } else if attr("rel").is_some_and(|v| v.eq_ignore_ascii_case("stylesheet")) {
                        if let Some(path) = attr("href").filter(|v| local(v)) {
                            let loaded = (self.load.borrow_mut())(AssetKind::Stylesheet, path);
                            if let Some(css) = loaded {
                                let css = stylesheet_with_fonts(&css, &mut *self.load.borrow_mut());
                                if !css.is_empty() {
                                    s.output.push_str(&format!("<style>{css}</style>"));
                                }
                            }
                        }
                    }
                    return TokenSinkResult::Continue;
                }
                if !allowed(name) {
                    return TokenSinkResult::Continue;
                }
                if tag.kind == TagKind::EndTag {
                    if !matches!(name, "br" | "hr" | "col") {
                        s.output.push_str(&format!("</{name}>"));
                    }
                } else {
                    s.output.push_str(&format!("<{name}"));
                    for a in tag.attrs {
                        if !a.name.ns.is_empty() {
                            continue;
                        }
                        let key = a.name.local.as_ref();
                        let value = a.value.as_ref();
                        let value = match key {
                            "style" => style(value),
                            "class" | "id"
                                if value.len() <= 512
                                    && value.chars().all(|c| {
                                        c.is_ascii_alphanumeric()
                                            || c == '-'
                                            || c == '_'
                                            || (key == "class" && c == ' ')
                                    }) =>
                            {
                                value.into()
                            }
                            "title" | "lang" | "dir" | "colspan" | "rowspan"
                                if value.len() <= 512 =>
                            {
                                value.into()
                            }
                            _ => continue,
                        };
                        if !value.is_empty() {
                            s.output
                                .push_str(&format!(" {key}=\"{}\"", escaped(&value)));
                        }
                    }
                    s.output.push('>');
                }
            }
            Token::CharacterTokens(text) => {
                if let Some(css) = s.css.as_mut() {
                    if css.len() + text.len() <= CSS_LIMIT {
                        css.push_str(&text);
                    } else {
                        s.overflow = true;
                    }
                } else if s.blocked.is_none() {
                    s.output.push_str(&escaped(&text));
                }
            }
            _ => {}
        }
        TokenSinkResult::Continue
    }
}
/// Static HTML only. File loading is delegated to a separately root-validated Rust loader.
pub fn sanitize_with_assets(
    source: &str,
    load: impl FnMut(AssetKind, &str) -> Option<String>,
) -> Result<String, String> {
    if source.len() > LIMIT {
        return Err("HTML exceeds the 2 MB preview limit.".into());
    }
    let queue = BufferQueue::default();
    queue.push_back(StrTendril::from(source));
    let tokenizer = Tokenizer::new(
        Sink {
            state: RefCell::new(State::default()),
            load: RefCell::new(load),
        },
        Default::default(),
    );
    let _ = tokenizer.feed(&queue);
    tokenizer.end();
    let state = tokenizer.sink.state.borrow();
    if state.overflow {
        return Err("Sanitized HTML exceeds the preview size limit.".into());
    }
    Ok(format!(
        "<!doctype html><html><head>{CSP}<meta charset=\"utf-8\"></head><body>{}</body></html>",
        state.output
    ))
}
pub fn sanitize(source: &str) -> Result<String, String> {
    sanitize_with_assets(source, |_, _| None)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn formatting() {
        let s = sanitize("<h1 style='color:red'>Hi</h1><table><tr><td>A &amp; B</td></tr></table>")
            .unwrap();
        assert!(s.contains("color:red"));
        assert!(s.contains("A &amp; B"));
        assert!(s.find("Content-Security-Policy").unwrap() < s.find("<h1").unwrap());
    }
    #[test]
    fn executable_content() {
        let s=sanitize("<script>secret</script><svg><script>evil()</script></svg><a href='javascript:evil()' onclick='evil()'>Link</a><meta http-equiv='refresh'><img src='https://bad'>").unwrap();
        assert!(!s.contains("secret"));
        assert!(!s.contains("evil()"));
        assert!(!s.contains("https://bad"));
        assert!(s.contains("<a>Link</a>"));
    }
    #[test]
    fn local_assets() {
        let s=sanitize_with_assets("<style>.card{color:red}</style><link rel='stylesheet' href='site.css'><img src='pic.png'><h1 class='card' id='title'>Hi</h1>",|kind,path|match(kind,path){(AssetKind::Stylesheet,"site.css")=>Some("h1{font-size:24px}".into()),(AssetKind::Image,"pic.png")=>Some("data:image/png;base64,iVBORw0KGgo=".into()),_=>None}).unwrap();
        assert!(s.contains(".card{color:red}"));
        assert!(s.contains("h1{font-size:24px}"));
        assert!(s.contains("class=\"card\" id=\"title\""));
        assert!(s.contains("data:image/png;base64,"));
        assert!(s.contains("img-src data:"));
    }
    #[test]
    fn invalid_assets_and_css() {
        let s=sanitize_with_assets("<style>@import 'evil';</style><img src='https://evil'><img src='x'><link rel='stylesheet' href='x.css'>",|kind,path|{assert!(!path.contains(':'));Some(match kind{AssetKind::Image=>"data:image/svg+xml;base64,AAAA",AssetKind::Stylesheet=>"p{color:r\\65 d}",AssetKind::Font=>"invalid"}.into())}).unwrap();
        assert!(!s.contains("<img"));
        assert!(!s.contains("<style>"));
        assert!(!s.contains("evil"));
        assert_eq!(
            stylesheet("/* Local */ p{background-color:url(x);color:red}"),
            "p{color:red}"
        );
    }
    #[test]
    fn bounds_and_entities() {
        assert!(sanitize(&"x".repeat(LIMIT + 1)).is_err());
        assert!(sanitize("&lt;script&gt;literal&lt;/script&gt;")
            .unwrap()
            .contains("&lt;script&gt;"));
    }
    #[test]
    fn local_fonts_are_embedded_without_network_access() {
        let html = sanitize_with_assets("<style>@font-face{font-family:'Example';src:url('fonts/example.woff2') format('woff2');font-weight:400}p{font-family:Example}</style>", |kind, path| {
            assert_eq!(kind, AssetKind::Font);
            assert_eq!(path, "fonts/example.woff2");
            Some("data:font/woff2;base64,d09GMg==".into())
        }).unwrap();
        assert!(html.contains("font-src data:"));
        assert!(html.contains("src:url('data:font/woff2;base64,d09GMg==')"));
        assert!(html.contains("script-src 'none'"));
        assert!(html.contains("connect-src 'none'"));
        // Re-sanitizing an external stylesheet preserves only verified embedded fonts.
        assert!(stylesheet(
            &html[html.find("@font-face").unwrap()..html.find("</style>").unwrap()]
        )
        .contains("data:font/woff2"));
    }
    #[test]
    fn fonts_reject_external_urls_invalid_payloads_and_css_injection() {
        for source in [
            "https://example.invalid/a.woff2",
            "//example.invalid/a.woff2",
            "data:text/html;base64,d09GMg==",
            "a.woff2') format('woff2');color:red;src:url('https://bad",
        ] {
            let css = format!("@font-face{{font-family:Example;src:url('{source}')}}");
            assert!(stylesheet_with_fonts(&css, &mut |_, _| Some(
                "data:font/woff2;base64,YmFk".into()
            ))
            .is_empty());
        }
    }
}

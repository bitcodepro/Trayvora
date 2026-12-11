use crate::{collaboration::Next, AppState};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs::File,
    io::{self, Read, Write},
    path::Path,
};

const FILE: &str = "key-phrases.json";
const MAX_BYTES: u64 = 128 * 1024;
const MAX_PHRASES: usize = 50;
const MAX_PHRASE_CHARS: usize = 120;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct Options {
    enabled: bool,
    /// Also catch built-in variations: other word forms, "потом/затем/then …", "→ Claude", "#codex".
    built_in: bool,
    forward_to_codex: Vec<String>,
    forward_to_claude: Vec<String>,
    discuss_with_codex: Vec<String>,
    discuss_with_claude: Vec<String>,
}

impl Default for Options {
    fn default() -> Self {
        fn list(phrases: &[&str]) -> Vec<String> {
            phrases.iter().map(|phrase| (*phrase).to_owned()).collect()
        }
        // Enabled by default with the examples the C# version shows (RelayPhrases.Examples). The built-in
        // variations stay off until chosen: their generic verbs ("work with Claude", "send … to Claude API")
        // also match ordinary requests, which would silently reroute the message and cut text out of it.
        Self {
            enabled: true,
            built_in: false,
            forward_to_codex: list(&[
                "передай ответ Кодексу",
                "then send it to Codex",
                "#codex",
                "forward to Codex",
                "передай Кодексу",
                "перешли Кодексу",
                "перешли відповідь Кодексу",
            ]),
            forward_to_claude: list(&[
                "перешли Клоду",
                "потом отправь Claude",
                "перешли відповідь Клоду",
                "forward to Claude",
                "→ Claude",
                "передай Клоду",
            ]),
            discuss_with_codex: list(&[
                "обсуди с Кодексом",
                "согласуй с Кодексом",
                "consult Codex",
                "discuss with Codex",
                "обговори з Кодексом",
            ]),
            discuss_with_claude: list(&[
                "обсуди с Клодом",
                "посоветуйся с Клодом",
                "обговори з Клодом",
                "discuss with Claude",
            ]),
        }
    }
}

fn normalize(phrases: &mut Vec<String>) -> Result<(), String> {
    let mut seen = HashSet::new();
    let mut saved = Vec::new();
    for phrase in phrases.iter() {
        let phrase = phrase.split_whitespace().collect::<Vec<_>>().join(" ");
        if phrase.is_empty() || !seen.insert(phrase.to_lowercase()) {
            continue;
        }
        if saved.len() >= MAX_PHRASES || phrase.chars().count() > MAX_PHRASE_CHARS {
            return Err(
                "Use up to 50 phrases per list and up to 120 characters per phrase.".into(),
            );
        }
        saved.push(phrase);
    }
    *phrases = saved;
    Ok(())
}

impl Options {
    fn normalized(mut self) -> Result<Self, String> {
        normalize(&mut self.forward_to_codex)?;
        normalize(&mut self.forward_to_claude)?;
        normalize(&mut self.discuss_with_codex)?;
        normalize(&mut self.discuss_with_claude)?;
        Ok(self)
    }

    /// The routing a message asks for and, for a relay, the text without the phrase (C# RelayPhrases).
    /// A discussion phrase wins over a relay phrase; both must name the other agent.
    fn detect(&self, recipient: &str, text: &str) -> Option<(Next, Option<String>)> {
        if !self.enabled || text.len() > 256 * 1024 {
            return None;
        }
        let other = match recipient {
            "codex" => Agent::Claude,
            "claude" => Agent::Codex,
            _ => return None,
        };
        let text = text.trim();
        let segments = prose_segments(text);
        let own = |codex: &[String], claude: &[String]| {
            let patterns = codex
                .iter()
                .map(|phrase| (Agent::Codex, phrase))
                .chain(claude.iter().map(|phrase| (Agent::Claude, phrase)))
                .map(|(agent, phrase)| (agent, user_pattern(phrase)))
                .collect::<Vec<_>>();
            earliest(text, &segments, &patterns, Start::NotAlphanumeric)
        };
        let discussion = own(&self.discuss_with_codex, &self.discuss_with_claude).or_else(|| {
            self.built_in
                .then(|| earliest(text, &segments, &[(Agent::Any, discuss())], Start::NotLetter))
                .flatten()
        });
        if discussion.is_some_and(|found| found.agent == other) {
            return Some((Next::Discuss, None));
        }
        let relay = own(&self.forward_to_codex, &self.forward_to_claude).or_else(|| {
            if !self.built_in {
                return None;
            }
            earliest(text, &segments, &[(Agent::Any, spoken())], Start::Separator)
                .or_else(|| earliest(text, &segments, &[(Agent::Any, symbol())], Start::Anywhere))
        })?;
        if relay.agent != other {
            return None;
        }
        let separators = [' ', ',', ';', ':', '—', '-', '–'];
        let before = text[..relay.start].trim_end_matches(separators);
        let after = text[relay.end..].trim_start_matches(|ch| {
            separators.contains(&ch) || matches!(ch, '.' | '!' | '?' | '…')
        });
        let rest = match (before.is_empty(), after.is_empty()) {
            (true, _) => after.to_owned(),
            (_, true) => before.to_owned(),
            _ => format!("{before} {after}"),
        };
        (!rest.trim().is_empty()).then(|| (Next::Relay, Some(rest)))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Agent {
    Codex,
    Claude,
    /// The name in the matched text decides.
    Any,
}

struct Found {
    start: usize,
    end: usize,
    agent: Agent,
}

/// A tiny backtracking matcher over lower-cased characters. Rust's regex crate is not a dependency
/// and has no look-behind, so the C# patterns are expressed directly.
enum P {
    Word(Vec<char>),
    /// One or more whitespace characters.
    Ws,
    /// Zero or more whitespace characters.
    WsOpt,
    Opt(Box<P>),
    Seq(Vec<P>),
    Alt(Vec<P>),
    /// The next character is not a letter (or, when `digits`, not a letter or digit).
    End { digits: bool },
    /// Trailing sentence punctuation: [.!?…]*
    Trailing,
}

fn lower(ch: char) -> char {
    ch.to_lowercase().next().unwrap_or(ch)
}

/// A literal phrase; spaces match any run of whitespace.
fn lit(phrase: &str) -> P {
    let mut parts = Vec::new();
    for (index, word) in phrase.split_whitespace().enumerate() {
        if index > 0 {
            parts.push(P::Ws);
        }
        parts.push(P::Word(word.chars().map(lower).collect()));
    }
    P::Seq(parts)
}

fn any(phrases: &[&str]) -> P {
    P::Alt(phrases.iter().map(|phrase| lit(phrase)).collect())
}

fn opt(pattern: P) -> P {
    P::Opt(Box::new(pattern))
}

fn matches(pattern: &P, text: &[char], at: usize, next: &mut dyn FnMut(usize) -> bool) -> bool {
    match pattern {
        P::Word(word) => {
            text.get(at..at + word.len()).is_some_and(|part| part == word.as_slice())
                && next(at + word.len())
        }
        P::Ws | P::WsOpt => {
            let mut end = at;
            while text.get(end).is_some_and(|ch| ch.is_whitespace()) {
                end += 1;
            }
            let least = if matches!(pattern, P::Ws) { at + 1 } else { at };
            (least..=end).rev().any(|position| next(position))
        }
        P::Opt(inner) => matches(inner, text, at, next) || next(at),
        P::Seq(parts) => sequence(parts, text, at, next),
        P::Alt(options) => options.iter().any(|option| matches(option, text, at, next)),
        P::End { digits } => {
            let blocked = text
                .get(at)
                .is_some_and(|ch| ch.is_alphabetic() || (*digits && ch.is_numeric()));
            !blocked && next(at)
        }
        P::Trailing => {
            let mut end = at;
            while text
                .get(end)
                .is_some_and(|ch| matches!(ch, '.' | '!' | '?' | '…'))
            {
                end += 1;
            }
            next(end)
        }
    }
}

fn sequence(parts: &[P], text: &[char], at: usize, next: &mut dyn FnMut(usize) -> bool) -> bool {
    match parts.split_first() {
        None => next(at),
        Some((first, rest)) => {
            matches(first, text, at, &mut |position| sequence(rest, text, position, next))
        }
    }
}

const NAMES: &[&str] = &[
    "claude", "клодом", "клоду", "клода", "клод", "codex", "кодексом", "кодексу", "кодекса",
    "кодекс",
];

fn connector() -> P {
    opt(P::Seq(vec![
        opt(P::Seq(vec![lit("а"), P::Ws])),
        any(&[
            "потом",
            "затем",
            "после этого",
            "и",
            "і",
            "й",
            "потім",
            "після цього",
            "та",
            "then",
            "and then",
            "and",
            "afterwards",
        ]),
        P::Ws,
    ]))
}

/// "[connector] verb [object] [to] NAME" (C# RelayPhrases.Spoken).
fn spoken() -> P {
    P::Seq(vec![
        connector(),
        any(&[
            "перешли", "перешлите", "переслать", "передай", "передайте", "передать", "отправь",
            "отправьте", "отправить", "скинь", "скиньте", "покажи", "покажите", "надішли",
            "надішлить", "переправ", "forward", "send", "pass", "show", "give", "relay", "tell",
        ]),
        opt(P::Seq(vec![
            P::Ws,
            opt(P::Seq(vec![
                any(&[
                    "свой", "свою", "твой", "этот", "это", "его", "её", "ее", "свій", "it", "this",
                    "that", "the", "your",
                ]),
                P::Ws,
            ])),
            any(&[
                "ответ",
                "результат",
                "это",
                "его",
                "відповідь",
                "answer",
                "reply",
                "result",
                "response",
                "it",
                "this",
                "that",
            ]),
        ])),
        opt(P::Seq(vec![P::Ws, lit("on")])),
        opt(P::Seq(vec![P::Ws, any(&["to", "для", "на"])])),
        P::Ws,
        any(NAMES),
        P::End { digits: true },
        P::Trailing,
    ])
}

/// Short written forms: "→ Claude", "-> Codex", ">> Claude", "#claude".
fn symbol() -> P {
    P::Seq(vec![
        any(&["→", "->", ">>", "#"]),
        P::WsOpt,
        any(NAMES),
        P::End { digits: true },
        P::Trailing,
    ])
}

/// "verb [object] with NAME" anywhere in the message (C# RelayPhrases.Discuss).
fn discuss() -> P {
    P::Seq(vec![
        P::Alt(vec![
            P::Seq(vec![
                any(&[
                    "обсуди",
                    "обсудите",
                    "обсудить",
                    "обговори",
                    "обговорите",
                    "обговорити",
                    "согласуй",
                    "согласуйте",
                    "согласовать",
                    "узгодь",
                    "узгодьте",
                    "посоветуйся",
                    "посоветуйтесь",
                    "посовещайся",
                    "порадься",
                    "порадьтеся",
                    "подумай",
                    "подумайте",
                    "поразмышляй",
                    "discuss",
                    "talk",
                    "work",
                    "figure",
                    "agree",
                    "brainstorm",
                    "check",
                ]),
                opt(P::Seq(vec![
                    P::Ws,
                    any(&[
                        "это",
                        "его",
                        "решение",
                        "план",
                        "задачу",
                        "вариант",
                        "варианты",
                        "подход",
                        "це",
                        "рішення",
                        "it",
                        "this",
                        "that",
                        "the plan",
                        "the solution",
                        "out",
                        "over",
                        "it out",
                        "it over",
                        "this out",
                        "things out",
                    ]),
                ])),
                P::Ws,
                any(&["с", "со", "з", "із", "with", "together with"]),
            ]),
            lit("consult"),
            P::Seq(vec![
                lit("ask for"),
                opt(P::Seq(vec![P::Ws, lit("a")])),
                P::Ws,
                any(&["second opinion", "review"]),
                P::Ws,
                lit("from"),
            ]),
        ]),
        P::Ws,
        any(NAMES),
        P::End { digits: false },
    ])
}

/// A phrase from Settings, found anywhere as whole words; a joining word before it goes with it.
fn user_pattern(phrase: &str) -> P {
    P::Seq(vec![
        connector(),
        lit(phrase),
        P::End { digits: true },
        P::Trailing,
    ])
}

#[derive(Clone, Copy)]
enum Start {
    /// Start of text or one of [\s,.;:!?…—–-], which is part of the match (C# "(?:^|[…])").
    Separator,
    /// Not preceded by a letter or digit.
    NotAlphanumeric,
    /// Not preceded by a letter.
    NotLetter,
    Anywhere,
}

/// The earliest match in the prose of `text` (quoted text and code never count).
fn earliest(text: &str, segments: &[&str], patterns: &[(Agent, P)], start: Start) -> Option<Found> {
    let base = text.as_ptr() as usize;
    let mut best: Option<Found> = None;
    for segment in segments {
        let offset = segment.as_ptr() as usize - base;
        let positions = segment.char_indices().map(|(index, _)| index).chain([segment.len()]).collect::<Vec<_>>();
        let chars = segment.chars().map(lower).collect::<Vec<_>>();
        for at in 0..chars.len() {
            if best.as_ref().is_some_and(|found| found.start <= offset + positions[at]) {
                break;
            }
            let previous = at.checked_sub(1).map(|index| chars[index]);
            let allowed = match start {
                Start::Separator => previous.is_none_or(|ch| {
                    ch.is_whitespace() || ",.;:!?…—–-".contains(ch)
                }),
                Start::NotAlphanumeric => previous.is_none_or(|ch| !ch.is_alphanumeric()),
                Start::NotLetter => previous.is_none_or(|ch| !ch.is_alphabetic()),
                Start::Anywhere => true,
            };
            if !allowed {
                continue;
            }
            for (agent, pattern) in patterns {
                let mut end = None;
                if matches(pattern, &chars, at, &mut |position| {
                    end = Some(position);
                    true
                }) {
                    let end = end.expect("matched end");
                    let from = match start {
                        Start::Separator if at > 0 => at - 1,
                        _ => at,
                    };
                    let agent = match agent {
                        Agent::Any => name_in(&chars[at..end]),
                        known => Some(*known),
                    };
                    if let Some(agent) = agent {
                        best = Some(Found {
                            start: offset + positions[from],
                            end: offset + positions[end],
                            agent,
                        });
                        break;
                    }
                }
            }
        }
    }
    best
}

/// The agent named in a built-in match (the last name in it).
fn name_in(chars: &[char]) -> Option<Agent> {
    let text = chars.iter().collect::<String>();
    text.split(|ch: char| !ch.is_alphanumeric())
        .filter_map(|word| {
            if word == "claude" || word.starts_with("клод") {
                Some(Agent::Claude)
            } else if word == "codex" || word.starts_with("кодекс") {
                Some(Agent::Codex)
            } else {
                None
            }
        })
        .last()
}

fn prose_segments(text: &str) -> Vec<&str> {
    let mut segments = Vec::new();
    let mut fence = None;
    let mut quoted_until = None;
    for line in text.lines() {
        let start = line.trim_start();
        if let Some(marker) = start
            .get(..3)
            .filter(|prefix| matches!(*prefix, "```" | "~~~"))
        {
            if fence == Some(marker) {
                fence = None;
            } else if fence.is_none() {
                fence = Some(marker);
            }
            continue;
        }
        if fence.is_some() || start.starts_with('>') {
            continue;
        }
        let mut begin = 0;
        let mut previous = None::<char>;
        let mut characters = line.char_indices().peekable();
        while let Some((index, ch)) = characters.next() {
            let mut width = ch.len_utf8();
            if ch == '`' {
                while characters.peek().is_some_and(|(_, next)| *next == '`') {
                    characters.next();
                    width += 1;
                }
            }
            if let Some(end) = quoted_until {
                if (ch, width) == end {
                    quoted_until = None;
                    begin = index + width;
                }
            } else {
                quoted_until = match ch {
                    '"' | '`' => Some((ch, width)),
                    '\'' if previous.is_none_or(|value| !value.is_alphanumeric()) => {
                        Some((ch, width))
                    }
                    '«' => Some(('»', '»'.len_utf8())),
                    '“' => Some(('”', '”'.len_utf8())),
                    _ => None,
                };
                if quoted_until.is_some() {
                    segments.push(&line[begin..index]);
                }
            }
            previous = Some(ch);
        }
        if quoted_until.is_none() {
            segments.push(&line[begin..]);
        }
    }
    segments
}

fn load(root: &Path) -> Result<Options, String> {
    let file = match File::open(root.join(FILE)) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Options::default()),
        Err(error) => return Err(error.to_string()),
    };
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err("The routing phrase settings are too large.".into());
    }
    serde_json::from_slice::<Options>(&bytes)
        .map_err(|error| error.to_string())?
        .normalized()
}

pub(crate) fn detect(root: &Path, recipient: &str, text: &str) -> Option<(Next, Option<String>)> {
    load(root).ok()?.detect(recipient, text)
}

/// Applies a routing phrase when no explicit routing was chosen. For a relay the phrase is removed
/// from the text that is sent; the typed text is returned too so the composer draft is cleared.
pub(crate) fn apply(
    root: &Path,
    recipient: &str,
    delivery: crate::collaboration::Delivery,
    text: &str,
) -> (crate::collaboration::Delivery, String, Option<String>) {
    let mut stripped = None;
    let delivery = delivery.with_phrase(|| {
        let (next, rest) = detect(root, recipient, text)?;
        stripped = rest;
        Some(next)
    });
    match stripped {
        Some(rest) => (delivery, rest, Some(text.trim().to_owned())),
        None => (delivery, text.trim().to_owned(), None),
    }
}

#[tauri::command]
pub(crate) fn get_key_phrases(engine: AppState<'_>) -> Result<Options, String> {
    load(&engine.data_root)
}

#[tauri::command]
pub(crate) fn save_key_phrases(
    window: tauri::WebviewWindow,
    engine: AppState<'_>,
    options: Options,
) -> Result<Options, String> {
    if window.label() != "main" {
        return Err("Edit routing phrases in the main window's settings.".into());
    }
    save(&engine.data_root, options)
}

/// Imports Trayvora Classic phrase lists. Each Classic phrase names the agent it targets, so it goes to
/// that agent's list. A list the Classic file did not set keeps the current phrases. Routing turns on,
/// as Classic always applied its phrases. Returns warnings for phrases that could not be placed.
pub(crate) fn import_legacy(
    root: &Path,
    forward: Option<Vec<String>>,
    discuss: Option<Vec<String>>,
) -> Result<Vec<String>, String> {
    fn target(phrase: &str) -> Option<&'static str> {
        let lower = phrase.to_lowercase();
        let codex = ["codex", "кодекс"].iter().any(|name| lower.contains(name));
        let claude = ["claude", "клод"].iter().any(|name| lower.contains(name));
        match (codex, claude) {
            (true, false) => Some("codex"),
            (false, true) => Some("claude"),
            _ => None,
        }
    }
    fn split(
        phrases: Vec<String>,
        list: &str,
        warnings: &mut Vec<String>,
    ) -> (Vec<String>, Vec<String>) {
        let (mut codex, mut claude) = (Vec::new(), Vec::new());
        let mut skipped = 0;
        for phrase in phrases {
            let phrase = phrase.split_whitespace().collect::<Vec<_>>().join(" ");
            let bucket = match target(&phrase) {
                Some("codex") => &mut codex,
                Some(_) => &mut claude,
                None => {
                    skipped += 1;
                    continue;
                }
            };
            if phrase.chars().count() > MAX_PHRASE_CHARS
                || bucket.len() >= MAX_PHRASES
                || bucket.iter().any(|known: &String| known.eq_ignore_ascii_case(&phrase))
            {
                skipped += 1;
                continue;
            }
            bucket.push(phrase);
        }
        if skipped > 0 {
            warnings.push(format!(
                "key-phrases.json: {skipped} {list} phrase(s) were skipped because they name no single agent, repeat, are longer than 120 characters or exceed 50 per agent."
            ));
        }
        (codex, claude)
    }
    // A damaged current file stops the import instead of being replaced by defaults.
    let mut options = load(root).map_err(|error| format!("Could not read the current routing phrases: {error}"))?;
    let mut warnings = Vec::new();
    if let Some(forward) = forward {
        (options.forward_to_codex, options.forward_to_claude) =
            split(forward, "forwarding", &mut warnings);
    }
    if let Some(discuss) = discuss {
        (options.discuss_with_codex, options.discuss_with_claude) =
            split(discuss, "discussion", &mut warnings);
    }
    options.enabled = true;
    save(root, options)?;
    Ok(warnings)
}

fn save(root: &Path, options: Options) -> Result<Options, String> {
    let options = options.normalized()?;
    let bytes = serde_json::to_vec(&options).map_err(|error| error.to_string())?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err("The routing phrase settings are too large.".into());
    }
    let mut staged = tempfile::NamedTempFile::new_in(root).map_err(|error| error.to_string())?;
    staged
        .write_all(&bytes)
        .map_err(|error| error.to_string())?;
    staged
        .persist(root.join(FILE))
        .map_err(|error| error.to_string())?;
    Ok(options)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_built_in() -> Options {
        Options {
            built_in: true,
            ..Options::default()
        }
    }

    #[test]
    fn defaults_leave_ordinary_requests_alone() {
        // Only the listed phrases apply until the built-in variations are chosen.
        let options = Options::default();
        for text in [
            "Make the plugin work with Claude Desktop",
            "Write a helper that will send the answer to Claude API",
            "Check with Codex whether the build passes",
        ] {
            assert_eq!(relay(&options, text), None, "{text}");
            assert_eq!(discussion(&options, text), None, "{text}");
        }
        assert_eq!(
            relay(&options, "Проверь сборку. Перешли Клоду"),
            Some(("Claude", "Проверь сборку.".to_owned()))
        );
        assert_eq!(discussion(&options, "обсуди с Кодексом план"), Some("Codex"));
    }

    /// The relay target and remaining text, as the C# tests express them.
    fn relay(options: &Options, text: &str) -> Option<(&'static str, String)> {
        for (recipient, target) in [("claude", "Codex"), ("codex", "Claude")] {
            if let Some((Next::Relay, Some(rest))) = options.detect(recipient, text) {
                return Some((target, rest));
            }
        }
        None
    }

    fn discussion(options: &Options, text: &str) -> Option<&'static str> {
        [("claude", "Codex"), ("codex", "Claude")]
            .into_iter()
            .find(|(recipient, _)| matches!(options.detect(recipient, text), Some((Next::Discuss, _))))
            .map(|(_, partner)| partner)
    }

    #[test]
    fn phrases_anywhere_name_the_agent_to_pass_the_reply_to() {
        let options = with_built_in();
        for (text, target, rest) in [
            ("Проверь сборку. Перешли Клоду", "Claude", "Проверь сборку."),
            ("проверь пожалуйста сборку перешли клоду", "Claude", "проверь пожалуйста сборку"),
            ("Сделай план, потом отправь ответ Кодексу.", "Codex", "Сделай план"),
            ("Сделай план и передай результат Claude", "Claude", "Сделай план"),
            ("Скажи, что думаешь, покажи Кодексу", "Codex", "Скажи, что думаешь"),
            ("Оцени код, а потом перешли свой ответ Клоду!", "Claude", "Оцени код"),
            ("Підготуй план, перешли відповідь Клоду", "Claude", "Підготуй план"),
            ("Перевір код і надішли Кодексу", "Codex", "Перевір код"),
            ("review this, then send it to Codex", "Codex", "review this"),
            ("Check the plan and forward to Claude!", "Claude", "Check the plan"),
            ("What do you think? Pass your answer on to Codex.", "Codex", "What do you think?"),
            ("Draft the release notes, tell Claude", "Claude", "Draft the release notes"),
            ("Draft the release notes → Claude", "Claude", "Draft the release notes"),
            ("Draft the release notes -> Codex", "Codex", "Draft the release notes"),
            ("Draft the release notes #codex", "Codex", "Draft the release notes"),
            ("Перешли Клоду, что ты думаешь о плане", "Claude", "что ты думаешь о плане"),
            (
                "Проверь сборку и передай ответ Кодексу, потом опиши риски",
                "Codex",
                "Проверь сборку потом опиши риски",
            ),
            ("Оцени код → Claude и коротко", "Claude", "Оцени код и коротко"),
            (
                "Review this and forward to Claude, keep it short",
                "Claude",
                "Review this keep it short",
            ),
        ] {
            assert_eq!(relay(&options, text), Some((target, rest.to_owned())), "{text}");
        }
    }

    #[test]
    fn ordinary_text_is_not_a_relay_request() {
        let options = with_built_in();
        for text in [
            "Перешли Клоду",
            "Claude уже знает про это",
            "Я отправил Клоду письмо вчера, что думаешь?",
            "Перешли Клодовскому боту",
            "Расскажи про Codex",
            "Send me the logs",
            "Compare Claude and Codex",
            "",
        ] {
            assert_eq!(relay(&options, text), None, "{text}");
        }
    }

    #[test]
    fn every_shown_example_is_recognized() {
        let options = with_built_in();
        for example in [
            "перешли Клоду",
            "передай ответ Кодексу",
            "потом отправь Claude",
            "перешли відповідь Клоду",
            "forward to Claude",
            "then send it to Codex",
            "→ Claude",
            "#codex",
        ] {
            let text = format!("Сделай краткий обзор. {example}");
            assert_eq!(
                relay(&options, &text).map(|(_, rest)| rest),
                Some("Сделай краткий обзор.".to_owned()),
                "{example}"
            );
        }
        for example in [
            "обсуди с Клодом",
            "обсуди с Кодексом решение",
            "посоветуйся с Клодом",
            "согласуй с Кодексом",
            "обговори з Клодом",
            "discuss with Claude",
            "consult Codex",
        ] {
            assert!(
                discussion(&options, &format!("Посмотри класс Client и {example}")).is_some(),
                "{example}"
            );
        }
        // The default lists themselves are recognized as written.
        for (list, recipient) in [
            (&options.forward_to_claude, "codex"),
            (&options.forward_to_codex, "claude"),
        ] {
            for phrase in list {
                assert!(
                    matches!(
                        options.detect(recipient, &format!("Check this. {phrase}")),
                        Some((Next::Relay, Some(_)))
                    ),
                    "{phrase}"
                );
            }
        }
    }

    #[test]
    fn discuss_phrases_name_the_partner() {
        let options = with_built_in();
        for (text, partner) in [
            ("Найди класс Client, посмотри поля и обсуди с Кодексом, как лучше решить эту задачу", "Codex"),
            ("Найди класс Client и обсуди с Клодом решение", "Claude"),
            ("обсуди с кодексом решение", "Codex"),
            ("Предложи план и обсудите его с Claude", "Claude"),
            ("Посоветуйся с Клодом, прежде чем менять схему", "Claude"),
            ("Согласуй с Кодексом подход к миграции", "Codex"),
            ("Знайди клас і обговори з Клодом рішення", "Claude"),
            ("Look at the Client class and discuss with Codex how to fix it", "Codex"),
            ("Draft a plan, then talk it over with Claude", "Claude"),
            ("Please consult Codex before changing the schema", "Codex"),
            ("Work it out with Claude and tell me the result", "Claude"),
        ] {
            assert_eq!(discussion(&options, text), Some(partner), "{text}");
        }
        for text in [
            "Перешли Клоду этот план",
            "Что думает Claude о Codex?",
            "Мы обсудили с командой новый релиз",
            "Codex, discuss the plan",
            "Отправь Кодексу",
        ] {
            assert_eq!(discussion(&options, text), None, "{text}");
        }
    }

    #[test]
    fn own_phrases_are_found_anywhere_and_removed_from_the_text() {
        let options = Options {
            enabled: true,
            built_in: true,
            forward_to_codex: vec![],
            forward_to_claude: vec!["закинь   Клоду".into()],
            discuss_with_codex: vec!["прокачай идею с кодексом".into()],
            discuss_with_claude: vec![],
        }
        .normalized()
        .unwrap();
        assert_eq!(
            relay(&options, "Проверь сборку, ЗАКИНЬ клоду, и опиши риски"),
            Some(("Claude", "Проверь сборку и опиши риски".to_owned()))
        );
        assert_eq!(
            discussion(&options, "Посмотри класс и прокачай идею  с Кодексом"),
            Some("Codex")
        );
        let own_only = Options {
            built_in: false,
            ..options.clone()
        };
        assert_eq!(relay(&own_only, "Проверь это, закинь клодуx"), None);
        assert_eq!(relay(&own_only, "Сделай обзор, потом перешли Кодексу"), None);
        assert_eq!(discussion(&own_only, "обсуди с Клодом план"), None);
        assert_eq!(
            relay(&options, "Сделай обзор, потом перешли Кодексу").map(|(target, _)| target),
            Some("Codex")
        );
    }

    #[test]
    fn classic_phrases_go_to_the_agent_they_name() {
        let folder = tempfile::tempdir().unwrap();
        let warnings = import_legacy(
            folder.path(),
            Some(vec![
                "перешли   Клоду".into(),
                "send to Codex".into(),
                "pass it on".into(),
            ]),
            None,
        )
        .unwrap();
        assert_eq!(warnings.len(), 1);
        let options = load(folder.path()).unwrap();
        assert!(options.enabled);
        assert_eq!(options.forward_to_claude, ["перешли Клоду"]);
        assert_eq!(options.forward_to_codex, ["send to Codex"]);
        assert_eq!(options.discuss_with_codex, with_built_in().discuss_with_codex);
    }

    #[test]
    fn requires_enabled_rules_and_the_other_agent() {
        let mut options = with_built_in();
        assert!(options.enabled && options.built_in);
        assert!(matches!(
            options.detect("codex", "Проверь сборку и ОБСУДИ с  Клодом."),
            Some((Next::Discuss, None))
        ));
        assert!(matches!(
            options.detect("claude", "Check the tests and forward to Codex"),
            Some((Next::Relay, Some(rest))) if rest == "Check the tests"
        ));
        assert!(options.detect("claude", "Check this, forward to Claude").is_none());
        assert!(options.detect("both", "Check this, forward to Claude").is_none());
        assert!(options.detect("codex", "Check this, forward to ClaudeHelper").is_none());
        options.enabled = false;
        assert!(options
            .detect("codex", "Check the tests and forward to Claude")
            .is_none());
    }

    #[test]
    fn skips_quoted_examples_and_accepts_custom_literal_rules() {
        let mut options = Options {
            built_in: false,
            forward_to_claude: vec!["review  with Claude".into(), "REVIEW with Claude".into()],
            ..with_built_in()
        }
        .normalized()
        .unwrap();
        assert_eq!(options.forward_to_claude, ["review with Claude"]);
        for text in [
            "Explain `review with Claude`",
            "Explain ``review with Claude``",
            "What does «review with Claude» do?",
            "> review with Claude",
            "```text\nreview with Claude\n```",
            "Explain 'review with Claude'",
            "Translate \"an example\nreview with Claude\" to Ukrainian.",
        ] {
            assert!(options.detect("codex", text).is_none(), "{text}");
        }
        assert!(matches!(
            options.detect("codex", "Check the repo's docs, then review with Claude."),
            Some((Next::Relay, Some(rest))) if rest == "Check the repo's docs"
        ));
        options.forward_to_claude.clear();
        assert!(options
            .detect("codex", "Check this and review with Claude.")
            .is_none());
    }

    #[test]
    fn apply_keeps_explicit_routing_and_strips_relay_phrases() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let (delivery, text, typed) = apply(
            root,
            "codex",
            Default::default(),
            " Check the plan and forward to Claude ",
        );
        let next = |delivery: &crate::collaboration::Delivery| {
            serde_json::to_value(delivery).unwrap()["next"].clone()
        };
        assert_eq!(next(&delivery), "relay");
        assert_eq!(text, "Check the plan");
        assert_eq!(typed.as_deref(), Some("Check the plan and forward to Claude"));
        let explicit: crate::collaboration::Delivery =
            serde_json::from_value(serde_json::json!({"next": "discuss"})).unwrap();
        let (delivery, text, typed) =
            apply(root, "codex", explicit, "Check the plan and forward to Claude");
        assert_eq!(next(&delivery), "discuss");
        assert_eq!(text, "Check the plan and forward to Claude");
        assert!(typed.is_none());
    }

    #[test]
    fn saved_rules_round_trip_and_an_invalid_edit_keeps_the_last_valid_rules() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        assert!(load(root).unwrap().enabled);
        let options = Options {
            built_in: false,
            ..with_built_in()
        };
        assert_eq!(save(root, options.clone()).unwrap(), options);
        assert_eq!(load(root).unwrap(), options);
        assert!(matches!(
            detect(root, "codex", "Check this then forward to Claude"),
            Some((Next::Relay, Some(rest))) if rest == "Check this"
        ));
        let invalid = Options {
            forward_to_codex: vec!["a".repeat(MAX_PHRASE_CHARS + 1)],
            ..options.clone()
        };
        assert!(save(root, invalid).is_err());
        assert_eq!(load(root).unwrap(), options);
        // Settings saved before the built-in switch existed matched only the listed phrases, and still do.
        std::fs::write(root.join(FILE), r#"{"enabled":true}"#).unwrap();
        assert!(!load(root).unwrap().built_in);
    }
}

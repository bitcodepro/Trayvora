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
        Self {
            enabled: false,
            forward_to_codex: list(&[
                "forward to Codex",
                "передай Кодексу",
                "перешли Кодексу",
                "перешли відповідь Кодексу",
            ]),
            forward_to_claude: list(&[
                "forward to Claude",
                "передай Клоду",
                "перешли Клоду",
                "перешли відповідь Клоду",
            ]),
            discuss_with_codex: list(&[
                "discuss with Codex",
                "обсуди с Кодексом",
                "обговори з Кодексом",
            ]),
            discuss_with_claude: list(&[
                "discuss with Claude",
                "обсуди с Клодом",
                "обговори з Клодом",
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

    fn detect(&self, recipient: &str, text: &str) -> Option<Next> {
        if !self.enabled || text.len() > 256 * 1024 {
            return None;
        }
        let (forward, discuss) = match recipient {
            "codex" => (&self.forward_to_claude, &self.discuss_with_claude),
            "claude" => (&self.forward_to_codex, &self.discuss_with_codex),
            _ => return None,
        };
        let segments: Vec<_> = prose_segments(text).into_iter().map(words).collect();
        let contains = |phrases: &[String]| {
            phrases.iter().any(|phrase| {
                let phrase = words(phrase);
                !phrase.is_empty()
                    && segments.iter().any(|segment| {
                        segment
                            .windows(phrase.len())
                            .any(|word_range| word_range == phrase.as_slice())
                    })
            })
        };
        if contains(discuss) {
            Some(Next::Discuss)
        } else if contains(forward) {
            Some(Next::Relay)
        } else {
            None
        }
    }
}

fn words(value: &str) -> Vec<String> {
    value
        .split_whitespace()
        .map(|word| {
            word.trim_matches(|ch: char| {
                matches!(
                    ch,
                    ',' | '.' | ';' | ':' | '!' | '?' | '…' | '(' | ')' | '[' | ']'
                )
            })
        })
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect()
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

pub(crate) fn detect(root: &Path, recipient: &str, text: &str) -> Option<Next> {
    load(root).ok()?.detect(recipient, text)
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
    let mut options = load(root).unwrap_or_default();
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
        assert_eq!(options.discuss_with_codex, Options::default().discuss_with_codex);
    }

    #[test]
    fn requires_enabled_rules_and_the_other_agent() {
        let mut options = Options::default();
        assert!(options
            .detect("codex", "Check the tests and forward to Claude")
            .is_none());
        options.enabled = true;
        assert!(matches!(
            options.detect("codex", "Проверь сборку и ОБСУДИ с  Клодом."),
            Some(Next::Discuss)
        ));
        assert!(matches!(
            options.detect("claude", "Check the tests and forward to Codex"),
            Some(Next::Relay)
        ));
        assert!(options.detect("claude", "forward to Claude").is_none());
        assert!(options.detect("both", "forward to Claude").is_none());
        assert!(options.detect("codex", "forward to ClaudeHelper").is_none());
    }

    #[test]
    fn skips_quoted_examples_and_accepts_custom_literal_rules() {
        let mut options = Options {
            enabled: true,
            forward_to_claude: vec!["review  with Claude".into(), "REVIEW with Claude".into()],
            ..Options::default()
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
            assert!(options.detect("codex", text).is_none());
        }
        assert!(matches!(
            options.detect("codex", "Check the repo's docs, then review with Claude."),
            Some(Next::Relay)
        ));
        options.forward_to_claude.clear();
        assert!(options
            .detect("codex", "Check this and review with Claude.")
            .is_none());
    }

    #[test]
    fn saved_rules_round_trip_and_an_invalid_edit_keeps_the_last_valid_rules() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        assert!(!load(root).unwrap().enabled);
        let options = Options {
            enabled: true,
            ..Options::default()
        };
        assert_eq!(save(root, options.clone()).unwrap(), options);
        assert_eq!(load(root).unwrap(), options);
        assert!(matches!(
            detect(root, "codex", "Check this then forward to Claude"),
            Some(Next::Relay)
        ));
        let invalid = Options {
            forward_to_codex: vec!["a".repeat(MAX_PHRASE_CHARS + 1)],
            ..options.clone()
        };
        assert!(save(root, invalid).is_err());
        assert_eq!(load(root).unwrap(), options);
    }
}

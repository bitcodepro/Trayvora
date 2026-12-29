//! Read-only import plan for Trayvora Classic's templates, routing phrases, discussion options,
//! interface language, MCP appearance access, IDE following, deep question memory, the global
//! Explorer folders and the request history database.
use crate::{key_phrases, legacy_catalog, openai_questions, request_history, shared_explorer};
use serde_json::{json, Value};
use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
};

const SMALL: u64 = 64 * 1024;
const LARGE: u64 = 2 * 1024 * 1024;
const MEMORY: u64 = 16 * 1024 * 1024;
const MAX_TEMPLATES: usize = 40;
const MAX_TEMPLATE_BYTES: usize = 32 * 1024;

#[derive(Default)]
pub(crate) struct ShellPlan {
    pub templates: Option<Vec<String>>,
    pub forward: Option<Vec<String>>,
    pub discuss: Option<Vec<String>>,
    pub key_phrases: bool,
    pub rounds: Option<u8>,
    pub widths: Option<(Option<u16>, Option<u16>)>,
    pub language: Option<&'static str>,
    pub appearance_mcp: Option<bool>,
    pub follow_ide: Option<bool>,
    pub questions: Option<openai_questions::History>,
    pub explorer_roots: Option<Vec<String>>,
    pub history: Option<PathBuf>,
    pub warnings: Vec<String>,
}

fn field<'a>(value: &'a Value, name: &str) -> Option<&'a Value> {
    let mut chars = name.chars();
    let camel = chars
        .next()
        .map(|first| first.to_lowercase().chain(chars).collect::<String>())
        .unwrap_or_default();
    value
        .get(name)
        .or_else(|| value.get(camel.as_str()))
        .filter(|item| !item.is_null())
}

fn strings(value: &Value) -> Option<Vec<String>> {
    value.as_array().map(|items| {
        items
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect()
    })
}

fn read(directory: &Path, name: &str, limit: u64, warnings: &mut Vec<String>) -> Option<Value> {
    let path = directory.join(name);
    if std::fs::symlink_metadata(&path).is_err_and(|error| error.kind() == ErrorKind::NotFound) {
        return None;
    }
    match legacy_catalog::bounded_json(&path, limit) {
        Ok(value) => Some(value),
        Err(_) => {
            warnings.push(format!(
                "{name}: expected a readable settings JSON file up to {} KB.",
                limit / 1024
            ));
            None
        }
    }
}

fn width(value: Option<&Value>) -> Option<u16> {
    value
        .and_then(Value::as_f64)
        .map(|width| width.round())
        .filter(|width| (140.0..=720.0).contains(width))
        .map(|width| width as u16)
}

/// Where Classic keeps the deep question memory: `<app>\Memory\questions.json`, beside `settings`.
fn memory_candidates(directory: &Path) -> Vec<PathBuf> {
    let mut candidates = vec![directory.join("Memory").join("questions.json")];
    if let Some(parent) = directory.parent() {
        candidates.push(parent.join("Memory").join("questions.json"));
    }
    candidates
}

pub(crate) fn load(directory: &Path) -> Result<ShellPlan, String> {
    let directory = legacy_catalog::safe_root(directory).map_err(|_| {
        "Choose an existing legacy settings directory without linked folders.".to_owned()
    })?;
    let mut plan = ShellPlan::default();
    let warnings = &mut plan.warnings;

    if let Some(value) = read(&directory, "templates.json", LARGE, warnings) {
        match strings(&value) {
            Some(mut items) => {
                items.retain(|item| {
                    !item.trim().is_empty() && item.trim().len() <= MAX_TEMPLATE_BYTES
                });
                items.truncate(MAX_TEMPLATES);
                plan.templates = Some(items);
            }
            None => warnings.push("templates.json: expected a list of templates.".into()),
        }
    }
    if let Some(value) = read(&directory, "key-phrases.json", LARGE, warnings) {
        plan.forward = field(&value, "Forward").and_then(strings);
        plan.discuss = field(&value, "Discuss").and_then(strings);
        plan.key_phrases = value.is_object();
    }
    if let Some(value) = read(&directory, "discussion.json", SMALL, warnings) {
        plan.rounds = field(&value, "Rounds")
            .and_then(Value::as_i64)
            .map(|rounds| rounds.clamp(1, 10) as u8);
        let widths = (
            width(field(&value, "DiscussionsWidth")),
            width(field(&value, "FilesWidth")),
        );
        if widths != (None, None) {
            plan.widths = Some(widths);
        }
    }
    if let Some(value) = read(&directory, "ui-language.json", SMALL, warnings) {
        plan.language = match field(&value, "Language").and_then(Value::as_str) {
            Some("uk") => Some("uk"),
            Some("en") => Some("en"),
            _ => None,
        };
    }
    if let Some(value) = read(&directory, "appearance-mcp.json", SMALL, warnings) {
        plan.appearance_mcp = field(&value, "AllowChanges").and_then(Value::as_bool);
    }
    if let Some(value) = read(&directory, "follow-ide.json", SMALL, warnings) {
        plan.follow_ide = field(&value, "Enabled").and_then(Value::as_bool);
    }
    for candidate in memory_candidates(&directory) {
        let Some(folder) = candidate.parent() else {
            continue;
        };
        if !candidate.exists() {
            continue;
        }
        let value = read(folder, "questions.json", MEMORY, warnings);
        let exchanges: Vec<openai_questions::Exchange> = value
            .as_ref()
            .and_then(|value| field(value, "Exchanges"))
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|item| {
                Some(openai_questions::Exchange {
                    question: field(item, "Question")?.as_str()?.to_owned(),
                    answer: field(item, "Answer")?.as_str()?.to_owned(),
                })
            })
            .collect();
        if !exchanges.is_empty() {
            plan.questions = Some(openai_questions::History {
                summary: value
                    .as_ref()
                    .and_then(|value| field(value, "Summary"))
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                exchanges,
            });
        }
        break;
    }
    if let Some(value) = read(&directory, "explorer-roots.json", SMALL, warnings) {
        match strings(&value) {
            Some(paths) if !paths.is_empty() => plan.explorer_roots = Some(paths),
            Some(_) => {}
            None => warnings.push("explorer-roots.json: expected a list of folders.".into()),
        }
    }
    plan.history = request_history::classic_folder(&directory);
    Ok(plan)
}

impl ShellPlan {
    /// Names of the groups this plan would import.
    pub(crate) fn labels(&self) -> Vec<&'static str> {
        let mut labels = Vec::new();
        if self
            .templates
            .as_ref()
            .is_some_and(|items| !items.is_empty())
        {
            labels.push("templates");
        }
        if self.key_phrases {
            labels.push("routing phrases");
        }
        if self.rounds.is_some() || self.widths.is_some() {
            labels.push("discussion settings");
        }
        if self.language.is_some() {
            labels.push("interface language");
        }
        if self.appearance_mcp.is_some() {
            labels.push("MCP appearance access");
        }
        if self.follow_ide.is_some() {
            labels.push("IDE following");
        }
        if self.questions.is_some() {
            labels.push("deep question history");
        }
        if self.explorer_roots.is_some() {
            labels.push("Explorer folders");
        }
        if self.history.is_some() {
            labels.push("request history");
        }
        labels
    }

    /// Applies the settings.json fields. Imported templates come first, existing ones are kept after them.
    pub(crate) fn merge_settings(&self, mut stored: Value) -> Value {
        if !stored.is_object() {
            stored = json!({});
        }
        if let Some(items) = &self.templates {
            let mut merged: Vec<String> = items.iter().map(|item| item.trim().to_owned()).collect();
            for existing in stored["promptTemplates"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                if !merged.iter().any(|item| item == existing) {
                    merged.push(existing.to_owned());
                }
            }
            merged.dedup();
            merged.truncate(MAX_TEMPLATES);
            stored["promptTemplates"] = json!(merged);
        }
        if let Some(rounds) = self.rounds {
            stored["discussionRounds"] = json!(rounds);
        }
        if let Some((sessions, files)) = self.widths {
            if let Some(width) = sessions {
                stored["sessionsWidth"] = json!(width);
            }
            if let Some(width) = files {
                stored["filesWidth"] = json!(width);
            }
        }
        if let Some(language) = self.language {
            stored["uiLanguage"] = json!(language);
        }
        if let Some(allowed) = self.appearance_mcp {
            stored["allowAppearanceMcp"] = json!(allowed);
        }
        if let Some(follow) = self.follow_ide {
            stored["followActiveIde"] = json!(follow);
        }
        stored
    }

    /// Writes the routing phrases, the deep question memory (only into an empty history), the
    /// shared Explorer folders and the Classic request history.
    pub(crate) fn apply_files(&mut self, root: &Path) -> Result<(), String> {
        if let Some(paths) = self.explorer_roots.take() {
            match shared_explorer::import(root, &paths) {
                Ok(warnings) => self.warnings.extend(warnings),
                Err(error) => self.warnings.push(format!(
                    "explorer-roots.json: could not save the folders: {error}"
                )),
            }
        }
        if let Some(folder) = self.history.take() {
            match request_history::shared(root).and_then(|history| history.import_classic(&folder))
            {
                Ok(_) => {}
                Err(error) => self.warnings.push(error),
            }
        }
        if self.key_phrases {
            let warnings =
                key_phrases::import_legacy(root, self.forward.take(), self.discuss.take())?;
            self.warnings.extend(warnings);
        }
        if let Some(history) = self.questions.take() {
            let current =
                openai_questions::load(root, openai_questions::Mode::Long).map_err(|error| {
                    format!("Could not read the current Deep question history: {error}")
                })?;
            if current.exchanges.is_empty() {
                openai_questions::save(root, openai_questions::Mode::Long, &history)?;
            } else {
                self.warnings.push(
                    "Memory\\questions.json: the deep question history here is not empty, so it was kept."
                        .into(),
                );
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn imports_classic_shell_settings_and_reports_what_has_no_equivalent() {
        let temp = tempfile::tempdir().unwrap();
        let app = fs::canonicalize(temp.path()).unwrap();
        let settings = app.join("settings");
        fs::create_dir_all(&settings).unwrap();
        fs::create_dir_all(app.join("Memory")).unwrap();
        fs::write(
            settings.join("templates.json"),
            r#"["Review the diff", "  ", "Summarize"]"#,
        )
        .unwrap();
        fs::write(
            settings.join("key-phrases.json"),
            r#"{"Forward":["перешли Клоду","send to Codex"],"Discuss":null,"BuiltIn":true}"#,
        )
        .unwrap();
        fs::write(
            settings.join("discussion.json"),
            r#"{"Rounds":14,"DiscussionsWidth":300.4,"FilesWidth":5000}"#,
        )
        .unwrap();
        fs::write(settings.join("ui-language.json"), r#"{"Language":"uk"}"#).unwrap();
        fs::write(
            settings.join("appearance-mcp.json"),
            r#"{"AllowChanges":true}"#,
        )
        .unwrap();
        fs::write(settings.join("follow-ide.json"), r#"{"Enabled":true}"#).unwrap();
        let work = app.join("Work");
        fs::create_dir_all(&work).unwrap();
        fs::write(
            settings.join("explorer-roots.json"),
            json!([work, app.join("Gone")]).to_string(),
        )
        .unwrap();
        fs::create_dir_all(app.join("history")).unwrap();
        {
            let classic =
                rusqlite::Connection::open(app.join("history").join("history.db")).unwrap();
            classic
                .execute_batch(
                    "CREATE TABLE requests (id TEXT NOT NULL PRIMARY KEY, started_ms INTEGER NOT NULL,
                      finished_ms INTEGER, status TEXT NOT NULL, prompt TEXT NOT NULL, answer TEXT NOT NULL, detail TEXT);
                     INSERT INTO requests VALUES ('6f1c3c1e-8d7e-4a55-9a3c-0d1e2f3a4b5c', 1, 2, 'Completed', 'Q', 'A', NULL);
                     PRAGMA user_version = 1;",
                )
                .unwrap();
        }
        fs::write(
            app.join("Memory").join("questions.json"),
            r#"{"Exchanges":[{"Question":"Q1","Answer":"A1"}],"Summary":"Earlier","Summarized":0}"#,
        )
        .unwrap();

        let mut plan = load(&settings).unwrap();
        assert_eq!(
            plan.labels(),
            [
                "templates",
                "routing phrases",
                "discussion settings",
                "interface language",
                "MCP appearance access",
                "IDE following",
                "deep question history",
                "Explorer folders",
                "request history"
            ]
        );
        assert!(plan.warnings.is_empty());

        let merged =
            plan.merge_settings(json!({"theme":"dark","promptTemplates":["Summarize","Mine"]}));
        assert_eq!(merged["theme"], "dark");
        assert_eq!(
            merged["promptTemplates"],
            json!(["Review the diff", "Summarize", "Mine"])
        );
        assert_eq!(merged["discussionRounds"], 10);
        assert_eq!(merged["sessionsWidth"], 300);
        assert!(merged.get("filesWidth").is_none());
        assert_eq!(merged["uiLanguage"], "uk");
        assert_eq!(merged["allowAppearanceMcp"], true);
        assert_eq!(merged["followActiveIde"], true);

        let data = app.join("data");
        fs::create_dir_all(&data).unwrap();
        plan.apply_files(&data).unwrap();
        assert_eq!(crate::shared_explorer::load(&data).len(), 1);
        assert!(plan
            .warnings
            .iter()
            .any(|warning| warning.contains("Gone") && warning.contains("was skipped")));
        let imported = request_history::shared(&data)
            .unwrap()
            .recent(None)
            .unwrap();
        assert_eq!(imported.len(), 1);
        assert_eq!(imported[0].status, request_history::Status::Completed);
        request_history::close(&data);
        let history = openai_questions::load(&data, openai_questions::Mode::Long).unwrap();
        assert_eq!(history.exchanges[0].answer, "A1");
        assert_eq!(history.summary.as_deref(), Some("Earlier"));
        assert!(crate::key_phrases::detect(&data, "codex", "Fix it. перешли Клоду").is_some());

        // A second import keeps the history that is already here.
        let mut again = load(&settings).unwrap();
        again.apply_files(&data).unwrap();
        assert!(again
            .warnings
            .iter()
            .any(|warning| warning.contains("was kept")));
        assert_eq!(
            request_history::shared(&data)
                .unwrap()
                .recent(None)
                .unwrap()
                .len(),
            1
        );
        request_history::close(&data);
    }

    #[test]
    fn damaged_files_are_reported_without_their_content() {
        let temp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(temp.path()).unwrap();
        fs::write(root.join("templates.json"), "{ secret sk-not-json").unwrap();
        let plan = load(&root).unwrap();
        assert!(plan.labels().is_empty());
        assert_eq!(plan.warnings.len(), 1);
        assert!(!plan.warnings[0].contains("secret"));
    }
}

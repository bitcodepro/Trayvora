//! Portable appearance patch from the legacy desktop settings directory.
use crate::{legacy_catalog, mcp};
use serde::Serialize;
use serde_json::Value;
use std::{collections::BTreeMap, fs, io::ErrorKind, path::Path};

const APPEARANCE: &str = "appearance.json";
const COLOR_SCHEME: &str = "color-scheme.json";
const FILE_LIMIT: u64 = 16_384;

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LegacyAppearance {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub theme: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plain_replies: Option<bool>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub themes: BTreeMap<&'static str, LegacyTheme>,
    pub warnings: Vec<String>,
}

impl LegacyAppearance {
    pub(crate) fn has_changes(&self) -> bool {
        self.theme.is_some() || self.plain_replies.is_some() || !self.themes.is_empty()
    }
}

#[derive(Debug, Default, Serialize)]
pub(crate) struct LegacyTheme {
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub colors: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub typography: BTreeMap<String, LegacyText>,
    #[serde(skip)]
    pub reset_primary_ink: bool,
}

#[derive(Debug, Default, Clone, Serialize)]
pub(crate) struct LegacyText {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}

impl LegacyText {
    fn with_fallback(self, fallback: Self) -> Self {
        Self {
            font: self.font.or(fallback.font),
            size: self.size.or(fallback.size),
            color: self.color.or(fallback.color),
        }
    }

    fn is_empty(&self) -> bool {
        self.font.is_none() && self.size.is_none() && self.color.is_none()
    }
}

#[derive(Default)]
struct Diagnostics {
    invalid: bool,
    unsupported: bool,
}

pub(crate) fn load(directory: &Path) -> Result<Option<LegacyAppearance>, String> {
    let directory = legacy_catalog::safe_root(directory).map_err(|_| {
        "Choose an existing legacy settings directory without linked folders.".to_owned()
    })?;
    let mut plan = LegacyAppearance::default();
    if let Some(value) = read(&directory, APPEARANCE, &mut plan.warnings) {
        if value.is_object() {
            collect_appearance(&value, &mut plan);
        } else {
            plan.warnings
                .push("appearance.json: expected a settings object.".into());
        }
    }
    if plan.theme.is_none() {
        if let Some(value) = read(&directory, COLOR_SCHEME, &mut plan.warnings) {
            plan.theme = theme_name(&value);
            if plan.theme.is_none() {
                plan.warnings
                    .push("color-scheme.json: expected a light or dark theme.".into());
            }
        }
    }
    Ok((plan.has_changes() || !plan.warnings.is_empty()).then_some(plan))
}

fn read(directory: &Path, filename: &str, warnings: &mut Vec<String>) -> Option<Value> {
    let path = directory.join(filename);
    if fs::symlink_metadata(&path).is_err_and(|error| error.kind() == ErrorKind::NotFound) {
        return None;
    }
    match legacy_catalog::bounded_json(&path, FILE_LIMIT) {
        Ok(value) => Some(value),
        Err(_) => {
            warnings.push(format!(
                "{filename}: expected a readable settings JSON file up to 16 KB."
            ));
            None
        }
    }
}

fn theme_name(value: &Value) -> Option<String> {
    value
        .as_str()
        .filter(|name| matches!(*name, "dark" | "light"))
        .map(str::to_owned)
}

fn collect_appearance(value: &Value, plan: &mut LegacyAppearance) {
    let mut diagnostics = Diagnostics::default();
    plan.theme = optional(&value["ActiveTheme"], &mut diagnostics.invalid, theme_name);
    plan.plain_replies = optional(
        &value["PlainReplies"],
        &mut diagnostics.invalid,
        Value::as_bool,
    );
    let chat = text(&value["Chat"], &mut diagnostics.invalid);
    let input = text(&value["Input"], &mut diagnostics.invalid);
    let interface = text(&value["Interface"], &mut diagnostics.invalid);
    for (name, key) in [("dark", "Dark"), ("light", "Light")] {
        let mut theme = collect_theme(&value[key], &mut diagnostics);
        let chat = take_with_fallback(&mut theme.typography, "chat", &chat);
        let input = take_with_fallback(&mut theme.typography, "input", &input);
        let base = take_with_fallback(&mut theme.typography, "interface", &interface);
        let details = take_with_fallback(
            &mut theme.typography,
            "chat-details",
            &LegacyText::default(),
        );
        let reply_default = chat.clone().with_fallback(LegacyText {
            font: base.font.clone(),
            size: None,
            color: base.color.clone(),
        });
        for (area, fallback) in [
            ("agent-replies", reply_default),
            ("user-messages", chat),
            ("composer", input.clone()),
            ("activity", details.clone()),
            ("chat-details", details),
            ("input", input),
            ("interface", base),
            ("menus", interface.clone()),
            ("dropdowns", interface.clone()),
            ("headings", interface.clone()),
        ] {
            let text = take_with_fallback(&mut theme.typography, area, &fallback);
            if !text.is_empty() && mcp::AREAS.contains(&area) {
                theme.typography.insert(area.into(), text);
            }
        }
        if !theme.colors.is_empty() || !theme.typography.is_empty() || theme.reset_primary_ink {
            plan.themes.insert(name, theme);
        }
    }
    if diagnostics.invalid {
        plan.warnings
            .push("appearance.json: damaged or invalid appearance fields were skipped.".into());
    }
    if diagnostics.unsupported {
        plan.warnings
            .push("appearance.json: appearance roles without an equivalent were skipped.".into());
    }
}

fn take_with_fallback(
    typography: &mut BTreeMap<String, LegacyText>,
    area: &str,
    fallback: &LegacyText,
) -> LegacyText {
    typography
        .remove(area)
        .unwrap_or_default()
        .with_fallback(fallback.clone())
}

fn collect_theme(value: &Value, diagnostics: &mut Diagnostics) -> LegacyTheme {
    let mut theme = LegacyTheme::default();
    let mut on_accent = None;
    if !value.is_null() && !value.is_object() {
        diagnostics.invalid = true;
        return theme;
    }
    let default_primary = optional(
        &value["UseDefaultPrimaryInk"],
        &mut diagnostics.invalid,
        Value::as_bool,
    )
    .unwrap_or(false);
    if let Some(colors) = object(&value["Colors"], &mut diagnostics.invalid) {
        for (role, item) in colors {
            let Some(color) = optional(item, &mut diagnostics.invalid, color) else {
                continue;
            };
            if role == "on-accent" {
                on_accent = Some(color.clone());
            }
            if mcp::COLORS.contains(&role.as_str()) {
                theme.colors.insert(role.clone(), color);
            } else if role != "on-accent" {
                diagnostics.unsupported = true;
            }
        }
    }
    theme.reset_primary_ink = default_primary && !theme.colors.contains_key("primary-ink");
    if !default_primary && mcp::COLORS.contains(&"primary-ink") {
        if let Some(color) = on_accent {
            theme.colors.entry("primary-ink".into()).or_insert(color);
        }
    }
    if let Some(typography) = object(&value["Text"], &mut diagnostics.invalid) {
        for (area, item) in typography {
            let style = text(item, &mut diagnostics.invalid);
            if style.is_empty() {
                continue;
            }
            if ["chat", "input", "chat-details"].contains(&area.as_str())
                || mcp::AREAS.contains(&area.as_str())
            {
                theme.typography.insert(area.clone(), style);
            } else {
                diagnostics.unsupported = true;
            }
        }
    }
    theme
}

fn object<'a>(value: &'a Value, invalid: &mut bool) -> Option<&'a serde_json::Map<String, Value>> {
    optional(value, invalid, Value::as_object)
}

fn optional<'a, T>(
    value: &'a Value,
    invalid: &mut bool,
    parse: impl FnOnce(&'a Value) -> Option<T>,
) -> Option<T> {
    if value.is_null() {
        return None;
    }
    let parsed = parse(value);
    *invalid |= parsed.is_none();
    parsed
}

fn text(value: &Value, invalid: &mut bool) -> LegacyText {
    let Some(fields) = object(value, invalid) else {
        return LegacyText::default();
    };
    if fields
        .keys()
        .any(|key| !["Font", "Size", "Color"].contains(&key.as_str()))
    {
        *invalid = true;
    }
    LegacyText {
        font: optional(&value["Font"], invalid, |value| {
            let font = value.as_str()?;
            let trimmed = font.trim();
            (font.encode_utf16().count() <= 100
                && trimmed.len() <= 100
                && !font.contains([':', '/', '\\', '#'])
                && !font.chars().any(char::is_control)
                && font.split(',').all(|name| !name.trim().is_empty()))
            .then(|| trimmed.to_owned())
        }),
        size: optional(&value["Size"], invalid, |value| {
            value
                .as_f64()
                .filter(|size| (10.0..=28.0).contains(size))
                .map(|size| (size * 2.0).round_ties_even() / 2.0)
        }),
        color: optional(&value["Color"], invalid, color),
    }
}

fn color(value: &Value) -> Option<String> {
    let value = value.as_str()?;
    (value.len() == 7
        && value.starts_with('#')
        && value[1..].bytes().all(|byte| byte.is_ascii_hexdigit()))
    .then(|| value.to_ascii_uppercase())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, to_value};

    #[test]
    fn applies_per_field_overrides_to_both_themes_without_inventing_defaults() {
        let temp = tempfile::tempdir().unwrap();
        fs::write(temp.path().join(APPEARANCE), json!({
            "ActiveTheme": "dark", "PlainReplies": false,
            "Chat": { "Font": " Segoe UI ", "Size": 14.25 },
            "Input": { "Size": 17 },
            "Interface": { "Size": 20, "Color": "#abcdef" },
            "Dark": {
                "Colors": { "background": "#010203", "on-accent": "#ababab", "primary-ink": "#cdcdcd" },
                "Text": {
                    "chat": { "Size": 15 }, "interface": { "Color": "#fedcba" },
                    "agent-replies": { "Font": "Inter", "Color": null },
                    "input": { "Font": "Arial" }, "composer": { "Size": 16 },
                    "chat-details": { "Size": 12, "Color": "#acbdce" }, "activity": { "Color": "#deedff" }
                }
            },
            "Light": { "Colors": { "on-accent": "#a1b2c3" } }
        }).to_string()).unwrap();
        fs::write(temp.path().join(COLOR_SCHEME), r#""light""#).unwrap();
        let plan = load(temp.path()).unwrap().unwrap();
        assert!(plan.warnings.is_empty());
        let dark = &plan.themes["dark"];
        assert_eq!(dark.colors["primary-ink"], "#CDCDCD");
        assert_eq!(
            dark.typography["agent-replies"].font.as_deref(),
            Some("Inter")
        );
        assert_eq!(
            dark.typography["agent-replies"].color.as_deref(),
            Some("#FEDCBA")
        );
        assert_eq!(dark.typography["agent-replies"].size, Some(15.0));
        assert_eq!(dark.typography["composer"].font.as_deref(), Some("Arial"));
        assert_eq!(dark.typography["composer"].size, Some(16.0));
        assert_eq!(dark.typography["activity"].size, Some(12.0));
        assert_eq!(
            dark.typography["activity"].color.as_deref(),
            Some("#DEEDFF")
        );
        assert_eq!(dark.typography["menus"].color.as_deref(), Some("#ABCDEF"));
        let light = &plan.themes["light"];
        assert_eq!(light.colors["primary-ink"], "#A1B2C3");
        assert_eq!(light.typography["user-messages"].size, Some(14.0));
        assert_eq!(
            light.typography["user-messages"].font.as_deref(),
            Some("Segoe UI")
        );
        assert!(!light.typography.contains_key("workspace"));
        let dto = to_value(plan).unwrap();
        assert_eq!(dto["theme"], "dark");
        assert_eq!(dto["plainReplies"], false);
    }

    #[test]
    fn skips_empty_and_invalid_fields_and_uses_the_standalone_theme() {
        let temp = tempfile::tempdir().unwrap();
        let appearance = temp.path().join(APPEARANCE);
        assert!(load(temp.path()).unwrap().is_none());
        fs::write(&appearance, "{}").unwrap();
        assert!(load(temp.path()).unwrap().is_none());
        fs::write(&appearance, json!({
            "Interface": { "Size": 21 }, "PlainReplies": true,
            "Dark": {
                "UseDefaultPrimaryInk": true,
                "Colors": { "on-accent": "#abcdef", "danger": "bad", "unknown": "#ff0000" },
                "Text": { "agent-replies": { "Font": "bad/path", "Color": "#112233", "Size": 30 } }
            }
        }).to_string()).unwrap();
        fs::write(temp.path().join(COLOR_SCHEME), r#""light""#).unwrap();
        let plan = load(temp.path()).unwrap().unwrap();
        assert_eq!(plan.theme.as_deref(), Some("light"));
        assert_eq!(plan.plain_replies, Some(true));
        assert!(plan.themes["dark"].colors.is_empty());
        let replies = &plan.themes["dark"].typography["agent-replies"];
        assert!(replies.size.is_none());
        assert!(replies.font.is_none());
        assert_eq!(replies.color.as_deref(), Some("#112233"));
        assert_eq!(plan.warnings.len(), 2);
        assert!(!to_value(plan).unwrap().to_string().contains("bad/path"));
        fs::write(&appearance, r#"{"Chat":"fixture-incomplete"#).unwrap();
        let plan = load(temp.path()).unwrap().unwrap();
        assert_eq!(plan.theme.as_deref(), Some("light"));
        assert_eq!(plan.warnings.len(), 1);
        assert!(!plan.warnings[0].contains("fixture-incomplete"));
    }
}

use serde::{Deserialize, Serialize};

pub const INSTRUCTIONS: &str = "If work needs a decision from the user, stop and reply with the first line 'Decision needed: <question>', followed by two to five lines 'Option: <choice and reason>'.";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Route {
    pub agent: String,
    pub binding: String,
    #[serde(default)]
    pub profile: Option<String>,
    pub thread: Option<String>,
    pub linked: bool,
    pub workspace: Option<String>,
    pub executable: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Audience {
    pub routes: Vec<Route>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Decision {
    pub question: String,
    pub options: Vec<String>,
    pub audience: Audience,
    #[serde(default)]
    pub resolution_post_id: Option<String>,
}

pub fn with_instructions(prompt: &str) -> String {
    format!("{prompt}\n\n{INSTRUCTIONS}")
}

fn strip_prefix<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let start = text.get(..prefix.len())?;
    if !start.eq_ignore_ascii_case(prefix) {
        return None;
    }
    text.get(prefix.len()..).map(str::trim)
}

/// Strict protocol parsing prevents ordinary prose from becoming actionable choices.
pub fn parse(text: &str, audience: Audience) -> Option<Decision> {
    if text.len() > 16 * 1024 {
        return None;
    }
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    if !(3..=6).contains(&lines.len()) {
        return None;
    }
    let question = strip_prefix(lines[0], "Decision needed:")?;
    if question.is_empty() || question.chars().count() > 1000 {
        return None;
    }
    let mut options = Vec::new();
    for line in &lines[1..] {
        let option = strip_prefix(line, "Option:")?;
        if option.is_empty() || option.chars().count() > 500 {
            return None;
        }
        if options
            .iter()
            .any(|saved: &String| saved.to_lowercase() == option.to_lowercase())
        {
            return None;
        }
        options.push(option.to_owned());
    }
    if validate_audience(&audience).is_err() {
        return None;
    }
    Some(Decision {
        question: question.to_owned(),
        options,
        audience,
        resolution_post_id: None,
    })
}

fn validate_audience(audience: &Audience) -> Result<(), String> {
    if audience.routes.is_empty() || audience.routes.len() > 2 {
        return Err("The decision must have one or two original agents.".into());
    }
    for (index, route) in audience.routes.iter().enumerate() {
        if !matches!(route.agent.as_str(), "codex" | "claude") || route.binding.trim().is_empty() {
            return Err("The decision has no valid original chat binding.".into());
        }
        if route
            .thread
            .as_deref()
            .is_some_and(|thread| thread.is_empty())
        {
            return Err("The decision has an invalid thread ID.".into());
        }
        if audience.routes[..index]
            .iter()
            .any(|other| other.agent == route.agent)
        {
            return Err("A decision cannot target the same agent twice.".into());
        }
    }
    Ok(())
}

/// Returns captured routes with newly created thread IDs materialized under the same binding.
/// Additional linked agents in the current discussion never become decision recipients.
pub fn validate_routes(captured: &Audience, current: &Audience) -> Result<Audience, String> {
    validate_audience(captured)?;
    validate_audience(current)?;
    let mut materialized = captured.clone();
    for route in &mut materialized.routes {
        let selected = current
            .routes
            .iter()
            .find(|candidate| candidate.agent == route.agent)
            .ok_or("Select the original agents before replying to this decision.")?;
        let thread_matches = match &route.thread {
            Some(thread) => selected.thread.as_ref() == Some(thread),
            None => route.binding == selected.binding,
        };
        if !thread_matches
            || route.profile != selected.profile
            || route.workspace != selected.workspace
            || route.executable != selected.executable
            || route.linked != selected.linked
        {
            return Err(
                "Select the original chats and profiles before replying to this decision.".into(),
            );
        }
        if route.thread.is_none() {
            route.thread = selected.thread.clone();
        }
    }
    Ok(materialized)
}

pub fn reply_text(decision: &Decision, choice_index: usize) -> Result<String, String> {
    if decision.resolution_post_id.is_some() {
        return Err("This decision has already been recorded.".into());
    }
    let option = decision
        .options
        .get(choice_index)
        .ok_or("Choose one of the offered options.")?;
    Ok(format!("Decision on “{}”: {}", decision.question, option))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn route(agent: &str) -> Route {
        Route {
            agent: agent.into(),
            binding: format!("{agent}-binding"),
            profile: Some("original-profile".into()),
            thread: Some(format!("{agent}-thread")),
            linked: true,
            workspace: Some("workspace".into()),
            executable: Some("cli.exe".into()),
        }
    }
    fn audience() -> Audience {
        Audience {
            routes: vec![route("codex")],
        }
    }
    #[test]
    fn parses_only_bounded_unique_options() {
        let decision = parse(
            "Decision needed: Which?\r\nOption: First\r\nOption: Second",
            audience(),
        )
        .unwrap();
        assert_eq!(decision.options, ["First", "Second"]);
        assert_eq!(
            reply_text(&decision, 1).unwrap(),
            "Decision on “Which?”: Second"
        );
        for text in ["Question: Which?\nOption: A\nOption: B", "Decision needed: Which?\nOption: A\nOption: a",
            "Decision needed: Which?\nOption: A", "Decision needed: Which?\nOption: A\nOther: B",
            "Decision needed: Which?\nOption: A\nOption: B\nOption: C\nOption: D\nOption: E\nOption: F"] {
            assert!(parse(text, audience()).is_none());
        }
        assert!(parse(
            &format!(
                "Decision needed: {}\nOption: A\nOption: B",
                "x".repeat(1001)
            ),
            audience()
        )
        .is_none());
        assert!(parse(
            &format!("Decision needed: Q\nOption: {}\nOption: B", "x".repeat(501)),
            audience()
        )
        .is_none());
    }
    #[test]
    fn solo_decision_never_adds_another_connected_agent() {
        let captured = audience();
        let current = Audience {
            routes: vec![route("codex"), route("claude")],
        };
        assert_eq!(validate_routes(&captured, &current).unwrap(), captured);
    }
    #[test]
    fn changed_profile_workspace_thread_or_mode_is_rejected() {
        for field in 0..5 {
            let mut current = audience();
            match field {
                0 => current.routes[0].profile = Some("other".into()),
                1 => current.routes[0].thread = Some("other".into()),
                2 => current.routes[0].workspace = Some("other".into()),
                3 => current.routes[0].executable = Some("other".into()),
                _ => current.routes[0].linked = false,
            }
            assert!(validate_routes(&audience(), &current).is_err());
        }
    }
    #[test]
    fn returning_to_the_original_known_thread_restores_the_route() {
        let captured = audience();
        let mut selected = captured.clone();
        selected.routes[0].binding = "new selection generation".into();
        assert_eq!(validate_routes(&captured, &selected).unwrap(), captured);
    }

    #[test]
    fn new_thread_materializes_only_under_original_binding() {
        let mut captured = audience();
        captured.routes[0].thread = None;
        assert_eq!(validate_routes(&captured, &audience()).unwrap(), audience());
        let mut switched = audience();
        switched.routes[0].binding = "new binding".into();
        assert!(validate_routes(&captured, &switched).is_err());
    }
    #[test]
    fn resolved_and_invalid_choices_cannot_be_sent() {
        let mut decision = parse("Decision needed: Q\nOption: A\nOption: B", audience()).unwrap();
        assert!(reply_text(&decision, 2).is_err());
        decision.resolution_post_id = Some("saved-post".into());
        assert!(reply_text(&decision, 0).is_err());
    }
}

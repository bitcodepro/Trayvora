//! A folder stores defaults, never a live link to a provider account or thread.
use crate::{
    collaboration::{self, Delivery},
    discussion_folders::FolderTree,
    folder_runtime, AppState, Session,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Team {
    recipient: String,
    delivery: Delivery,
    brief: String,
    codex_model: Option<String>,
    codex_effort: Option<String>,
    claude_model: Option<String>,
    claude_effort: Option<String>,
}
impl Team {
    fn checked(mut self) -> Result<Self, String> {
        self.delivery.plan_id = None;
        self.delivery.allow_different_workspaces = false;
        if self.delivery.verify_entry_id.is_some() {
            return Err("A patch verification cannot become a folder default.".into());
        }
        if self.brief.chars().count() > 8000 {
            return Err("Shorten the shared brief to 8,000 characters.".into());
        }
        collaboration::plan(&self.recipient, Some(self.delivery.clone()))?;
        for (agent, option, value) in [
            ("codex", "model", &self.codex_model),
            ("codex", "effort", &self.codex_effort),
            ("claude", "model", &self.claude_model),
            ("claude", "effort", &self.claude_effort),
        ] {
            if let Some(value) = value {
                crate::provider_commands::parse(agent, &format!("/{option} {value}"))?;
            }
        }
        Ok(self)
    }
    pub(crate) fn apply(self, s: &mut Session) {
        s.draft = Some(crate::queue::Draft {
            text: String::new(),
            recipient: self.recipient,
            delivery: self.delivery,
            attachment_ids: vec![],
        });
        s.codex_model = self.codex_model;
        s.codex_effort = self.codex_effort;
        s.claude_model = self.claude_model;
        s.claude_effort = self.claude_effort;
        s.shared_brief = (!self.brief.trim().is_empty()).then_some(self.brief);
    }
}

pub(crate) fn resolve(layout: &FolderTree, folder: &str) -> Result<Option<(String, Team)>, String> {
    let mut cursor = Some(folder);
    for _ in 0..=layout.folders.len() {
        let Some(id) = cursor else { return Ok(None) };
        let f = layout.folders.get(id).ok_or("This folder was removed.")?;
        if let Some(value) = layout.teams.get(id) {
            let t: Team = serde_json::from_value(value.clone())
                .map_err(|_| "Invalid folder profile. Reset it before creating a discussion.")?;
            return Ok(Some((id.to_string(), t.checked()?)));
        }
        cursor = f.parent.as_deref();
    }
    Err("Invalid folder ancestry.".into())
}

#[tauri::command]
pub(crate) fn team_profile(engine: AppState<'_>, folder: String) -> Result<Value, String> {
    let layout = crate::lock(&engine.discussion_folders)?;
    let result = resolve(&layout, &folder)?;
    let origin = result
        .as_ref()
        .map_or(folder.as_str(), |(id, _)| id.as_str());
    Ok(serde_json::json!({
        "name":layout.folders[origin].name, "local":layout.teams.contains_key(&folder),
        "profile":result.map(|(_,profile)|profile),
    }))
}

#[tauri::command]
pub(crate) fn save_team_profile(
    engine: AppState<'_>,
    folder: String,
    profile: Option<Team>,
    revision: u64,
) -> Result<FolderTree, String> {
    let value = profile
        .map(Team::checked)
        .transpose()?
        .map(serde_json::to_value)
        .transpose()
        .map_err(|e| e.to_string())?;
    folder_runtime::edit(&engine, |layout| {
        if layout.revision != revision || !layout.folders.contains_key(&folder) {
            return Err("The folder changed. Open the profile again.".into());
        }
        if let Some(value) = value {
            layout.teams.insert(folder, value);
        } else {
            layout.teams.remove(&folder);
        }
        layout.bump()
    })
}
#[tauri::command]
pub(crate) async fn workspace_branch(engine: AppState<'_>, id: String) -> Result<String, String> {
    let session = engine.store.get_session(&id)?;
    let path = session.effective_workspace().ok_or("No workspace")?;
    let output = crate::workspace_git::git(
        std::path::Path::new(path),
        &["symbolic-ref".as_ref(), "--short".as_ref(), "HEAD".as_ref()],
        2048,
    )
    .await?;
    Ok(String::from_utf8_lossy(&output).trim().to_string())
}

#[tauri::command]
pub(crate) fn apply_team_profile(
    engine: AppState<'_>,
    id: String,
    folder: String,
    revision: u64,
) -> Result<Session, String> {
    let tree = crate::lock(&engine.discussion_folders)?;
    if tree.revision != revision || tree.rooms.get(&id) != Some(&folder) {
        return Err("The folder changed. Review this discussion again.".into());
    }
    let (_, profile) = resolve(&tree, &folder)?.ok_or("No profile in this folder")?;
    let jobs = crate::lock(&engine.jobs)?;
    if jobs.contains_key(&id) {
        return Err("Wait for this task to finish before replacing its profile.".into());
    }
    engine
        .store
        .update_session(&id, |session| {
            if session
                .draft
                .as_ref()
                .is_some_and(|d| !d.text.trim().is_empty() || !d.attachment_ids.is_empty())
                || session.queue.iter().any(|q| {
                    matches!(
                        q.status,
                        crate::queue::Status::Queued
                            | crate::queue::Status::Running
                            | crate::queue::Status::Unconfirmed
                    )
                })
            {
                return Err("Finish your draft and pending deliveries first.".into());
            }
            profile.apply(session);
            Ok(())
        })
        .map(|(s, ())| s)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn folder_defaults_are_inherited_without_permission_or_task_pins() {
        let mut layout = FolderTree::default();
        let top = layout.add("Top", None).unwrap();
        let nested = layout.add("Nested", Some(top.clone())).unwrap();
        let profile = serde_json::json!({"recipient":"claude","delivery":{"next":"discuss","rounds":1,"allowDifferentWorkspaces":true,"planId":"old"},"brief":"Test the fix."});
        layout.teams.insert(top.clone(), profile);
        let restored: FolderTree =
            serde_json::from_slice(&serde_json::to_vec(&layout).unwrap()).unwrap();
        let (origin, team) = resolve(&restored, &nested).unwrap().unwrap();
        assert_eq!(origin, top);
        assert!(team.delivery.plan_id.is_none());
        assert!(!team.delivery.allow_different_workspaces);
        layout.teams.insert(
            nested.clone(),
            serde_json::json!({"recipient":"codex","delivery":{"next":"reply"},"brief":""}),
        );
        assert_eq!(
            resolve(&layout, &nested).unwrap().unwrap().1.recipient,
            "codex"
        );
        layout.teams.remove(&nested);
        assert_eq!(
            resolve(&layout, &nested).unwrap().unwrap().1.recipient,
            "claude"
        );
    }
}

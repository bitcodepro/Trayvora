use crate::{
    discussion_folders::{self, DeletePlan, FolderTree, Item, ItemKind},
    lock,
    storage::Store,
    AppState, Engine, Session,
};
use serde::Serialize;
use std::sync::MutexGuard;

#[derive(Serialize)]
pub(crate) struct Deletion {
    layout: FolderTree,
    deleted: Vec<String>,
    warning: Option<String>,
}

fn tree(engine: &Engine) -> Result<MutexGuard<'_, FolderTree>, String> {
    lock(&engine.discussion_folders)
}

fn save(engine: &Engine, current: &mut FolderTree, next: FolderTree) -> Result<(), String> {
    if next != *current {
        discussion_folders::save(&engine.data_root.join("folders.json"), &next)?;
        *current = next;
    }
    Ok(())
}

fn edit(
    engine: &Engine,
    update: impl FnOnce(&mut FolderTree) -> Result<(), String>,
) -> Result<FolderTree, String> {
    let mut current = tree(engine)?;
    let mut next = current.clone();
    update(&mut next)?;
    save(engine, &mut current, next)?;
    Ok(current.clone())
}

/// The folder layout, locked. Holding it keeps folder workspace changes out while a discussion's
/// own workspace is chosen, so neither overwrites the other.
pub(crate) fn layout(engine: &Engine) -> Result<MutexGuard<'_, FolderTree>, String> {
    tree(engine)
}

/// The workspace the discussion has to move to, or None when it stays where it is.
fn follow_target(session: &Session, layout: &FolderTree) -> Option<Option<String>> {
    if session.workspace.is_some() && !session.workspace_from_folder {
        return None;
    }
    let workspace = layout.session_workspace(&session.id);
    (session.workspace != workspace).then_some(workspace)
}

/// Moves each of `sessions` without a workspace of its own to the one it inherits in `layout`.
/// Each discussion is checked as it is written, so a workspace the user chose meanwhile is kept.
/// A discussion that is answering (`busy`) or has waiting messages refuses the change, as
/// choosing its workspace directly does. Either every discussion moves or none does: after a
/// refusal or a failed write the ones already moved are put back. Returns what the moved
/// discussions had before, for `undo`.
fn follow_layout(
    store: &Store,
    layout: &FolderTree,
    sessions: &[String],
    busy: impl Fn(&str) -> bool,
) -> Result<Vec<Session>, String> {
    let mut moved = Vec::new();
    for id in sessions {
        let result = store.get_session(id).and_then(|session| {
            if follow_target(&session, layout).is_none() {
                return Ok(None);
            }
            store
                .update_session(id, |session| {
                    let Some(workspace) = follow_target(session, layout) else {
                        return Ok(None);
                    };
                    if busy(id) || crate::require_empty_queue(session).is_err() {
                        return Err(format!(
                            "“{}” is answering or has waiting messages. Let them finish or stop them before changing its folder's workspace.",
                            session.title
                        ));
                    }
                    let before = session.clone();
                    session.workspace_from_folder = workspace.is_some();
                    crate::change_workspace(session, workspace)?;
                    session.updated_at = crate::storage::now();
                    Ok(Some(before))
                })
                .map(|(_, before)| before)
        });
        match result {
            Ok(Some(before)) => moved.push(before),
            Ok(None) => {}
            Err(error) => return Err(with_undo(error, undo(store, moved))),
        }
    }
    Ok(moved)
}

/// Puts the moved discussions back in the workspace and agent chats they had.
fn undo(store: &Store, moved: Vec<Session>) -> Vec<String> {
    let mut problems = Vec::new();
    for before in moved.into_iter().rev() {
        let restored = store.update_session(&before.id, |session| {
            session.workspace = before.workspace.clone();
            session.workspace_from_folder = before.workspace_from_folder;
            session.provider_sessions = before.provider_sessions.clone();
            session.route_bindings = before.route_bindings.clone();
            session.claude_run_profile = before.claude_run_profile.clone();
            Ok(())
        });
        if let Err(error) = restored {
            problems.push(format!("“{}” could not be put back: {error}", before.title));
        }
    }
    problems
}

fn with_undo(error: String, problems: Vec<String>) -> String {
    if problems.is_empty() {
        error
    } else {
        format!("{error} {}", problems.join(" "))
    }
}

/// Moves the discussions to the workspaces `next` gives them, then saves `next`. When the save
/// fails the discussions are put back, so the folders and the discussions never disagree.
fn commit_following(
    store: &Store,
    next: &FolderTree,
    sessions: &[String],
    busy: impl Fn(&str) -> bool,
    save: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    let moved = follow_layout(store, next, sessions, busy)?;
    save().map_err(|error| with_undo(error, undo(store, moved)))
}

/// Changes the folder layout and moves the discussions in `affected` to the workspace they now
/// inherit, as one step: the layout and the agent runs stay locked throughout, so no agent starts
/// and no message is queued in a discussion between its check and its change.
fn edit_following(
    engine: &Engine,
    update: impl FnOnce(&mut FolderTree) -> Result<(), String>,
    affected: impl FnOnce(&FolderTree, &FolderTree) -> Vec<String>,
) -> Result<FolderTree, String> {
    let mut current = tree(engine)?;
    let mut next = current.clone();
    update(&mut next)?;
    let sessions = affected(&current, &next);
    let jobs = lock(&engine.jobs)?;
    let saved = next.clone();
    commit_following(
        &engine.store,
        &saved,
        &sessions,
        |id| jobs.contains_key(id),
        || save(engine, &mut current, next),
    )?;
    drop(jobs);
    Ok(current.clone())
}

/// The discussions in the folder and in every folder below it.
fn sessions_under(layout: &FolderTree, folder: &str) -> Vec<String> {
    layout
        .plan_subtree(folder)
        .map(|plan| plan.rooms.into_iter().collect())
        .unwrap_or_default()
}

#[tauri::command]
pub(crate) async fn set_discussion_folder_workspace(
    engine: AppState<'_>,
    id: String,
    workspace: Option<String>,
) -> Result<FolderTree, String> {
    let engine = engine.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let workspace = workspace
            .map(|path| crate::workspace::local_folder(std::path::Path::new(&path)))
            .transpose()?
            .map(|path| path.to_string_lossy().into_owned());
        edit_following(
            &engine,
            |layout| layout.set_workspace(&id, workspace),
            |_, next| sessions_under(next, &id),
        )
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub(crate) fn get_discussion_folders(engine: AppState<'_>) -> Result<FolderTree, String> {
    Ok(tree(&engine)?.clone())
}

#[tauri::command]
pub(crate) async fn discussion_rows(
    engine: AppState<'_>,
    query: String,
) -> Result<Vec<discussion_folders::VisibleRow>, String> {
    let query = discussion_folders::search_query(&query)?;
    let engine = engine.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let (layout, sessions) = {
            let current = tree(&engine)?;
            (current.clone(), engine.store.list_sessions()?)
        };
        Ok(discussion_folders::visible_rows(&layout, sessions, &query))
    })
    .await
    .map_err(|error| error.to_string())?
}

struct OrganizerImport<'a>(&'a Engine);

impl crate::legacy_import::Backend for OrganizerImport<'_> {
    fn target_state(
        &mut self,
        id: &str,
        receipt: &str,
    ) -> Result<crate::legacy_import::TargetState, String> {
        self.0.store.legacy_target_state(id, receipt)
    }

    fn import_new(
        &mut self,
        source: &std::path::Path,
        id: &str,
        receipt: &str,
    ) -> Result<Vec<String>, String> {
        let session = self.0.store.import_legacy_at(source, id, receipt)?;
        Ok(session
            .missing_legacy_attachments
            .iter()
            .map(|name| {
                format!(
                    "Imported “{}” without the missing attachment “{name}”.",
                    session.title
                )
            })
            .collect())
    }

    fn apply_layout(&mut self, placement: &crate::legacy_import::Placement) -> Result<(), String> {
        edit(self.0, |layout| {
            let (sessions, _) = self.0.store.folder_session_ids()?;
            layout.merge_legacy_placement(placement, &sessions)
        })
        .map(|_| ())
    }
}

#[tauri::command]
pub(crate) async fn import_legacy_organizer(
    engine: AppState<'_>,
    directory: std::path::PathBuf,
) -> Result<crate::legacy_import::Report, String> {
    let engine = engine.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        crate::legacy_import::LegacyImport::new(&engine.data_root)?
            .run(&directory, &mut OrganizerImport(&engine))
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub(crate) fn add_discussion_folder(
    engine: AppState<'_>,
    name: String,
    parent: Option<String>,
) -> Result<FolderTree, String> {
    edit(&engine, |layout| layout.add(&name, parent).map(|_| ()))
}

#[tauri::command]
pub(crate) fn rename_discussion_folder(
    engine: AppState<'_>,
    id: String,
    name: String,
) -> Result<FolderTree, String> {
    edit(&engine, |layout| layout.rename(&id, &name))
}

#[tauri::command]
pub(crate) fn collapse_discussion_folder(
    engine: AppState<'_>,
    id: String,
    collapsed: bool,
) -> Result<FolderTree, String> {
    edit(&engine, |layout| layout.collapse(&id, collapsed))
}

fn check_revision(current: &FolderTree, revision: u64) -> Result<(), String> {
    if current.revision != revision {
        return Err("The folder structure changed. Try the operation again.".into());
    }
    Ok(())
}

fn apply_move(
    engine: &Engine,
    layout: &mut FolderTree,
    items: &[Item],
    parent: Option<&str>,
    revision: u64,
) -> Result<(), String> {
    check_revision(layout, revision)?;
    for item in items.iter().filter(|row| row.kind == ItemKind::Session) {
        engine.store.get_session(&item.id)?;
    }
    layout.move_items(items, parent.map(str::to_owned))
}

#[tauri::command]
pub(crate) fn validate_discussion_move(
    engine: AppState<'_>,
    items: Vec<Item>,
    parent: Option<String>,
    revision: u64,
) -> Result<bool, String> {
    let mut candidate = tree(&engine)?.clone();
    Ok(apply_move(&engine, &mut candidate, &items, parent.as_deref(), revision).is_ok())
}

#[tauri::command]
pub(crate) fn move_discussion_items(
    engine: AppState<'_>,
    items: Vec<Item>,
    parent: Option<String>,
    revision: u64,
) -> Result<FolderTree, String> {
    edit_following(
        &engine,
        |layout| apply_move(&engine, layout, &items, parent.as_deref(), revision),
        |_, next| {
            let mut moved = Vec::new();
            for item in &items {
                match item.kind {
                    ItemKind::Session => moved.push(item.id.clone()),
                    ItemKind::Folder => moved.extend(sessions_under(next, &item.id)),
                }
            }
            moved
        },
    )
}

#[tauri::command]
pub(crate) fn remove_discussion_folder(
    engine: AppState<'_>,
    id: String,
    revision: u64,
) -> Result<FolderTree, String> {
    edit_following(
        &engine,
        |layout| {
            check_revision(layout, revision)?;
            layout.remove_only(&id)
        },
        // Its discussions and folders move up a level and inherit from there.
        |current, _| sessions_under(current, &id),
    )
}

#[tauri::command]
pub(crate) fn plan_discussion_deletion(
    engine: AppState<'_>,
    id: String,
) -> Result<DeletePlan, String> {
    tree(&engine)?.plan_subtree(&id)
}

pub(crate) fn create_session(
    engine: &Engine,
    title: String,
    parent: Option<&str>,
) -> Result<Session, String> {
    let Some(parent) = parent else {
        return engine.store.create_session(title, None);
    };
    let mut current = tree(engine)?;
    if !current.folders.contains_key(parent) {
        return Err("The selected folder no longer exists.".into());
    }
    let mut next = current.clone();
    // A discussion created in a folder starts in the folder's workspace.
    let inherited = current.workspace_for(Some(parent));
    let mut session = engine.store.create_session(title, inherited.clone())?;
    if inherited.is_some() {
        session = engine
            .store
            .update_session(&session.id, |session| {
                session.workspace_from_folder = true;
                Ok(())
            })
            .map(|(session, ())| session)?;
    }
    let result = next
        .assign(&session.id, Some(parent.to_owned()))
        .and_then(|_| save(engine, &mut current, next));
    if let Err(error) = result {
        return match engine.store.delete_session(&session.id) {
            Ok(()) => Err(error),
            Err(rollback) => Err(format!(
                "{error} The new discussion could not be removed: {rollback}"
            )),
        };
    }
    Ok(session)
}

fn delete_record(engine: &Engine, id: &str) -> Result<Option<String>, String> {
    if !engine.store.was_deleted(id)? {
        engine.store.get_session(id)?;
    }
    let warning = engine
        .attachments
        .delete_session_with(id, || engine.store.delete_session(id))?;
    engine.recovery.cancel_session(id);
    Ok(warning)
}

fn deletion_outcome(
    engine: &Engine,
    current: &mut FolderTree,
    next: FolderTree,
    deleted: Vec<String>,
    mut problems: Vec<String>,
) -> Deletion {
    if let Err(error) = save(engine, current, next) {
        problems.push(format!("Could not save the folder structure: {error}"));
    }
    Deletion {
        layout: current.clone(),
        deleted,
        warning: (!problems.is_empty()).then(|| problems.join("\n")),
    }
}

pub(crate) fn delete_session(engine: &Engine, id: &str) -> Result<Deletion, String> {
    let mut current = tree(engine)?;
    let jobs = lock(&engine.jobs)?;
    if jobs.contains_key(id) {
        return Err("Stop the active response before deleting this discussion.".into());
    }
    let mut next = current.clone();
    next.assign(id, None)?;
    let warning = delete_record(engine, id)?;
    Ok(deletion_outcome(
        engine,
        &mut current,
        next,
        vec![id.to_owned()],
        warning.into_iter().collect(),
    ))
}

#[tauri::command]
pub(crate) async fn delete_discussion_subtree(
    engine: AppState<'_>,
    id: String,
    revision: u64,
) -> Result<Deletion, String> {
    let engine = engine.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let mut current = tree(&engine)?;
        check_revision(&current, revision)?;
        let plan = current.plan_subtree(&id)?;
        let jobs = lock(&engine.jobs)?;
        if plan.rooms.iter().any(|room| jobs.contains_key(room)) {
            return Err("Stop the active responses in this folder before deleting it.".into());
        }
        let mut next = current.clone();
        next.remove_subtree(&plan)?;
        let mut deleted = vec![];
        let mut problems = vec![];
        for room in &plan.rooms {
            match delete_record(&engine, room) {
                Ok(warning) => {
                    deleted.push(room.clone());
                    problems.extend(warning);
                }
                Err(error) => {
                    let title = engine
                        .store
                        .get_session(room)
                        .map(|session| session.title)
                        .unwrap_or_else(|_| room.clone());
                    problems.push(format!("{title}: {error}"));
                }
            }
        }
        if deleted.len() != plan.rooms.len() {
            next = current.clone();
            for id in &deleted {
                next.assign(id, None)?;
            }
        }
        Ok(deletion_outcome(
            &engine,
            &mut current,
            next,
            deleted,
            problems,
        ))
    })
    .await
    .map_err(|error| error.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_discussion_follows_its_folder_workspace_unless_it_chose_its_own() {
        let scratch = tempfile::tempdir().unwrap();
        let store = crate::storage::Store::new(scratch.path().to_owned()).unwrap();
        let mut layout = FolderTree::default();
        let project = layout.add("Project", None).unwrap();
        let inner = layout.add("Inner", Some(project.clone())).unwrap();
        layout.set_workspace(&project, Some("C:\\work\\project".into())).unwrap();
        let mut plain = store.create_session("Plain".into(), None).unwrap();
        layout.assign(&plain.id, Some(inner.clone())).unwrap();
        // A discussion without its own workspace, in a folder below one with a workspace.
        assert_eq!(
            follow_target(&plain, &layout),
            Some(Some("C:\\work\\project".into()))
        );
        plain.workspace = Some("C:\\work\\project".into());
        plain.workspace_from_folder = true;
        assert_eq!(follow_target(&plain, &layout), None);
        // The nearer folder's workspace wins; clearing it goes back to the outer one.
        layout.set_workspace(&inner, Some("C:\\work\\inner".into())).unwrap();
        assert_eq!(
            follow_target(&plain, &layout),
            Some(Some("C:\\work\\inner".into()))
        );
        layout.set_workspace(&project, None).unwrap();
        layout.set_workspace(&inner, None).unwrap();
        assert_eq!(follow_target(&plain, &layout), Some(None));
        // A workspace the discussion chose itself is kept whatever its folder has.
        layout.set_workspace(&project, Some("C:\\work\\project".into())).unwrap();
        let mut own = store.create_session("Own".into(), Some("C:\\mine".into())).unwrap();
        layout.assign(&own.id, Some(project.clone())).unwrap();
        assert_eq!(follow_target(&own, &layout), None);
        // Moved out of the folder, an inherited workspace is dropped, an own one stays.
        plain.workspace = Some("C:\\work\\project".into());
        layout.assign(&plain.id, None).unwrap();
        layout.assign(&own.id, None).unwrap();
        assert_eq!(follow_target(&plain, &layout), Some(None));
        own.workspace_from_folder = false;
        assert_eq!(follow_target(&own, &layout), None);
    }

    /// A folder with a workspace holding two discussions without their own.
    fn project() -> (tempfile::TempDir, Store, FolderTree, String, String) {
        let scratch = tempfile::tempdir().unwrap();
        let store = Store::new(scratch.path().to_owned()).unwrap();
        let mut layout = FolderTree::default();
        let folder = layout.add("Project", None).unwrap();
        layout.set_workspace(&folder, Some("C:\\work".into())).unwrap();
        let first = store.create_session("First".into(), None).unwrap().id;
        let second = store.create_session("Second".into(), None).unwrap().id;
        layout.assign(&first, Some(folder.clone())).unwrap();
        layout.assign(&second, Some(folder)).unwrap();
        (scratch, store, layout, first, second)
    }

    #[test]
    fn a_refusal_partway_puts_back_the_discussions_already_moved() {
        let (_scratch, store, layout, first, second) = project();
        let bindings = store.get_session(&first).unwrap().route_bindings;
        store
            .update_session(&second, |session| {
                session.queue.push(
                    crate::queue::Entry::new("codex".into(), "Waiting".into(), vec![], Default::default())
                        .unwrap(),
                );
                Ok(())
            })
            .unwrap();
        let ids = [first.clone(), second.clone()];
        let error = follow_layout(&store, &layout, &ids, |_| false).unwrap_err();
        assert!(error.contains("“Second”"), "{error}");
        let first_now = store.get_session(&first).unwrap();
        assert_eq!(first_now.workspace, None);
        assert!(!first_now.workspace_from_folder);
        assert_eq!(first_now.route_bindings, bindings);
        assert_eq!(store.get_session(&second).unwrap().workspace, None);
        // A discussion whose agent is answering refuses the same way.
        let error = follow_layout(&store, &layout, &[first.clone()], |id| id == first).unwrap_err();
        assert!(error.contains("“First”"), "{error}");
        assert_eq!(store.get_session(&first).unwrap().workspace, None);
    }

    #[test]
    fn a_failed_folder_save_puts_every_discussion_back() {
        let (_scratch, store, layout, first, second) = project();
        let ids = [first.clone(), second.clone()];
        let error = commit_following(&store, &layout, &ids, |_| false, || {
            // The discussions have moved by the time the folders are written.
            assert_eq!(store.get_session(&first).unwrap().workspace.as_deref(), Some("C:\\work"));
            Err("Disk full.".into())
        })
        .unwrap_err();
        assert_eq!(error, "Disk full.");
        for id in &ids {
            let session = store.get_session(id).unwrap();
            assert_eq!(session.workspace, None);
            assert!(!session.workspace_from_folder);
        }
    }

    #[test]
    fn a_workspace_chosen_before_the_folder_change_is_written_is_kept() {
        let (_scratch, store, layout, first, second) = project();
        // The user picks a workspace for one discussion after the change listed it.
        store
            .update_session(&first, |session| {
                session.workspace = Some("C:\\mine".into());
                session.workspace_from_folder = false;
                Ok(())
            })
            .unwrap();
        let ids = [first.clone(), second.clone()];
        commit_following(&store, &layout, &ids, |_| false, || Ok(())).unwrap();
        let first_now = store.get_session(&first).unwrap();
        assert_eq!(first_now.workspace.as_deref(), Some("C:\\mine"));
        assert!(!first_now.workspace_from_folder);
        let second_now = store.get_session(&second).unwrap();
        assert_eq!(second_now.workspace.as_deref(), Some("C:\\work"));
        assert!(second_now.workspace_from_folder);
        // Removing the folder's workspace takes it back from the follower only.
        let mut cleared = layout.clone();
        let folder = cleared.rooms[&second].clone();
        cleared.set_workspace(&folder, None).unwrap();
        commit_following(&store, &cleared, &ids, |_| false, || Ok(())).unwrap();
        assert_eq!(store.get_session(&second).unwrap().workspace, None);
        assert_eq!(store.get_session(&first).unwrap().workspace.as_deref(), Some("C:\\mine"));
    }

    #[test]
    fn the_inherited_flag_is_saved_only_when_set() {
        let scratch = tempfile::tempdir().unwrap();
        let store = crate::storage::Store::new(scratch.path().to_owned()).unwrap();
        let mut session = store.create_session("A".into(), None).unwrap();
        assert!(serde_json::to_value(&session).unwrap().get("workspaceFromFolder").is_none());
        session.workspace_from_folder = true;
        let saved = serde_json::to_value(&session).unwrap();
        assert_eq!(saved["workspaceFromFolder"], true);
        let loaded: Session = serde_json::from_value(saved).unwrap();
        assert!(loaded.workspace_from_folder);
    }
}

use crate::{
    discussion_folders::{self, DeletePlan, FolderTree, Item, ItemKind},
    lock, AppState, Engine, Session,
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
    edit(&engine, |layout| {
        apply_move(&engine, layout, &items, parent.as_deref(), revision)
    })
}

#[tauri::command]
pub(crate) fn remove_discussion_folder(
    engine: AppState<'_>,
    id: String,
    revision: u64,
) -> Result<FolderTree, String> {
    edit(&engine, |layout| {
        check_revision(layout, revision)?;
        layout.remove_only(&id)
    })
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
    let session = engine.store.create_session(title, None)?;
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

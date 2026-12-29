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
    #[serde(rename = "pendingCleanup")]
    pending_cleanup: usize,
}

fn tree(engine: &Engine) -> Result<MutexGuard<'_, FolderTree>, String> {
    lock(&engine.discussion_folders)
}

fn save(engine: &Engine, current: &mut FolderTree, next: FolderTree) -> Result<(), String> {
    if next != *current {
        engine.store.commit_layout(current, &next)?;
        *current = next;
    }
    Ok(())
}

pub(crate) fn edit(
    engine: &Engine,
    update: impl FnOnce(&mut FolderTree) -> Result<(), String>,
) -> Result<FolderTree, String> {
    let mut current = tree(engine)?;
    let mut next = current.clone();
    update(&mut next)?;
    let jobs = lock(&engine.jobs)?;
    for id in jobs.keys() {
        let session = engine.store.get_session(id)?;
        let before =
            discussion_folders::effective_workspace(&current, id, session.workspace.as_deref())?;
        let after =
            discussion_folders::effective_workspace(&next, id, session.workspace.as_deref())?;
        if before.path != after.path {
            return Err("Stop active responses before changing their workspace.".into());
        }
    }
    save(engine, &mut current, next)?;
    Ok(current.clone())
}

#[tauri::command]
pub(crate) fn get_discussion_folders(engine: AppState<'_>) -> Result<FolderTree, String> {
    Ok(tree(&engine)?.clone())
}

#[tauri::command]
pub(crate) fn history_warnings(engine: AppState<'_>) -> Result<Vec<String>, String> {
    engine.store.history_warnings()
}

#[tauri::command]
pub(crate) async fn discussion_rows(
    engine: AppState<'_>,
    query: String,
    index: Option<Vec<discussion_folders::RowIndex>>,
) -> Result<Vec<discussion_folders::VisibleRow>, String> {
    let query = discussion_folders::search_query(&query)?;
    if let Some(index) = index.filter(|_| query.is_empty()) {
        let layout = tree(&engine)?;
        return Ok(discussion_folders::rows_from_index(&layout, index, &query));
    }
    let engine = engine.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        if !query.is_empty() {
            if let Ok(rows) = engine.store.search_rows(&query) {
                let layout = tree(&engine)?;
                return Ok(discussion_folders::rows_from_index(&layout, rows, &query));
            }
        }
        // An unavailable index must never hide discussions.
        let sessions = if query.is_empty() {
            engine.store.discussion_index()?
        } else {
            engine.store.list_sessions()?
        };
        let layout = tree(&engine)?;
        Ok(discussion_folders::visible_rows(&layout, sessions, &query))
    })
    .await
    .map_err(|error| error.to_string())?
}

/// Project only what the sidebar needs. Full conversations stay in the store
/// until opened, and search continues to check the complete original text.
#[tauri::command]
pub(crate) async fn discussion_index(engine: AppState<'_>) -> Result<Vec<Session>, String> {
    let engine = engine.inner().clone();
    tauri::async_runtime::spawn_blocking(move || engine.store.discussion_index())
        .await
        .map_err(|e| e.to_string())?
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

#[derive(Serialize)]
pub(crate) struct DeletionPreview {
    #[serde(flatten)]
    plan: DeletePlan,
    title: String,
    usage: Option<crate::attachments::AttachmentUsage>,
}

fn preview_deletion(engine: &Engine, id: &str, kind: ItemKind) -> Result<DeletionPreview, String> {
    let (plan, title) = match kind {
        ItemKind::Session => {
            let title = engine.store.get_session(id)?.title;
            let plan = DeletePlan {
                root: id.to_owned(),
                revision: tree(engine)?.revision,
                folders: Default::default(),
                rooms: [id.to_owned()].into(),
            };
            (plan, title)
        }
        ItemKind::Folder => {
            let current = tree(engine)?;
            let title = current
                .folders
                .get(id)
                .ok_or("Folder no longer exists.")?
                .name
                .clone();
            (current.plan_subtree(id)?, title)
        }
    };
    // Don't hold the layout lock during filesystem access. A locked file can prevent
    // measuring the size, but should not prevent the user from requesting deletion.
    let usage = plan
        .rooms
        .iter()
        .try_fold(
            crate::attachments::AttachmentUsage::default(),
            |mut total, room| {
                let usage = engine.attachments.usage(room)?;
                total.files += usage.files;
                total.bytes += usage.bytes;
                Ok::<_, String>(total)
            },
        )
        .ok();
    Ok(DeletionPreview { plan, title, usage })
}

#[tauri::command]
pub(crate) async fn plan_discussion_deletion(
    engine: AppState<'_>,
    id: String,
    kind: Option<ItemKind>,
) -> Result<DeletionPreview, String> {
    let engine = engine.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        preview_deletion(&engine, &id, kind.unwrap_or(ItemKind::Folder))
    })
    .await
    .map_err(|error| error.to_string())?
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
    let profile = crate::team_profiles::resolve(&current, parent)?;
    let session = engine
        .store
        .create_session_configured(title, None, move |s| {
            if let Some((_, team)) = profile {
                team.apply(s);
            }
        })?;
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
    engine.store.get_session(&session.id)
}

// Only the backend can enqueue cleanup. A retry never accepts a path or ID from the UI.
// Durable tombstones repopulate this set on startup if Windows still holds a file open.
pub(crate) fn retry_cleanup(engine: &Engine) -> Result<usize, String> {
    let pending: Vec<_> = lock(&engine.pending_cleanup)?
        .clone()
        .into_iter()
        .filter(|id| matches!(engine.store.was_deleted(id), Ok(true)))
        .collect();
    let requests = purge_requests(engine, &pending);
    for id in pending {
        let attachments = engine.attachments.delete_session(&id);
        let snapshots = crate::session_changes::purge(engine, &id);
        let history = engine.store.cleanup_deleted_history(&id);
        if requests.is_ok() && attachments.is_ok() && snapshots.is_ok() && history.is_ok() {
            lock(&engine.pending_cleanup)?.remove(&id);
        }
    }
    Ok(lock(&engine.pending_cleanup)?.len())
}

#[tauri::command]
pub(crate) async fn retry_discussion_cleanup(engine: AppState<'_>) -> Result<usize, String> {
    let engine = engine.inner().clone();
    tauri::async_runtime::spawn_blocking(move || retry_cleanup(&engine))
        .await
        .map_err(|error| error.to_string())?
}

fn delete_record(engine: &Engine, id: &str) -> Result<(), String> {
    if !engine.store.was_deleted(id)? {
        engine.store.get_session(id)?;
    }
    let warning = engine
        .attachments
        .delete_session_with(id, || engine.store.delete_session(id))?;
    engine.recovery.cancel_session(id);
    let _ = engine.terminals.revoke_session(id);
    let snapshots = crate::session_changes::purge(engine, id);
    let history = engine.store.cleanup_deleted_history(id);
    if warning.is_some() || snapshots.is_err() || history.is_err() {
        lock(&engine.pending_cleanup)?.insert(id.to_owned());
    }
    Ok(())
}

fn purge_requests(engine: &Engine, deleted: &[String]) -> Result<(), String> {
    if deleted.is_empty() {
        return Ok(());
    }
    crate::request_history::shared(&engine.data_root)?.purge_discussions(deleted)
}

fn deletion_outcome(
    engine: &Engine,
    current: &mut FolderTree,
    next: FolderTree,
    deleted: Vec<String>,
    mut problems: Vec<String>,
) -> Deletion {
    // Use the committed subset, never the planned subtree. A partial deletion
    // must not erase the history of a discussion that is still present.
    if let Err(error) = purge_requests(engine, &deleted) {
        engine
            .pending_cleanup
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .extend(deleted.iter().cloned());
        problems.push(format!(
            "Request history cleanup pending. Trayvora will retry. {error}"
        ));
    }
    if let Err(error) = save(engine, current, next) {
        problems.push(format!("Could not save the folder structure: {error}"));
    }
    Deletion {
        layout: current.clone(),
        pending_cleanup: engine
            .pending_cleanup
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .len(),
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
    delete_record(engine, id)?;
    Ok(deletion_outcome(
        engine,
        &mut current,
        next,
        vec![id.to_owned()],
        vec![],
    ))
}

#[tauri::command]
pub(crate) async fn delete_discussion_subtree(
    engine: AppState<'_>,
    id: String,
    revision: u64,
) -> Result<Deletion, String> {
    let engine = engine.inner().clone();
    tauri::async_runtime::spawn_blocking(move || delete_subtree(&engine, &id, revision))
        .await
        .map_err(|error| error.to_string())?
}

fn delete_subtree(engine: &Engine, id: &str, revision: u64) -> Result<Deletion, String> {
    let mut current = tree(engine)?;
    check_revision(&current, revision)?;
    let plan = current.plan_subtree(id)?;
    let jobs = lock(&engine.jobs)?;
    if plan.rooms.iter().any(|room| jobs.contains_key(room)) {
        return Err("Stop the active responses in this folder before deleting it.".into());
    }
    let mut next = current.clone();
    next.remove_subtree(&plan)?;
    let mut deleted = vec![];
    let mut problems = vec![];
    for room in &plan.rooms {
        match delete_record(engine, room) {
            Ok(()) => deleted.push(room.clone()),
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
        engine,
        &mut current,
        next,
        deleted,
        problems,
    ))
}

#[tauri::command]
pub(crate) fn set_discussion_folder_workspace(
    engine: AppState<'_>,
    id: String,
    workspace: Option<String>,
    revision: u64,
) -> Result<FolderTree, String> {
    let workspace = workspace
        .map(|path| {
            let resolved = std::fs::canonicalize(&path)
                .map_err(|error| format!("Cannot open workspace: {error}"))?;
            if !resolved.is_dir() {
                return Err("Select a folder for the workspace.".to_string());
            }
            if !std::path::Path::new(&path).is_absolute() {
                return Err("Workspace must be an absolute path.".to_string());
            }
            Ok(path)
        })
        .transpose()?;
    edit(&engine, |layout| {
        check_revision(layout, revision)?;
        layout.set_workspace(&id, workspace)
    })
}

#[tauri::command]
pub(crate) fn effective_session_workspace(
    engine: AppState<'_>,
    session_id: String,
) -> Result<discussion_folders::EffectiveWorkspace, String> {
    let layout = tree(&engine)?;
    let session = engine.store.get_session(&session_id)?;
    discussion_folders::effective_workspace(&layout, &session.id, session.workspace.as_deref())
}

#[cfg(test)]
mod deletion_tests {
    use super::*;
    use std::fs;

    fn saved_request(root: &std::path::Path, id: &str) -> String {
        use crate::request_history::{shared, Status};
        let history = shared(root).unwrap();
        history.name_conversation(id, "Test chat").unwrap();
        let request = history
            .start_message("prompt", Some(id), Some("msg"))
            .unwrap();
        history
            .finish(
                &request,
                Status::Completed,
                "answer",
                Some("detail"),
                "tool log",
            )
            .unwrap();
        request
    }

    #[test]
    fn subtree_deletion_cleans_request_history_for_its_chats_only() {
        use crate::request_history::{close, shared};
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let engine = crate::setup_engine(root.to_owned()).unwrap();
        let mut parent = String::new();
        let mut child = String::new();
        edit(&engine, |layout| {
            parent = layout.add("Team", None)?;
            child = layout.add("Nested", Some(parent.clone()))?;
            Ok(())
        })
        .unwrap();
        let a = create_session(&engine, "A".into(), Some(&parent)).unwrap();
        let b = create_session(&engine, "B".into(), Some(&child)).unwrap();
        let other = create_session(&engine, "Other".into(), None).unwrap();
        let first = saved_request(root, &a.id);
        let second = saved_request(root, &b.id);
        let kept = saved_request(root, &other.id);
        let history = shared(root).unwrap();
        let unfinished = history.start("late", Some(&b.id)).unwrap();
        history.select_conversation(&a.id).unwrap();
        let revision = tree(&engine).unwrap().revision;
        let result = delete_subtree(&engine, &parent, revision).unwrap();
        assert_eq!(result.deleted.len(), 2);
        assert_eq!(result.pending_cleanup, 0);
        for request in [&first, &second, &unfinished] {
            assert!(history.find(request).unwrap().is_none());
        }
        history.name_conversation(&a.id, "Late title").unwrap();
        assert!(history
            .start_message("late", Some(&a.id), Some("msg"))
            .is_err());
        let (chats, active) = history.conversations().unwrap();
        assert!(active.is_none());
        assert_eq!(chats.len(), 1);
        assert_eq!(chats[0].id, other.id);
        assert_eq!(
            history.find(&kept).unwrap().unwrap().tool_summary,
            "tool log"
        );
        drop(history);
        close(root);
    }

    #[test]
    fn failed_sqlite_purge_rolls_back_and_retries_in_place_or_after_restart() {
        use crate::request_history::{close, shared};
        for restart in [false, true] {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path();
            let mut engine = crate::setup_engine(root.to_owned()).unwrap();
            let room = create_session(&engine, "Delete".into(), None).unwrap();
            let request = saved_request(root, &room.id);
            let kept = create_session(&engine, "Keep".into(), None).unwrap();
            let other = saved_request(root, &kept.id);
            let db = rusqlite::Connection::open(root.join("history/history.db")).unwrap();
            // Abort the second DELETE, so a partial commit would lose consistency.
            db.execute_batch(
                "CREATE TRIGGER refuse BEFORE DELETE ON chats BEGIN
                 SELECT RAISE(ABORT,'test failure'); END;",
            )
            .unwrap();
            let deletion = delete_session(&engine, &room.id).unwrap();
            assert_eq!(deletion.pending_cleanup, 1);
            assert!(engine.store.was_deleted(&room.id).unwrap());
            assert_eq!(retry_cleanup(&engine).unwrap(), 1);
            let history = shared(root).unwrap();
            assert!(history.find(&request).unwrap().is_none());
            assert_eq!(history.recent(None).unwrap().len(), 1);
            assert!(history.find(&other).unwrap().is_some());
            assert_eq!(history.conversations().unwrap().0[0].id, kept.id);
            drop(history);
            let counts = || {
                db.query_row(
                    "SELECT (SELECT count(*) FROM requests), (SELECT count(*) FROM chats),
                        (SELECT count(*) FROM deleted_discussions)",
                    [],
                    |row| {
                        Ok((
                            row.get::<_, i64>(0)?,
                            row.get::<_, i64>(1)?,
                            row.get::<_, i64>(2)?,
                        ))
                    },
                )
                .unwrap()
            };
            assert_eq!(counts(), (2, 2, 0));
            if restart {
                drop(engine);
                close(root);
                engine = crate::setup_engine(root.to_owned()).unwrap();
                assert_eq!(retry_cleanup(&engine).unwrap(), 1);
            }
            db.execute_batch("DROP TRIGGER refuse;").unwrap();
            assert_eq!(retry_cleanup(&engine).unwrap(), 0);
            assert_eq!(counts(), (1, 1, 1));
            assert!(shared(root).unwrap().find(&request).unwrap().is_none());
            close(root);
        }
    }

    #[test]
    fn chat_removes_sent_or_unsent_copies_only_and_blocks_late_writes() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("data");
        let engine = crate::setup_engine(root.clone()).unwrap();
        let project = temp.path().join("project");
        fs::create_dir(&project).unwrap();
        let source = project.join("original.txt");
        fs::write(&source, "keep").unwrap();
        let mut a = create_session(&engine, "First".into(), None).unwrap();
        let b = create_session(&engine, "Keep".into(), None).unwrap();
        let files = engine
            .attachments
            .add(&a.id, &[source.clone(), source.clone()])
            .unwrap();
        let other = engine
            .attachments
            .add(&b.id, std::slice::from_ref(&source))
            .unwrap();
        a.workspace = Some(project.to_string_lossy().into_owned());
        a.draft = Some(crate::queue::Draft {
            recipient: "codex".into(),
            text: "Unsent".into(),
            delivery: Default::default(),
            attachment_ids: vec![files[0].id.clone()],
        });
        engine.store.save_session(&a).unwrap();
        let private = root.join("attachments").join(&a.id);
        fs::remove_file(private.join(&files[1].id).join("metadata.json")).unwrap();
        let preview = preview_deletion(&engine, &a.id, ItemKind::Session).unwrap();
        assert_eq!(preview.title, "First");
        let usage = preview.usage.unwrap();
        assert_eq!((usage.files, usage.bytes), (2, 8));
        let history = root.join("sessions").join(format!("{}.json", a.id));
        fs::copy(&history, history.with_extension("recovery")).unwrap();
        let result = delete_session(&engine, &a.id).unwrap();
        assert_eq!(result.deleted, vec![a.id.clone()]);
        assert_eq!(result.pending_cleanup, 0);
        assert!(
            !private.exists() && !history.exists() && !history.with_extension("recovery").exists()
        );
        assert!(engine.store.was_deleted(&a.id).unwrap());
        assert!(engine.store.save_session(&a).is_err());
        assert!(engine
            .attachments
            .add_checked(&a.id, std::slice::from_ref(&source), || engine
                .store
                .require_attachment_session(&a.id))
            .is_err());
        assert!(!private.exists());
        assert_eq!(fs::read(&source).unwrap(), b"keep");
        assert!(engine.store.cleanup_deleted_history(&b.id).is_err());
        assert!(engine.store.get_session(&b.id).is_ok());
        let copy = engine.attachments.path(&b.id, &other[0].id).unwrap();
        assert_eq!(fs::read(copy).unwrap(), b"keep");
    }

    #[test]
    fn folder_preview_counts_nested_chats_and_excludes_other_copies() {
        let temp = tempfile::tempdir().unwrap();
        let engine = crate::setup_engine(temp.path().join("data")).unwrap();
        let mut parent = String::new();
        let mut child = String::new();
        edit(&engine, |layout| {
            parent = layout.add("Team", None)?;
            child = layout.add("Child", Some(parent.clone()))?;
            Ok(())
        })
        .unwrap();
        let source = temp.path().join("fixture.txt");
        fs::write(&source, "example").unwrap();
        for folder in [Some(parent.as_str()), Some(child.as_str()), None] {
            let session = create_session(&engine, "Chat".into(), folder).unwrap();
            engine
                .attachments
                .add(&session.id, std::slice::from_ref(&source))
                .unwrap();
        }
        let preview = preview_deletion(&engine, &parent, ItemKind::Folder).unwrap();
        assert_eq!(preview.title, "Team");
        assert_eq!(preview.plan.rooms.len(), 2);
        assert_eq!(preview.plan.folders.len(), 2);
        let usage = preview.usage.unwrap();
        assert_eq!((usage.files, usage.bytes), (2, 14));
    }

    #[cfg(windows)]
    #[test]
    fn locked_chat_files_can_be_retried_without_restart_and_after_restart() {
        use std::os::windows::fs::OpenOptionsExt;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("data");
        let engine = crate::setup_engine(root.clone()).unwrap();
        let source = temp.path().join("fixture.txt");
        fs::write(&source, "example").unwrap();
        let mut locks = vec![];
        for index in 0..2 {
            let id = create_session(&engine, "Chat".into(), None).unwrap().id;
            let copy = engine
                .attachments
                .add(&id, std::slice::from_ref(&source))
                .unwrap();
            let payload = engine.attachments.path(&id, &copy[0].id).unwrap();
            locks.push(
                fs::OpenOptions::new()
                    .read(true)
                    .share_mode(0)
                    .open(payload)
                    .unwrap(),
            );
            let deleted = delete_session(&engine, &id).unwrap();
            assert_eq!(deleted.pending_cleanup, index + 1);
            assert!(engine.store.get_session(&id).is_err());
        }
        assert_eq!(retry_cleanup(&engine).unwrap(), 2);
        locks.pop();
        assert_eq!(retry_cleanup(&engine).unwrap(), 1);
        drop(engine);
        let reopened = crate::setup_engine(root.clone()).unwrap();
        assert_eq!(retry_cleanup(&reopened).unwrap(), 1);
        drop(locks);
        assert_eq!(retry_cleanup(&reopened).unwrap(), 0);
        assert_eq!(fs::read_dir(root.join("attachments")).unwrap().count(), 0);
        assert_eq!(fs::read(source).unwrap(), b"example");
    }
}

#[cfg(test)]
mod workspace_tests {
    use super::*;

    #[test]
    fn workspace_changes_follow_moves_across_restart_and_respect_local_bindings() {
        let tmp = tempfile::tempdir().unwrap();
        let engine = crate::setup_engine(tmp.path().to_owned()).unwrap();
        let project = tmp.path().join("project");
        let nested = tmp.path().join("nested");
        std::fs::create_dir(&project).unwrap();
        std::fs::create_dir(&nested).unwrap();
        let first = project.to_string_lossy().into_owned();
        let second = nested.to_string_lossy().into_owned();
        let mut parent = String::new();
        let mut child = String::new();
        edit(&engine, |layout| {
            parent = layout.add("project", None)?;
            child = layout.add("child", Some(parent.clone()))?;
            layout.set_workspace(&parent, Some(first.clone()))
        })
        .unwrap();
        let session = create_session(&engine, "review".into(), Some(&child)).unwrap();
        let id = &session.id;
        assert!(session.workspace.is_none());
        assert_eq!(session.effective_workspace(), Some(first.as_str()));
        assert_eq!(crate::workspace_root(&engine, id).unwrap(), first);
        let routes = crate::decision_runtime::capture(
            &session,
            &crate::Settings::default(),
            &["claude".into(), "codex".into()],
        );
        assert!(routes
            .routes
            .iter()
            .all(|route| route.workspace.as_ref() == Some(&first)));
        assert_eq!(
            crate::explorer_runtime::media_roots(&engine, &session)
                .unwrap()
                .len(),
            1
        );
        engine
            .store
            .update_session(id, |s| {
                s.provider_sessions.insert("codex".into(), "old".into());
                s.provider_sessions
                    .insert("claude".into(), "previous".into());
                Ok(())
            })
            .unwrap();
        edit(&engine, |layout| {
            layout.set_workspace(&parent, Some(second.clone()))
        })
        .unwrap();
        let changed = engine.store.get_session(id).unwrap();
        assert!(changed.provider_sessions.is_empty());
        assert_eq!(changed.effective_workspace(), Some(second.as_str()));
        engine
            .store
            .update_session(id, |s| {
                s.workspace = Some(first.clone());
                s.provider_sessions.insert("codex".into(), "pinned".into());
                Ok(())
            })
            .unwrap();
        edit(&engine, |layout| layout.assign(id, None)).unwrap();
        let pinned = engine.store.get_session(id).unwrap();
        assert_eq!(pinned.effective_workspace(), Some(first.as_str()));
        assert_eq!(pinned.provider_sessions["codex"], "pinned");
        edit(&engine, |layout| layout.assign(id, Some(child.clone()))).unwrap();
        engine
            .store
            .update_session(id, |s| {
                s.workspace = None;
                Ok(())
            })
            .unwrap();
        drop(engine);
        let reopened = crate::setup_engine(tmp.path().to_owned()).unwrap();
        assert_eq!(crate::workspace_root(&reopened, id).unwrap(), second);
        edit(&reopened, |layout| layout.remove_only(&parent)).unwrap();
        assert!(reopened
            .store
            .get_session(id)
            .unwrap()
            .effective_workspace()
            .is_none());
    }

    #[test]
    fn move_denied_while_session_active_or_awaiting_delivery() {
        let tmp = tempfile::tempdir().unwrap();
        let engine = crate::setup_engine(tmp.path().to_owned()).unwrap();
        let room = create_session(&engine, "room".into(), None).unwrap();
        let mut destination = String::new();
        edit(&engine, |layout| {
            destination = layout.add("destination", None)?;
            layout.set_workspace(
                &destination,
                Some(tmp.path().to_string_lossy().into_owned()),
            )
        })
        .unwrap();
        let move_room = || {
            edit(&engine, |layout| {
                layout.assign(&room.id, Some(destination.clone()))
            })
        };
        lock(&engine.jobs)
            .unwrap()
            .insert(room.id.clone(), Default::default());
        assert!(move_room().is_err());
        lock(&engine.jobs).unwrap().clear();
        engine
            .store
            .update_session(&room.id, |s| {
                s.queue.push(crate::queue::Entry::new(
                    "codex".into(),
                    "waiting".into(),
                    vec![],
                    Default::default(),
                )?);
                Ok(())
            })
            .unwrap();
        assert!(move_room().is_err());
        assert!(!tree(&engine).unwrap().rooms.contains_key(&room.id));
        assert!(!discussion_folders::load(&tmp.path().join("folders.json"))
            .unwrap()
            .rooms
            .contains_key(&room.id));
    }
}

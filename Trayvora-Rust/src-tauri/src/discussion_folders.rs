use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{Read, Write},
    path::Path,
};
use uuid::Uuid;

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct FolderTree {
    pub revision: u64,
    pub folders: BTreeMap<String, Folder>,
    pub rooms: BTreeMap<String, String>,
    pub legacy_applied: LegacyApplied,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub teams: BTreeMap<String, serde_json::Value>,
}
/// Durable import acknowledgements also act as tombstones for user removals/moves to root.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LegacyApplied {
    pub folders: BTreeSet<String>,
    pub rooms: BTreeSet<String>,
    pub conflicts: BTreeSet<String>,
}
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Folder {
    pub name: String,
    pub parent: Option<String>,
    pub collapsed: bool,
    /// The working folder of every discussion in this folder (and in folders below it without
    /// their own) that has not chosen one itself.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ItemKind {
    Folder,
    Session,
}
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub kind: ItemKind,
    pub id: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeletePlan {
    pub root: String,
    pub revision: u64,
    pub folders: BTreeSet<String>,
    pub rooms: BTreeSet<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct VisibleRow {
    kind: ItemKind,
    id: String,
    label: String,
    depth: usize,
    parent: Option<String>,
    collapsed: bool,
    /// A folder's own workspace.
    #[serde(skip_serializing_if = "Option::is_none")]
    workspace: Option<String>,
}

pub(crate) fn search_query(query: &str) -> Result<String, String> {
    let query = query.trim();
    if query.chars().count() > 200 {
        return Err("Enter up to 200 characters to search discussions.".into());
    }
    Ok(query.to_lowercase())
}

pub(crate) fn matches_session(session: &crate::storage::Session, query: &str) -> bool {
    session.title.to_lowercase().contains(query)
        || session
            .messages
            .iter()
            .any(|message| message.content.to_lowercase().contains(query))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RowIndex {
    pub id: String,
    pub title: String,
    pub updated_at: u64,
}
pub(crate) fn visible_rows(
    layout: &FolderTree,
    sessions: Vec<crate::storage::Session>,
    query: &str,
) -> Vec<VisibleRow> {
    let index = sessions
        .into_iter()
        .filter(|s| query.is_empty() || matches_session(s, query))
        .map(|s| RowIndex {
            id: s.id,
            title: s.title,
            updated_at: s.updated_at,
        })
        .collect();
    rows_from_index(layout, index, query)
}
pub(crate) fn rows_from_index(
    layout: &FolderTree,
    mut sessions: Vec<RowIndex>,
    query: &str,
) -> Vec<VisibleRow> {
    fn parent<'a>(layout: &FolderTree, folder: Option<&'a str>) -> Option<&'a str> {
        folder.filter(|id| layout.folders.contains_key(*id))
    }
    let mut children: BTreeMap<Option<&str>, Vec<(&str, &Folder)>> = BTreeMap::new();
    for (id, folder) in &layout.folders {
        children
            .entry(parent(layout, folder.parent.as_deref()))
            .or_default()
            .push((id, folder));
    }
    for folders in children.values_mut() {
        folders.sort_by_cached_key(|(_, folder)| folder.name.to_lowercase());
    }
    sessions.sort_by(|a, b| {
        b.updated_at
            .cmp(&a.updated_at)
            .then_with(|| a.id.cmp(&b.id))
    });
    let mut rooms: BTreeMap<Option<&str>, Vec<RowIndex>> = BTreeMap::new();
    let mut matches = BTreeSet::new();
    fn include_ancestors<'a>(
        layout: &'a FolderTree,
        mut current: Option<&'a str>,
        matches: &mut BTreeSet<String>,
    ) {
        while let Some(id) = current {
            if !matches.insert(id.to_owned()) {
                break;
            }
            current = layout
                .folders
                .get(id)
                .and_then(|folder| parent(layout, folder.parent.as_deref()));
        }
    }
    for (id, folder) in &layout.folders {
        if !query.is_empty() && folder.name.to_lowercase().contains(query) {
            include_ancestors(layout, Some(id), &mut matches);
        }
    }
    for session in sessions {
        {
            let folder = parent(layout, layout.rooms.get(&session.id).map(String::as_str));
            if !query.is_empty() {
                include_ancestors(layout, folder, &mut matches);
            }
            rooms.entry(folder).or_default().push(session);
        }
    }

    let mut output = Vec::new();
    let mut stack = vec![(None, 0, false)];
    let mut emitted = BTreeSet::new();
    while let Some((container, depth, emit_rooms)) = stack.pop() {
        if emit_rooms {
            if let Some(sessions) = rooms.remove(&container) {
                output.extend(sessions.into_iter().map(|session| VisibleRow {
                    kind: ItemKind::Session,
                    id: session.id,
                    label: session.title,
                    depth,
                    parent: container.map(str::to_owned),
                    collapsed: false,
                    workspace: None,
                }));
            }
            continue;
        }
        if let Some(id) = container {
            if !emitted.insert(id) || (!query.is_empty() && !matches.contains(id)) {
                continue;
            }
            let folder = &layout.folders[id];
            output.push(VisibleRow {
                kind: ItemKind::Folder,
                id: id.to_owned(),
                label: folder.name.clone(),
                depth: depth - 1,
                parent: parent(layout, folder.parent.as_deref()).map(str::to_owned),
                collapsed: folder.collapsed,
                workspace: folder.workspace.clone(),
            });
            if folder.collapsed && query.is_empty() {
                continue;
            }
        }
        stack.push((container, depth, true));
        if let Some(folders) = children.get(&container) {
            for (id, _) in folders.iter().rev() {
                stack.push((Some(*id), depth + 1, false));
            }
        }
    }
    output
}

fn valid_id(id: &str) -> bool {
    Uuid::parse_str(id).is_ok_and(|id| !id.is_nil())
}
fn name(value: &str) -> Result<String, String> {
    let value = value.trim();
    if value.is_empty() || value.chars().count() > 200 || value.chars().any(char::is_control) {
        return Err("Enter a folder name of 1 to 200 characters.".into());
    }
    Ok(value.to_owned())
}
impl FolderTree {
    pub fn normalize(self, sessions: &BTreeSet<String>) -> Self {
        let mut tree = Self {
            revision: self.revision,
            legacy_applied: LegacyApplied {
                folders: self
                    .legacy_applied
                    .folders
                    .into_iter()
                    .filter(|id| valid_id(id))
                    .collect(),
                rooms: self
                    .legacy_applied
                    .rooms
                    .into_iter()
                    .filter(|id| valid_id(id))
                    .collect(),
                conflicts: self
                    .legacy_applied
                    .conflicts
                    .into_iter()
                    .filter(|id| valid_id(id))
                    .collect(),
            },
            ..Self::default()
        };
        loop {
            let mut added = false;
            for (id, folder) in &self.folders {
                if tree.folders.contains_key(id) || !valid_id(id) {
                    continue;
                }
                if folder
                    .parent
                    .as_ref()
                    .is_some_and(|parent| !tree.folders.contains_key(parent))
                {
                    continue;
                }
                let Ok(label) = name(&folder.name) else {
                    continue;
                };
                if tree.name_taken(&folder.parent, &label, None) {
                    continue;
                }
                tree.folders.insert(
                    id.clone(),
                    Folder {
                        name: label,
                        ..folder.clone()
                    },
                );
                added = true;
            }
            if !added {
                break;
            }
        }
        tree.teams = self
            .teams
            .into_iter()
            .filter(|(id, _)| tree.folders.contains_key(id))
            .collect();
        tree.rooms = self
            .rooms
            .into_iter()
            .filter(|(session, folder)| {
                valid_id(session) && sessions.contains(session) && tree.folders.contains_key(folder)
            })
            .collect();
        tree
    }
    pub fn merge_legacy_placement(
        &mut self,
        placement: &crate::legacy_import::Placement,
        sessions: &BTreeSet<String>,
    ) -> Result<(), String> {
        if !valid_id(&placement.root_id)
            || !placement.folders.contains_key(&placement.root_id)
            || placement.folders.len() + placement.rooms.len() > 20_000
        {
            return Err("Invalid imported organizer placement.".into());
        }
        for (id, folder) in &placement.folders {
            if !valid_id(id)
                || name(&folder.name).is_err()
                || folder
                    .parent
                    .as_ref()
                    .is_some_and(|p| !placement.folders.contains_key(p))
                || (id == &placement.root_id && folder.parent.is_some())
            {
                return Err("Invalid imported folder placement.".into());
            }
        }
        if placement
            .rooms
            .iter()
            .any(|(id, parent)| !valid_id(id) || !placement.folders.contains_key(parent))
        {
            return Err("Invalid imported room placement.".into());
        }
        // Work on a candidate so malformed cycles or revision overflow never half-apply.
        let mut next = self.clone();
        let mut pending = placement.folders.clone();
        let mut resolved = BTreeSet::new();
        while !pending.is_empty() {
            let ready: Vec<_> = pending
                .iter()
                .filter(|(_, f)| f.parent.as_ref().is_none_or(|p| resolved.contains(p)))
                .map(|(id, _)| id.clone())
                .collect();
            if ready.is_empty() {
                return Err("Imported folder placement contains a cycle.".into());
            }
            for id in ready {
                let folder = pending.remove(&id).unwrap();
                resolved.insert(id.clone());
                if next.legacy_applied.folders.contains(&id) {
                    continue;
                }
                next.legacy_applied.folders.insert(id.clone());
                if next.folders.contains_key(&id) {
                    next.legacy_applied.conflicts.insert(id);
                    continue;
                }
                let trusted = |id: &String, tree: &Self| {
                    tree.folders.contains_key(id)
                        && tree.legacy_applied.folders.contains(id)
                        && !tree.legacy_applied.conflicts.contains(id)
                };
                let parent = folder.parent.filter(|p| trusted(p, &next)).or_else(|| {
                    (id != placement.root_id && trusted(&placement.root_id, &next))
                        .then(|| placement.root_id.clone())
                });
                let base = name(&folder.name)?;
                let mut label = base.clone();
                let mut suffix = 2;
                while next.name_taken(&parent, &label, None) {
                    let tail = format!(" ({suffix})");
                    let limit = 200 - tail.chars().count();
                    label = format!("{}{}", base.chars().take(limit).collect::<String>(), tail);
                    suffix += 1;
                }
                next.folders.insert(
                    id,
                    Folder {
                        name: label,
                        parent,
                        collapsed: folder.collapsed,
                        workspace: folder.workspace.clone(),
                    },
                );
            }
        }
        for (id, parent) in &placement.rooms {
            if !sessions.contains(id) || next.legacy_applied.rooms.contains(id) {
                continue;
            }
            next.legacy_applied.rooms.insert(id.clone());
            if next.rooms.contains_key(id) {
                continue;
            }
            let trusted = |id: &String| {
                next.folders.contains_key(id)
                    && next.legacy_applied.folders.contains(id)
                    && !next.legacy_applied.conflicts.contains(id)
            };
            let parent = if trusted(parent) {
                Some(parent.clone())
            } else if trusted(&placement.root_id) {
                Some(placement.root_id.clone())
            } else {
                None
            };
            if let Some(parent) = parent {
                next.rooms.insert(id.clone(), parent);
            }
        }
        if next != *self {
            next.bump()?;
            *self = next;
        }
        Ok(())
    }
    pub(crate) fn bump(&mut self) -> Result<(), String> {
        self.revision = self
            .revision
            .checked_add(1)
            .ok_or("Folder revision overflow.")?;
        Ok(())
    }
    fn destination(&self, parent: &Option<String>) -> Result<(), String> {
        if parent
            .as_ref()
            .is_some_and(|parent| !valid_id(parent) || !self.folders.contains_key(parent))
        {
            return Err("The destination folder no longer exists.".into());
        }
        Ok(())
    }
    fn name_taken(&self, parent: &Option<String>, label: &str, except: Option<&str>) -> bool {
        self.folders.iter().any(|(id, folder)| {
            Some(id.as_str()) != except
                && &folder.parent == parent
                && folder.name.to_lowercase() == label.to_lowercase()
        })
    }
    fn ancestors(&self, parent: &Option<String>) -> BTreeSet<String> {
        let mut result = BTreeSet::new();
        let mut current = parent.clone();
        while let Some(id) = current {
            if !result.insert(id.clone()) {
                break;
            }
            current = self
                .folders
                .get(&id)
                .and_then(|folder| folder.parent.clone());
        }
        result
    }
    pub fn add(&mut self, label: &str, parent: Option<String>) -> Result<String, String> {
        self.destination(&parent)?;
        let label = name(label)?;
        if self.name_taken(&parent, &label, None) {
            return Err("A folder with this name already exists here.".into());
        }
        self.bump()?;
        for ancestor in self.ancestors(&parent) {
            self.folders.get_mut(&ancestor).unwrap().collapsed = false;
        }
        let id = Uuid::new_v4().to_string();
        self.folders.insert(
            id.clone(),
            Folder {
                name: label,
                parent,
                collapsed: false,
                workspace: None,
            },
        );
        Ok(id)
    }
    pub fn rename(&mut self, id: &str, label: &str) -> Result<(), String> {
        let folder = self.folders.get(id).ok_or("Folder not found.")?;
        let label = name(label)?;
        if self.name_taken(&folder.parent, &label, Some(id)) {
            return Err("A folder with this name already exists here.".into());
        }
        if folder.name == label {
            return Ok(());
        }
        self.bump()?;
        self.folders.get_mut(id).unwrap().name = label;
        Ok(())
    }
    pub fn collapse(&mut self, id: &str, collapsed: bool) -> Result<(), String> {
        let folder = self.folders.get(id).ok_or("Folder not found.")?;
        if folder.collapsed == collapsed {
            return Ok(());
        }
        self.bump()?;
        self.folders.get_mut(id).unwrap().collapsed = collapsed;
        Ok(())
    }
    pub fn assign(&mut self, session: &str, parent: Option<String>) -> Result<(), String> {
        self.move_items(
            &[Item {
                kind: ItemKind::Session,
                id: session.into(),
            }],
            parent,
        )
    }
    pub fn move_items(
        &mut self,
        items: &[Item],
        destination: Option<String>,
    ) -> Result<(), String> {
        self.destination(&destination)?;
        let selected: BTreeSet<String> = items
            .iter()
            .filter(|item| item.kind == ItemKind::Folder)
            .map(|item| item.id.clone())
            .collect();
        let mut top = BTreeSet::new();
        for item in items {
            if !valid_id(&item.id) {
                return Err("Invalid folder or session ID.".into());
            }
            let parent = match item.kind {
                ItemKind::Folder => self
                    .folders
                    .get(&item.id)
                    .ok_or("Folder not found.")?
                    .parent
                    .clone(),
                ItemKind::Session => self.rooms.get(&item.id).cloned(),
            };
            if self.ancestors(&parent).is_disjoint(&selected) {
                top.insert(item.clone());
            }
        }
        let path = self.ancestors(&destination);
        let mut names: BTreeSet<String> = self
            .folders
            .iter()
            .filter(|(_, folder)| folder.parent == destination)
            .map(|(_, folder)| folder.name.to_lowercase())
            .collect();
        for item in &top {
            if item.kind == ItemKind::Folder {
                let folder = &self.folders[&item.id];
                if path.contains(&item.id) {
                    return Err("A folder cannot be moved into itself or its descendants.".into());
                }
                if folder.parent != destination && !names.insert(folder.name.to_lowercase()) {
                    return Err("The destination contains a folder with this name.".into());
                }
            }
        }
        let mut next = self.clone();
        for id in path {
            next.folders.get_mut(&id).unwrap().collapsed = false;
        }
        for item in top {
            match item.kind {
                ItemKind::Folder => {
                    next.folders.get_mut(&item.id).unwrap().parent = destination.clone()
                }
                ItemKind::Session => {
                    if let Some(folder) = &destination {
                        next.rooms.insert(item.id, folder.clone());
                    } else {
                        next.rooms.remove(&item.id);
                    }
                }
            }
        }
        if &next != self {
            next.bump()?;
            *self = next;
        }
        Ok(())
    }
    pub fn remove_only(&mut self, id: &str) -> Result<(), String> {
        let removed = self.folders.get(id).cloned().ok_or("Folder not found.")?;
        let mut next = self.clone();
        next.folders.remove(id);
        next.teams.remove(id);
        let children: Vec<String> = next
            .folders
            .iter()
            .filter(|(_, folder)| folder.parent.as_deref() == Some(id))
            .map(|(id, _)| id.clone())
            .collect();
        for child in children {
            let original = next.folders[&child].name.clone();
            let mut label = original.clone();
            let mut suffix = 2;
            while next.name_taken(&removed.parent, &label, Some(&child)) {
                label = format!("{original} ({suffix})");
                suffix += 1;
            }
            let folder = next.folders.get_mut(&child).unwrap();
            folder.name = label;
            folder.parent = removed.parent.clone();
        }
        for folder in next.rooms.values_mut() {
            if folder == id {
                *folder = removed.parent.clone().unwrap_or_default();
            }
        }
        next.rooms.retain(|_, folder| !folder.is_empty());
        next.bump()?;
        *self = next;
        Ok(())
    }
    pub fn plan_subtree(&self, id: &str) -> Result<DeletePlan, String> {
        if !self.folders.contains_key(id) {
            return Err("Folder not found.".into());
        }
        let folders: BTreeSet<String> = self
            .folders
            .keys()
            .filter(|folder| self.ancestors(&Some((*folder).clone())).contains(id))
            .cloned()
            .collect();
        let rooms = self
            .rooms
            .iter()
            .filter(|(_, folder)| folders.contains(*folder))
            .map(|(session, _)| session.clone())
            .collect();
        Ok(DeletePlan {
            root: id.into(),
            revision: self.revision,
            folders,
            rooms,
        })
    }
    pub fn remove_subtree(&mut self, plan: &DeletePlan) -> Result<(), String> {
        if self.plan_subtree(&plan.root)? != *plan {
            return Err("This folder changed. Review its contents before deleting.".into());
        }
        self.bump()?;
        self.folders.retain(|id, _| !plan.folders.contains(id));
        self.teams.retain(|id, _| !plan.folders.contains(id));
        self.rooms
            .retain(|_, folder| !plan.folders.contains(folder));
        Ok(())
    }
}

pub fn load(path: &Path) -> Result<FolderTree, String> {
    const LIMIT: u64 = 2 * 1024 * 1024;
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(FolderTree::default())
        }
        Err(error) => return Err(error.to_string()),
    };
    let mut bytes = Vec::new();
    file.take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() as u64 > LIMIT {
        return Err("Folder layout exceeds the 2 MiB limit.".into());
    }
    serde_json::from_slice(&bytes).map_err(|error| format!("Could not read folder layout: {error}"))
}
pub fn save(path: &Path, tree: &FolderTree) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or("Folder layout has no parent directory.")?;
    fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    let bytes = serde_json::to_vec_pretty(tree).map_err(|error| error.to_string())?;
    if bytes.len() > 2 * 1024 * 1024 {
        return Err("Folder layout exceeds the 2 MiB limit.".into());
    }
    let temporary = path.with_extension(format!("{}.tmp", Uuid::new_v4()));
    let result = (|| {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
            .map_err(|error| error.to_string())?;
        file.write_all(&bytes).map_err(|error| error.to_string())?;
        file.sync_all().map_err(|error| error.to_string())?;
        drop(file);
        fs::rename(&temporary, path).map_err(|error| error.to_string())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn projects_nested_matches_even_through_collapsed_folders() {
        let scratch = tempfile::tempdir().unwrap();
        let store = crate::storage::Store::new(scratch.path().to_owned()).unwrap();
        let mut layout = FolderTree::default();
        let folder = layout.add("Zebra", None).unwrap();
        let child = layout.add("Nested", Some(folder.clone())).unwrap();
        let first = layout.add("alpha", None).unwrap();
        let mut hidden = store.create_session("Hidden".into(), None).unwrap();
        hidden.messages.push(crate::message(
            "assistant",
            "claude",
            "Русский ответ".into(),
            "complete",
        ));
        layout.assign(&hidden.id, Some(child.clone())).unwrap();
        layout.collapse(&folder, true).unwrap();
        let root = store.create_session("Unrelated".into(), None).unwrap();
        let inputs = vec![hidden.clone(), root];
        let browse = visible_rows(&layout, inputs.clone(), "");
        assert_eq!(
            browse
                .iter()
                .map(|row| row.id.as_str())
                .take(2)
                .collect::<Vec<_>>(),
            vec![first.as_str(), folder.as_str()]
        );
        assert!(!browse.iter().any(|row| row.id == hidden.id));
        let search = visible_rows(&layout, inputs, &search_query(" РУССКИЙ ").unwrap());
        assert_eq!(
            search.iter().map(|row| row.depth).collect::<Vec<_>>(),
            vec![0, 1, 2]
        );
        assert_eq!(search[2].id, hidden.id);
        assert_eq!(search[2].parent.as_deref(), Some(child.as_str()));
        assert!(search[0].collapsed);
    }

    #[test]
    fn the_nearest_folder_workspace_is_inherited_and_survives_a_reload() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("folders.json");
        let mut tree = FolderTree::default();
        let outer = tree.add("Outer", None).unwrap();
        let inner = tree.add("Inner", Some(outer.clone())).unwrap();
        let room = Uuid::new_v4().to_string();
        tree.assign(&room, Some(inner.clone())).unwrap();
        let resolve = |t: &FolderTree, id: &str| effective_workspace(t, id, None).unwrap().path;
        assert_eq!(resolve(&tree, &room), None);
        tree.set_workspace(&outer, Some("D:\\outer".into()))
            .unwrap();
        assert_eq!(resolve(&tree, &room).as_deref(), Some("D:\\outer"));
        tree.set_workspace(&inner, Some("D:\\inner".into()))
            .unwrap();
        assert_eq!(resolve(&tree, &room).as_deref(), Some("D:\\inner"));
        assert_eq!(resolve(&tree, "not-in-a-folder"), None);
        // Removing the inner folder moves the discussion up, to the outer workspace.
        let mut removed = tree.clone();
        removed.remove_only(&inner).unwrap();
        assert_eq!(resolve(&removed, &room).as_deref(), Some("D:\\outer"));
        save(&path, &tree).unwrap();
        let loaded = load(&path).unwrap();
        assert_eq!(
            loaded.folders[&inner].workspace.as_deref(),
            Some("D:\\inner")
        );
    }

    #[test]
    fn batch_move_omits_selected_descendants_and_rejects_cycles() {
        let mut tree = FolderTree::default();
        let parent = tree.add("Parent", None).unwrap();
        let child = tree.add("Child", Some(parent.clone())).unwrap();
        let room = Uuid::new_v4().to_string();
        tree.assign(&room, Some(child.clone())).unwrap();
        assert!(tree
            .move_items(
                &[Item {
                    kind: ItemKind::Folder,
                    id: parent.clone()
                }],
                Some(child.clone())
            )
            .is_err());
        tree.move_items(
            &[
                Item {
                    kind: ItemKind::Folder,
                    id: child.clone(),
                },
                Item {
                    kind: ItemKind::Session,
                    id: room.clone(),
                },
            ],
            None,
        )
        .unwrap();
        assert_eq!(tree.rooms[&room], child);
        assert_eq!(tree.folders[&child].parent, None);
    }
    #[test]
    fn remove_only_reparents_and_disambiguates_siblings() {
        let mut tree = FolderTree::default();
        let removed = tree.add("Outer", None).unwrap();
        tree.add("Work", None).unwrap();
        let child = tree.add("Work", Some(removed.clone())).unwrap();
        let room = Uuid::new_v4().to_string();
        tree.assign(&room, Some(removed.clone())).unwrap();
        tree.remove_only(&removed).unwrap();
        assert_eq!(tree.folders[&child].name, "Work (2)");
        assert!(!tree.rooms.contains_key(&room));
    }
    #[test]
    fn stale_recursive_plan_cannot_delete_new_contents() {
        let mut tree = FolderTree::default();
        let root = tree.add("Root", None).unwrap();
        let plan = tree.plan_subtree(&root).unwrap();
        tree.add("New", Some(root.clone())).unwrap();
        assert!(tree.remove_subtree(&plan).is_err());
        tree.remove_subtree(&tree.plan_subtree(&root).unwrap())
            .unwrap();
        assert!(tree.folders.is_empty());
    }
    #[test]
    fn persisted_layout_normalizes_cycles_and_missing_sessions() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("folders.json");
        let mut tree = FolderTree::default();
        let root = tree.add("Root", None).unwrap();
        tree.collapse(&root, true).unwrap();
        let cycle = Uuid::new_v4().to_string();
        tree.folders.insert(
            cycle.clone(),
            Folder {
                name: "Cycle".into(),
                parent: Some(cycle.clone()),
                collapsed: false,
                workspace: None,
            },
        );
        tree.rooms.insert(Uuid::new_v4().to_string(), root.clone());
        save(&path, &tree).unwrap();
        let normalized = load(&path).unwrap().normalize(&BTreeSet::new());
        assert_eq!(normalized.folders.len(), 1);
        assert!(normalized.folders[&root].collapsed);
        assert!(normalized.rooms.is_empty());
        assert!(normalized.clone().add("root", None).is_err());
    }
}

#[cfg(test)]
mod legacy_merge_tests {
    use super::*;
    use crate::legacy_import::Placement;
    fn placement() -> (Placement, String, String) {
        let root = Uuid::new_v4().to_string();
        let child = Uuid::new_v4().to_string();
        let room = Uuid::new_v4().to_string();
        let folders = BTreeMap::from([
            (
                root.clone(),
                Folder {
                    name: "Imported Trayvora".into(),
                    parent: None,
                    collapsed: false,
                    workspace: None,
                },
            ),
            (
                child.clone(),
                Folder {
                    name: "Nested".into(),
                    parent: Some(root.clone()),
                    collapsed: true,
                    workspace: None,
                },
            ),
        ]);
        (
            Placement {
                root_id: root,
                folders,
                rooms: BTreeMap::from([(room.clone(), child.clone())]),
            },
            child,
            room,
        )
    }
    #[test]
    fn repeated_import_preserves_user_changes_and_moves_to_root() {
        let (p, child, room) = placement();
        let sessions = BTreeSet::from([room.clone()]);
        let mut tree = FolderTree::default();
        tree.merge_legacy_placement(&p, &sessions).unwrap();
        tree.rename(&child, "Renamed").unwrap();
        tree.assign(&room, None).unwrap();
        let revision = tree.revision;
        let persisted = serde_json::to_vec(&tree).unwrap();
        let mut tree: FolderTree = serde_json::from_slice(&persisted).unwrap();
        tree = tree.normalize(&sessions);
        tree.merge_legacy_placement(&p, &sessions).unwrap();
        assert_eq!(tree.folders[&child].name, "Renamed");
        assert!(!tree.rooms.contains_key(&room));
        assert_eq!(tree.revision, revision);
    }
    #[test]
    fn removed_folder_is_not_resurrected_and_new_room_falls_back() {
        let (mut p, child, room) = placement();
        let mut sessions = BTreeSet::from([room.clone()]);
        let mut tree = FolderTree::default();
        tree.merge_legacy_placement(&p, &sessions).unwrap();
        tree.remove_only(&child).unwrap();
        let new_room = Uuid::new_v4().to_string();
        sessions.insert(new_room.clone());
        p.rooms.insert(new_room.clone(), child.clone());
        tree.merge_legacy_placement(&p, &sessions).unwrap();
        assert!(!tree.folders.contains_key(&child));
        assert_eq!(tree.rooms[&new_room], p.root_id);
        tree.remove_only(&p.root_id).unwrap();
        let other = Uuid::new_v4().to_string();
        sessions.insert(other.clone());
        p.rooms.insert(other.clone(), child);
        tree.merge_legacy_placement(&p, &sessions).unwrap();
        assert!(!tree.folders.contains_key(&p.root_id));
        assert!(!tree.rooms.contains_key(&other));
    }
    #[test]
    fn suffixes_names_preserves_unknown_ids_and_existing_room_assignment() {
        let (p, child, room) = placement();
        let sessions = BTreeSet::from([room.clone()]);
        let mut tree = FolderTree::default();
        let existing = tree.add("Imported Trayvora", None).unwrap();
        tree.rooms.insert(room.clone(), existing.clone());
        tree.merge_legacy_placement(&p, &sessions).unwrap();
        assert_eq!(tree.folders[&p.root_id].name, "Imported Trayvora (2)");
        assert_eq!(tree.rooms[&room], existing);
        let (p2, child2, room2) = placement();
        tree.folders.insert(
            child2.clone(),
            Folder {
                name: "User-owned".into(),
                parent: None,
                collapsed: false,
                workspace: None,
            },
        );
        tree.merge_legacy_placement(&p2, &BTreeSet::from([room2.clone()]))
            .unwrap();
        assert_eq!(tree.folders[&child2].name, "User-owned");
        assert_eq!(tree.rooms[&room2], p2.root_id);
        assert!(tree.folders.contains_key(&child));
    }
    #[test]
    fn absent_sessions_are_not_acknowledged_and_malformed_cycle_is_atomic() {
        let (mut p, child, room) = placement();
        let mut tree = FolderTree::default();
        tree.merge_legacy_placement(&p, &BTreeSet::new()).unwrap();
        assert!(!tree.legacy_applied.rooms.contains(&room));
        tree.merge_legacy_placement(&p, &BTreeSet::from([room.clone()]))
            .unwrap();
        assert!(tree.rooms.contains_key(&room));
        p.folders.get_mut(&p.root_id).unwrap().parent = Some(child);
        let before = tree.clone();
        assert!(tree
            .merge_legacy_placement(&p, &BTreeSet::from([room]))
            .is_err());
        assert_eq!(tree, before);
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EffectiveWorkspace {
    pub path: Option<String>,
    pub origin: String,
    pub folder_id: Option<String>,
    pub folder_name: Option<String>,
}

/// Resolve dynamically so moving a discussion or any ancestor changes inheritance.
pub fn effective_workspace(
    tree: &FolderTree,
    session_id: &str,
    explicit: Option<&str>,
) -> Result<EffectiveWorkspace, String> {
    if let Some(path) = explicit {
        return Ok(EffectiveWorkspace {
            path: Some(path.into()),
            origin: "chat".into(),
            folder_id: None,
            folder_name: None,
        });
    }
    let mut current = tree.rooms.get(session_id).cloned();
    let mut visited = BTreeSet::new();
    while let Some(id) = current {
        if !visited.insert(id.clone()) {
            return Err("Folder hierarchy contains a cycle.".into());
        }
        let folder = tree
            .folders
            .get(&id)
            .ok_or("Discussion folder no longer exists.")?;
        if let Some(path) = &folder.workspace {
            return Ok(EffectiveWorkspace {
                path: Some(path.clone()),
                origin: "folder".into(),
                folder_id: Some(id),
                folder_name: Some(folder.name.clone()),
            });
        }
        current = folder.parent.clone();
    }
    Ok(EffectiveWorkspace {
        path: None,
        origin: "none".into(),
        folder_id: None,
        folder_name: None,
    })
}

impl FolderTree {
    pub fn set_workspace(&mut self, id: &str, workspace: Option<String>) -> Result<(), String> {
        let folder = self.folders.get(id).ok_or("Folder not found.")?;
        if folder.workspace == workspace {
            return Ok(());
        }
        self.bump()?;
        self.folders.get_mut(id).unwrap().workspace = workspace;
        Ok(())
    }
}

#[cfg(test)]
mod workspace_inheritance_tests {
    use super::*;
    fn fixture() -> FolderTree {
        let mut tree = FolderTree::default();
        tree.folders.insert(
            "root".into(),
            Folder {
                name: "Project".into(),
                workspace: Some("project".into()),
                ..Folder::default()
            },
        );
        tree.folders.insert(
            "child".into(),
            Folder {
                name: "Child".into(),
                parent: Some("root".into()),
                ..Folder::default()
            },
        );
        tree.rooms.insert("chat".into(), "child".into());
        tree
    }
    #[test]
    fn nearest_override_reset_and_moves_are_dynamic() {
        let mut tree = fixture();
        let resolve = |t: &FolderTree| effective_workspace(t, "chat", None).unwrap();
        assert_eq!(resolve(&tree).folder_id.as_deref(), Some("root"));
        tree.set_workspace("child", Some("near".into())).unwrap();
        assert_eq!(resolve(&tree).path.as_deref(), Some("near"));
        assert_eq!(
            effective_workspace(&tree, "chat", Some("explicit"))
                .unwrap()
                .origin,
            "chat"
        );
        tree.set_workspace("child", None).unwrap();
        assert_eq!(resolve(&tree).path.as_deref(), Some("project"));
        tree.folders.get_mut("child").unwrap().parent = None;
        assert_eq!(resolve(&tree).origin, "none");
        tree.rooms.insert("chat".into(), "root".into());
        assert_eq!(resolve(&tree).path.as_deref(), Some("project"));
    }
    #[test]
    fn broken_hierarchy_fails_closed() {
        let mut tree = fixture();
        tree.folders.get_mut("child").unwrap().parent = Some("child".into());
        assert!(effective_workspace(&tree, "chat", None).is_err());
        tree.rooms.insert("chat".into(), "missing".into());
        assert!(effective_workspace(&tree, "chat", None).is_err());
    }
    #[test]
    fn old_folder_json_defaults_to_inheritance() {
        let folder: Folder =
            serde_json::from_str(r#"{"name":"Old","parent":null,"collapsed":false}"#).unwrap();
        assert_eq!(folder.workspace, None);
        let mut tree = fixture();
        let revision = tree.revision;
        tree.set_workspace("child", None).unwrap();
        assert_eq!(tree.revision, revision);
    }
}

//! Tab identity and saved state travel together, including across a reorder.
use crate::config::ClosedTab;
use crate::ids::IdGen;
use std::ops::{Index, IndexMut};
use std::path::Path;

pub use crate::model::TabId;

#[derive(Clone, Debug)]
pub struct TabRecord {
    pub id: TabId,
    pub generation: u64,
    pub path: String,
    pub snapshot: Option<ClosedTab>,
    /// Deepest visited location on the current breadcrumb branch.
    pub breadcrumb_path: String,
}

fn is_ancestor_or_same(ancestor: &str, descendant: &str) -> bool {
    if ancestor == "This PC" {
        return true;
    }

    let portable_ancestor = crate::portable_devices::parse_location_key(ancestor)
        .zip(crate::portable_devices::parse_location_key(descendant))
        .is_some_and(|(ancestor, descendant)| {
            ancestor.device_id == descendant.device_id
                && (ancestor.object_id == descendant.object_id
                    || descendant
                        .ancestors
                        .iter()
                        .any(|item| item.object_id == ancestor.object_id))
        });
    if portable_ancestor {
        return true;
    }

    if let Some(server) = crate::fs::unc_server_path(Path::new(ancestor)) {
        let server = server.to_string_lossy().to_lowercase();
        let descendant = descendant.replace('/', "\\").to_lowercase();
        if descendant == server || descendant.starts_with(&format!("{server}\\")) {
            return true;
        }
    }

    crate::cloud_sync::path_is_within(Path::new(descendant), Path::new(ancestor))
}

fn restored_breadcrumb_path(path: &str, breadcrumb_path: Option<&str>) -> Option<String> {
    let breadcrumb_path = breadcrumb_path?;
    (!path.eq_ignore_ascii_case(breadcrumb_path) && is_ancestor_or_same(path, breadcrumb_path))
        .then(|| breadcrumb_path.to_string())
}

/// Resume a saved tab at its remembered descendant, if its active path was
/// left at an ancestor. Explicit navigation during a session still uses the
/// chosen ancestor; this only applies while restoring a snapshot.
pub fn resume_snapshot(snapshot: &mut ClosedTab) -> String {
    let Some(path) = restored_breadcrumb_path(&snapshot.path, snapshot.breadcrumb_path.as_deref())
    else {
        return snapshot.path.clone();
    };

    snapshot.path = path.clone();
    snapshot.breadcrumb_path = Some(path.clone());
    snapshot.selected_names.clear();
    snapshot.selection_anchor_name = None;
    snapshot.preview_name = None;
    snapshot.column_selection_parent = None;
    snapshot.column_selected_paths.clear();
    snapshot.column_selection_anchor = None;
    snapshot.expanded_tree_dirs.clear();
    snapshot.tree_selected_paths.clear();
    snapshot.tree_selection_anchor = None;

    if snapshot.history.is_empty() {
        snapshot.history.push(path.clone());
        snapshot.history_idx = Some(0);
    } else if let Some(index) = snapshot
        .history
        .iter()
        .rposition(|location| location.eq_ignore_ascii_case(&path))
    {
        snapshot.history_idx = Some(index);
    } else {
        let index = snapshot
            .history_idx
            .unwrap_or(snapshot.history.len().saturating_sub(1))
            .min(snapshot.history.len() - 1);
        snapshot.history.truncate(index + 1);
        snapshot.history.push(path.clone());
        snapshot.history_idx = Some(snapshot.history.len() - 1);
    }

    path
}

impl TabRecord {
    /// A new tab at `path`. `id` comes from the app's `IdGen<TabId>`.
    pub fn new(id: TabId, path: String) -> Self {
        Self {
            id,
            generation: 0,
            breadcrumb_path: path.clone(),
            path,
            snapshot: None,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Tabs(Vec<TabRecord>);

impl Tabs {
    pub fn restore(
        paths: Vec<String>,
        states: Vec<Option<ClosedTab>>,
        ids: &mut IdGen<TabId>,
    ) -> Self {
        Self(
            paths
                .into_iter()
                .enumerate()
                .map(|(i, path)| {
                    let mut snapshot = states.get(i).cloned().flatten().filter(|s| s.path == path);
                    let path = snapshot.as_mut().map(resume_snapshot).unwrap_or(path);
                    TabRecord {
                        breadcrumb_path: path.clone(),
                        path,
                        snapshot,
                        id: ids.issue(),
                        generation: 0,
                    }
                })
                .collect(),
        )
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn get(&self, index: usize) -> Option<&String> {
        self.0.get(index).map(|t| &t.path)
    }
    pub fn iter(&self) -> impl Iterator<Item = &String> {
        self.0.iter().map(|t| &t.path)
    }
    pub fn paths(&self) -> Vec<String> {
        self.iter().cloned().collect()
    }
    pub fn states(&self) -> Vec<Option<ClosedTab>> {
        self.0.iter().map(|t| t.snapshot.clone()).collect()
    }
    pub fn state(&self, index: usize) -> Option<&Option<ClosedTab>> {
        self.0.get(index).map(|t| &t.snapshot)
    }
    pub fn state_mut(&mut self, index: usize) -> Option<&mut Option<ClosedTab>> {
        self.0.get_mut(index).map(|t| &mut t.snapshot)
    }
    pub fn set_location(&mut self, index: usize, path: String) {
        let tab = &mut self.0[index];
        let portable_ancestor = crate::portable_devices::parse_location_key(&path)
            .zip(crate::portable_devices::parse_location_key(
                &tab.breadcrumb_path,
            ))
            .is_some_and(|(ancestor, descendant)| {
                ancestor.device_id == descendant.device_id
                    && (ancestor.object_id == descendant.object_id
                        || descendant
                            .ancestors
                            .iter()
                            .any(|item| item.object_id == ancestor.object_id))
            });
        let ancestor = path == "This PC"
            || portable_ancestor
            || crate::fs::unc_server_path(std::path::Path::new(&path)).is_some_and(|server| {
                tab.breadcrumb_path
                    .to_lowercase()
                    .starts_with(&format!("{}\\", server.to_string_lossy().to_lowercase()))
            })
            || std::path::Path::new(&tab.breadcrumb_path)
                .ancestors()
                .any(|p| p.to_string_lossy().eq_ignore_ascii_case(&path));
        if !ancestor {
            tab.breadcrumb_path = path.clone();
        }
        tab.generation += 1;
        tab.path = path;
    }

    /// Remap open and breadcrumb paths after a directory move. Bumping the
    /// generation makes already-running tab loads stale.
    pub fn remap_paths(&mut self, mut remap: impl FnMut(&str) -> Option<String>) {
        for tab in &mut self.0 {
            let mut changed = false;
            if let Some(path) = remap(&tab.path) {
                if path != tab.path {
                    tab.path = path;
                    changed = true;
                }
            }
            if let Some(path) = remap(&tab.breadcrumb_path) {
                if path != tab.breadcrumb_path {
                    tab.breadcrumb_path = path;
                    changed = true;
                }
            }
            if changed {
                tab.generation += 1;
            }
        }
    }

    pub fn record(&self, index: usize) -> Option<&TabRecord> {
        self.0.get(index)
    }
    pub fn id(&self, index: usize) -> Option<TabId> {
        self.record(index).map(|t| t.id)
    }
    pub fn index_of(&self, id: TabId) -> Option<usize> {
        self.0.iter().position(|t| t.id == id)
    }
    /// Add a new tab at `path`.
    pub fn push(&mut self, path: String, ids: &mut IdGen<TabId>) {
        self.0.push(TabRecord::new(ids.issue(), path));
    }
    /// Add a tab that already has its identity, for example one moved from
    /// another panel.
    pub fn push_record(&mut self, tab: TabRecord) {
        self.0.push(tab);
    }
    pub fn insert_record(&mut self, index: usize, tab: TabRecord) {
        self.0.insert(index, tab);
    }
    pub fn remove(&mut self, index: usize) -> TabRecord {
        self.0.remove(index)
    }
    pub fn clear(&mut self) {
        self.0.clear();
    }
}
impl Index<usize> for Tabs {
    type Output = String;
    fn index(&self, index: usize) -> &String {
        &self.0[index].path
    }
}
impl IndexMut<usize> for Tabs {
    fn index_mut(&mut self, index: usize) -> &mut String {
        self.0[index].generation += 1;
        &mut self.0[index].path
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tabs at `paths`, with IDs from one generator as the app would issue.
    fn tabs_at(paths: Vec<String>) -> Tabs {
        Tabs::restore(paths, Vec::new(), &mut IdGen::new())
    }
    #[test]
    fn breadcrumb_branch_survives_ancestors_and_reorders_but_changes_on_siblings() {
        let mut tabs = tabs_at(vec![r"C:\parent\child".into(), r"D:\other".into()]);
        tabs.set_location(0, r"C:\parent".into());
        assert_eq!(tabs.record(0).unwrap().breadcrumb_path, r"C:\parent\child");
        let moved = tabs.remove(0);
        tabs.insert_record(1, moved);
        assert_eq!(tabs.record(1).unwrap().breadcrumb_path, r"C:\parent\child");
        tabs.set_location(1, r"C:\parent\sibling".into());
        assert_eq!(
            tabs.record(1).unwrap().breadcrumb_path,
            r"C:\parent\sibling"
        );
        assert_eq!(tabs.record(0).unwrap().breadcrumb_path, r"D:\other");
    }

    #[test]
    fn remembered_breadcrumb_is_restored_only_when_it_descends_from_saved_path() {
        assert_eq!(
            super::restored_breadcrumb_path(r"C:\parent", Some(r"C:\parent\child")),
            Some(r"C:\parent\child".into())
        );
        assert_eq!(
            super::restored_breadcrumb_path(r"C:\parent", Some(r"C:\other")),
            None
        );
        assert_eq!(
            super::restored_breadcrumb_path(r"C:\parent", Some(r"C:\parent")),
            None
        );
    }

    #[test]
    fn portable_breadcrumb_branch_survives_up_navigation_and_changes_on_sibling() {
        let root = crate::portable_devices::PortableItemRef::device_root("device", "Phone");
        let storage = root.child("storage", "Internal storage");
        let dcim = storage.child("dcim", "DCIM");
        let camera = dcim.child("camera", "Camera");
        let downloads = storage.child("downloads", "Download");
        let mut tabs = tabs_at(vec![camera.key()]);

        tabs.set_location(0, dcim.key());
        assert_eq!(tabs.record(0).unwrap().breadcrumb_path, camera.key());
        tabs.set_location(0, downloads.key());
        assert_eq!(tabs.record(0).unwrap().breadcrumb_path, downloads.key());
    }

    #[test]
    fn duplicate_paths_have_distinct_identity_and_reorders_preserve_it() {
        let mut tabs = tabs_at(vec!["C:\\same".into(), "C:\\same".into()]);
        let id = tabs.id(0).unwrap();
        assert_ne!(Some(id), tabs.id(1));
        let moved = tabs.remove(0);
        tabs.insert_record(1, moved);
        assert_eq!(tabs.index_of(id), Some(1));
        tabs[1] = "C:\\different".into();
        assert_eq!(tabs.record(1).unwrap().generation, 1);
    }

    #[test]
    fn remapping_open_paths_updates_breadcrumbs_and_stales_inflight_loads() {
        let mut tabs = tabs_at(vec![r"C:\old\child".into()]);
        let generation = tabs.record(0).unwrap().generation;
        tabs.remap_paths(|value| {
            let path = std::path::Path::new(value);
            path.strip_prefix(r"C:\old")
                .ok()
                .map(|suffix| std::path::Path::new(r"D:\new").join(suffix))
                .map(|path| path.to_string_lossy().into_owned())
        });

        let tab = tabs.record(0).unwrap();
        assert_eq!(tab.path, r"D:\new\child");
        assert_eq!(tab.breadcrumb_path, r"D:\new\child");
        assert_eq!(tab.generation, generation + 1);
    }
}

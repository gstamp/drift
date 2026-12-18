use super::*;
use crate::model::Location;

pub(super) struct PathMoveIndex<'a> {
    pub(super) moves: &'a [(PathBuf, PathBuf)],
    sources: HashMap<String, usize>,
}

impl<'a> PathMoveIndex<'a> {
    pub(super) fn new(moves: &'a [(PathBuf, PathBuf)]) -> Self {
        let sources = moves
            .iter()
            .enumerate()
            .map(|(index, (from, _))| (path_move_key(from), index))
            .collect();
        Self { moves, sources }
    }

    fn remap(&self, path: &Path) -> Option<PathBuf> {
        for ancestor in path.ancestors() {
            if let Some(index) = self.sources.get(&path_move_key(ancestor)) {
                let (from, to) = &self.moves[*index];
                return super::path_remapping::remap_path_prefix(path, from, to);
            }
        }
        None
    }
}

fn path_move_key(path: &Path) -> String {
    path.to_string_lossy()
        .replace('/', "\\")
        .to_ascii_lowercase()
}

fn remap_string_path(value: &mut String, moves: &PathMoveIndex<'_>) {
    if let Some(path) = moves.remap(Path::new(value)) {
        *value = path.to_string_lossy().into_owned();
    }
}

fn remap_item_name_for_directory(name: &mut String, directory: &Path, moves: &PathMoveIndex<'_>) {
    if let Some(path) = moves.remap(&directory.join(name.as_str())) {
        if let Some(new_name) = path.file_name() {
            *name = new_name.to_string_lossy().into_owned();
        }
    }
}

fn remap_optional_item_name_for_directory(
    name: &mut Option<String>,
    directory: &Path,
    moves: &PathMoveIndex<'_>,
) {
    if let Some(name) = name {
        remap_item_name_for_directory(name, directory, moves);
    }
}

fn remap_closed_tab_snapshot(snapshot: &mut config::ClosedTab, moves: &PathMoveIndex<'_>) {
    let old_directory = PathBuf::from(&snapshot.path);
    if snapshot.include_subfolders == Some(true) {
        for path in &mut snapshot.selected_names {
            remap_string_path(path, moves);
        }
        if let Some(path) = snapshot.selection_anchor_name.as_mut() {
            remap_string_path(path, moves);
        }
        if let Some(path) = snapshot.preview_name.as_mut() {
            remap_string_path(path, moves);
        }
    } else {
        for name in &mut snapshot.selected_names {
            remap_item_name_for_directory(name, &old_directory, moves);
        }
        remap_optional_item_name_for_directory(
            &mut snapshot.selection_anchor_name,
            &old_directory,
            moves,
        );
        remap_optional_item_name_for_directory(&mut snapshot.preview_name, &old_directory, moves);
    }
    remap_string_path(&mut snapshot.path, moves);
    if let Some(path) = snapshot.breadcrumb_path.as_mut() {
        remap_string_path(path, moves);
    }
    for path in &mut snapshot.column_selected_paths {
        remap_string_path(path, moves);
    }
    if let Some(path) = snapshot.column_selection_parent.as_mut() {
        remap_string_path(path, moves);
    }
    if let Some(path) = snapshot.column_selection_anchor.as_mut() {
        remap_string_path(path, moves);
    }
    for path in &mut snapshot.expanded_tree_dirs {
        remap_string_path(path, moves);
    }
    for path in &mut snapshot.tree_selected_paths {
        remap_string_path(path, moves);
    }
    if let Some(path) = snapshot.tree_selection_anchor.as_mut() {
        remap_string_path(path, moves);
    }
    for path in &mut snapshot.history {
        remap_string_path(path, moves);
    }
}

pub(super) fn remap_listing_refresh_states(
    states: &mut HashMap<PanelId, ListingRefreshState>,
    moves: &PathMoveIndex<'_>,
) {
    for state in states.values_mut() {
        state.directory = state
            .directory
            .as_deref()
            .map(|path| moves.remap(path).unwrap_or_else(|| path.to_path_buf()));
        state.selected_paths = state
            .selected_paths
            .iter()
            .map(|path| moves.remap(path).unwrap_or_else(|| path.clone()))
            .collect();
        state.selection_anchor_path = state
            .selection_anchor_path
            .as_deref()
            .map(|path| moves.remap(path).unwrap_or_else(|| path.to_path_buf()));
        state.preview_path = state
            .preview_path
            .as_deref()
            .map(|path| moves.remap(path).unwrap_or_else(|| path.to_path_buf()));
    }
}

/// The server path moves in finished file-history items: renames and moves
/// on a server, in the direction they now stand.
pub(super) fn server_path_moves(
    items: &[file_history::FileHistoryItem],
    applied: &[bool],
) -> Vec<crate::webdav::ServerPathMove> {
    items
        .iter()
        .zip(applied)
        .filter_map(|(item, applied)| match item {
            file_history::FileHistoryItem::Portable(change) => change.server_path_move(*applied),
            _ => None,
        })
        .collect()
}

impl Drift {
    /// Point every remembered location at or below a renamed or moved
    /// server item at its new path: panels, tabs, history, selections,
    /// recents and bookmarks.
    pub(super) fn remap_server_locations(&mut self, moves: &[crate::webdav::ServerPathMove]) {
        if moves.is_empty() {
            return;
        }
        let remap_key = |key: &str| moves.iter().find_map(|change| change.remap_key(key));
        for panel in self.panels.values_mut() {
            if let Some(key) = remap_key(&panel.current) {
                panel.current = key;
            }
            for history in &mut panel.history.entries {
                if let Some(key) = remap_key(history) {
                    *history = key;
                }
            }
            panel.tabs.remap_paths(remap_key);
            let remap_location = |location: &Location| match location {
                Location::Portable(item) => Location::Portable(
                    moves
                        .iter()
                        .find_map(|change| change.remap(item))
                        .unwrap_or_else(|| item.clone()),
                ),
                other => other.clone(),
            };
            let items: Vec<Location> = panel.selection.items().iter().map(remap_location).collect();
            let anchor = panel.selection.anchor().map(remap_location);
            panel.selection.replace(items, anchor);
        }
        self.remap_bookmarks(remap_key);
        for values in [&mut self.settings.recents, &mut self.settings.recent_items] {
            for value in values.iter_mut() {
                if let Some(key) = remap_key(value) {
                    *value = key;
                }
            }
        }
        self.save_settings();
    }

    #[cfg(test)]
    pub(super) fn remap_paths_after_moves(&mut self, moves: &[(PathBuf, PathBuf)]) {
        let moves = PathMoveIndex::new(moves);
        self.remap_paths_after_moves_with_index(&moves);
    }

    pub(super) fn remap_paths_after_moves_with_index(&mut self, moves: &PathMoveIndex<'_>) {
        if moves.moves.is_empty() {
            return;
        }
        for panel in self.panels.values_mut() {
            let previous_current_path = panel.current_path.clone();
            if let Some(path) = panel
                .current_path
                .as_deref()
                .and_then(|path| moves.remap(path))
            {
                panel.current_path = Some(path.clone());
                panel.current = path.to_string_lossy().into_owned();
            }
            if let (Some(previous), Some((name, _))) = (
                previous_current_path.as_deref(),
                panel.pending_selection.as_mut(),
            ) {
                remap_item_name_for_directory(name, previous, moves);
            }
            for history in &mut panel.history.entries {
                remap_string_path(history, moves);
            }
            panel.tabs.remap_paths(|value| {
                moves
                    .remap(Path::new(value))
                    .map(|path| path.to_string_lossy().into_owned())
            });
            for index in 0..panel.tabs.len() {
                if let Some(Some(snapshot)) = panel.tabs.state_mut(index) {
                    remap_closed_tab_snapshot(snapshot, moves);
                }
            }
            panel.column_selection_parent = panel
                .column_selection_parent
                .as_deref()
                .map(|path| moves.remap(path).unwrap_or_else(|| path.to_path_buf()));
            let remap = |location: &Location| match location {
                Location::Native(path) => {
                    Location::Native(moves.remap(path).unwrap_or_else(|| path.clone()))
                }
                other => other.clone(),
            };
            let items: Vec<Location> = panel.selection.items().iter().map(remap).collect();
            let anchor = panel.selection.anchor().map(remap);
            panel.selection.replace(items, anchor);
            panel.column_pending_first_item = panel
                .column_pending_first_item
                .as_deref()
                .map(|path| moves.remap(path).unwrap_or_else(|| path.to_path_buf()));
            if let Some(pending) = panel.listing.pending_scope_selection.as_mut() {
                for path in &mut pending.names {
                    remap_string_path(path, moves);
                }
                if let Some(path) = pending.anchor.as_mut() {
                    remap_string_path(path, moves);
                }
                if let Some(path) = pending.preview.as_mut() {
                    remap_string_path(path, moves);
                }
            }
            panel.expanded_tree_dirs = panel
                .expanded_tree_dirs
                .iter()
                .map(|path| moves.remap(path).unwrap_or_else(|| path.clone()))
                .collect();
        }
        for pending in self.session.pending_tab_restores.values_mut() {
            remap_closed_tab_snapshot(&mut pending.snapshot, moves);
        }
        self.remap_bookmarks(|value| {
            moves
                .remap(Path::new(value))
                .map(|path| path.to_string_lossy().into_owned())
        });
        for paths in [&mut self.settings.recents, &mut self.settings.recent_items] {
            for value in paths.iter_mut() {
                remap_string_path(value, moves);
            }
        }
        for closed in &mut self.settings.closed_tabs {
            remap_closed_tab_snapshot(closed, moves);
        }
        self.save_settings();
    }
}
pub(crate) fn remap_path_prefix(path: &Path, from: &Path, to: &Path) -> Option<PathBuf> {
    if !crate::cloud_sync::path_is_within(path, from) {
        return None;
    }
    let mut path_components = path.components();
    for from_component in from.components() {
        let path_component = path_components.next()?;
        if !crate::cloud_sync::path_equal(
            Path::new(path_component.as_os_str()),
            Path::new(from_component.as_os_str()),
        ) {
            return None;
        }
    }
    let mut remapped = to.to_path_buf();
    for component in path_components {
        remapped.push(component.as_os_str());
    }
    Some(remapped)
}

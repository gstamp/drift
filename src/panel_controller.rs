use super::*;
use crate::listing_sort::group_label;
use crate::model::Location;

/// Whether a grouped row can take selection: its group is not collapsed.
fn row_selectable(panel: Option<&PanelView>, entry: &FileEntry) -> bool {
    panel.is_none_or(|panel| {
        panel.view_options.view == ViewMode::Photos
            || panel.view_options.group_by == GroupBy::None
            || group_label(entry, panel.view_options.group_by)
                .is_none_or(|label| !panel.collapsed_groups.contains(&label))
    })
}

impl Drift {
    pub(super) fn panel_visible(&self, id: PanelId) -> Vec<(usize, FileEntry)> {
        self.panel_visible_refs(id)
            .into_iter()
            .map(|(index, entry)| (index, entry.clone()))
            .collect()
    }

    /// Visible rows as borrows into the dataset, in sorted order. Use this
    /// on paths that only read the rows; `panel_visible` clones them.
    pub(super) fn panel_visible_refs(&self, id: PanelId) -> Vec<(usize, &FileEntry)> {
        let mut entries = self
            .panels
            .get(&id)
            .map(|p| p.visible(&self.datasets))
            .unwrap_or_default();
        if self.settings.highlight_recents && self.settings.sort_recents_on_top {
            let current_path = self
                .panels
                .get(&id)
                .and_then(|panel| panel.current_path.as_deref());
            entries.sort_by_key(|(_, entry)| {
                row_target_path(current_path, entry)
                    .and_then(|path| {
                        recent_item_rank(&path, &self.settings.recent_items, &self.settings.recents)
                    })
                    .unwrap_or(usize::MAX)
            });
        }
        entries
    }

    /// Filtered rows without the sort, for counts and selection state (no
    /// clones, no sort).
    pub(super) fn panel_shown_rows(&self, id: PanelId) -> Vec<(usize, &FileEntry)> {
        self.panels
            .get(&id)
            .map(|p| p.shown_rows(&self.datasets))
            .unwrap_or_default()
    }

    pub(super) fn panel_tree_rows(&self, id: PanelId) -> Vec<(PathBuf, FileEntry, usize)> {
        let Some(panel) = self.panels.get(&id) else {
            return Vec::new();
        };
        let Some(root) = panel.current_path.as_deref() else {
            return Vec::new();
        };
        let mut rows = flattened_tree_rows(
            root,
            &self.datasets,
            &panel.expanded_tree_dirs,
            TreeRowsOptions {
                sort_key: panel.view_options.sort_key,
                sort_ascending: panel.view_options.sort_asc,
                folder_order: panel.view_options.folder_order,
                recent_items: &self.settings.recent_items,
                recents: &self.settings.recents,
            },
        );
        let query = panel.listing.file_query.to_lowercase();
        rows.retain(|(_, entry, _)| {
            panels::item_visible(
                entry,
                panel.listing.filter,
                panel.listing.show_files,
                panel.listing.show_folders,
                &query,
            )
        });
        rows
    }

    /// Visible rows in group order (one listing pass), borrowed. Collapsed
    /// groups stay in, so the Details layout can still count them.
    pub(super) fn panel_grouped_refs(&self, id: PanelId) -> Vec<(usize, &FileEntry)> {
        let mut rows = self.panel_visible_refs(id);
        if let Some(panel) = self.panels.get(&id) {
            if panel.view_options.view == ViewMode::Photos {
                crate::photo_layout::sort_photo_refs(&mut rows);
            } else if panel.view_options.group_by != GroupBy::None {
                rows.sort_by_key(|(_, entry)| {
                    group_label(entry, panel.view_options.group_by).unwrap_or_default()
                });
            }
        }
        rows
    }

    /// Owned copy of `panel_grouped_refs`.
    pub(super) fn panel_grouped_rows(&self, id: PanelId) -> Vec<(usize, FileEntry)> {
        self.panel_grouped_refs(id)
            .into_iter()
            .map(|(index, entry)| (index, entry.clone()))
            .collect()
    }

    /// The listing indices of `panel_grouped_refs`, owned. A key path can
    /// keep these across a state change and rebuild the rows with
    /// `rows_from_indices`, without sorting again.
    pub(super) fn grouped_indices(&self, id: PanelId) -> Vec<usize> {
        self.panel_grouped_refs(id)
            .into_iter()
            .map(|(index, _)| index)
            .collect()
    }

    /// Rebuilds `(index, row)` pairs from listing indices in the given order.
    /// No sort and no clone.
    pub(super) fn rows_from_indices(
        &self,
        id: PanelId,
        order: &[usize],
    ) -> Vec<(usize, &FileEntry)> {
        let Some(panel) = self.panels.get(&id) else {
            return Vec::new();
        };
        let entries = panel.entries(&self.datasets);
        order
            .iter()
            .filter_map(|&index| entries.get(index).map(|entry| (index, entry)))
            .collect()
    }

    /// Listing indices of the selectable rows, in `grouped` order: rows in a
    /// collapsed group are left out.
    pub(super) fn selection_order<'a>(
        &self,
        id: PanelId,
        grouped: &[(usize, &'a FileEntry)],
    ) -> Vec<(usize, &'a FileEntry)> {
        let panel = self.panels.get(&id);
        grouped
            .iter()
            .filter(|(_, entry)| row_selectable(panel, entry))
            .copied()
            .collect()
    }

    pub(super) fn panel_selection_rows(&self, id: PanelId) -> Vec<(usize, FileEntry)> {
        let panel = self.panels.get(&id);
        self.panel_grouped_refs(id)
            .into_iter()
            .filter(|(_, entry)| row_selectable(panel, entry))
            .map(|(index, entry)| (index, entry.clone()))
            .collect()
    }

    pub(super) fn panel_column_selection_directory(&self, id: PanelId) -> Option<PathBuf> {
        let panel = self.panels.get(&id)?;
        let current = panel.current_path.as_ref()?;
        panel
            .column_selection_parent
            .as_ref()
            .filter(|parent| {
                parent.as_path() == current.as_path()
                    || current.starts_with(parent.as_path())
                    || parent.starts_with(current.as_path())
            })
            .cloned()
            .or_else(|| Some(current.clone()))
    }

    pub(super) fn panel_column_rows(&self, id: PanelId, directory: &Path) -> Vec<FileEntry> {
        let mut entries = self
            .datasets
            .get(directory.to_string_lossy().as_ref())
            .cloned()
            .unwrap_or_default();
        if let Some(panel) = self.panels.get(&id) {
            let filter_directory = if panel.view_options.view == ViewMode::Columns {
                self.panel_column_selection_directory(id)
            } else {
                panel.current_path.clone()
            };
            if filter_directory.as_deref() == Some(directory) {
                let query = panel.listing.file_query.to_lowercase();
                entries.retain(|entry| {
                    panels::item_visible(
                        entry,
                        panel.listing.filter,
                        panel.listing.show_files,
                        panel.listing.show_folders,
                        &query,
                    )
                });
            }
            entries.sort_by(|a, b| {
                compare_file_entries(
                    a,
                    b,
                    panel.view_options.sort_key,
                    panel.view_options.sort_asc,
                    panel.view_options.folder_order,
                )
            });
        }
        entries
    }

    pub(super) fn panel_column_preview_path(&self, id: PanelId, parent: &Path) -> Option<PathBuf> {
        let panel = self.panels.get(&id)?;
        if panel.view_options.view != ViewMode::Columns || fs::is_recycle_bin_path(parent) {
            return None;
        }
        let path = self.panel_column_focused_path(id, parent)?;
        self.panel_column_rows(id, parent)
            .iter()
            .any(|entry| entry.is_folder && parent.join(entry.view.name.as_ref()) == path)
            .then_some(path)
    }

    pub(super) fn panel_columns_visible_chain(&self, id: PanelId, current: &Path) -> Vec<PathBuf> {
        let mut chain = path_chain(current);
        // A selection made inside a preview column (deeper than the active
        // directory) keeps its trail: append the columns between the active
        // directory and the selection column, then let focused folders
        // extend the trail further instead of discarding the columns
        // in front of it.
        if self
            .panels
            .get(&id)
            .is_some_and(|panel| panel.view_options.view == ViewMode::Columns)
            && !fs::is_recycle_bin_path(current)
        {
            let selection = self
                .panels
                .get(&id)
                .and_then(|panel| panel.column_selection_parent.clone());
            if let Some(selection) = selection {
                let mut segments = Vec::new();
                let mut cursor = Some(selection);
                while let Some(segment) = cursor {
                    if segment == current || !segment.starts_with(current) {
                        break;
                    }
                    segments.push(segment.clone());
                    cursor = segment.parent().map(|parent| parent.to_path_buf());
                }
                segments.reverse();
                chain.extend(segments);
            }
        }
        for _ in 0..32 {
            let Some(last) = chain.last().cloned() else {
                break;
            };
            let Some(preview) = self.panel_column_preview_path(id, &last) else {
                break;
            };
            chain.push(preview);
        }
        chain
    }

    pub(super) fn ensure_column_directory(&mut self, path: &Path) {
        let key = path.to_string_lossy().into_owned();
        let mut store = panels::Store {
            datasets: &mut self.datasets,
            backend: &mut self.backend,
            listing: fs::ListingOptions {
                show_hidden: self.settings.show_hidden,
                show_system_files: self.settings.show_system_files,
            },
            portable: Some(&mut self.locations.portable_device_worker),
            async_directory_reads: true,
        };
        store.ensure_dataset(&key, Some(path));
    }

    pub(super) fn grid_scroll_geometry(&self, id: PanelId) -> (usize, f32, f32) {
        let panel = &self.panels[&id];
        let layout = GridCardLayout::new(
            &panel.view_options.grid_size,
            self.settings.rem_size_px(),
            panel.content_scale(),
        );
        let gap = layout.spacing;
        let columns = ((panel.content_width - gap * 3.0 + gap) / (layout.card_width + gap))
            .floor()
            .max(1.0) as usize;
        (columns, layout.card_height(), gap)
    }

    /// Column and row-within-column for each selectable List row. Mirrors the
    /// chunking in `list_content_el` so keyboard movement lands on the row the
    /// user actually sees under the cursor.
    fn list_column_positions(&self, id: PanelId) -> Vec<(usize, usize)> {
        let rows = self.panel_selection_rows(id);
        let Some(panel) = self.panels.get(&id) else {
            return Vec::new();
        };
        let per_column = (panel.content_height / self.panel_row_height(id))
            .floor()
            .max(1.0) as usize;
        let mut positions = vec![(0usize, 0usize); rows.len()];
        if panel.view_options.group_by == GroupBy::None
            && panel.view_options.folder_order != FolderOrder::Mixed
        {
            let folders_first = panel.view_options.folder_order == FolderOrder::FoldersFirst;
            let folder_count = rows.iter().filter(|(_, entry)| entry.is_folder).count();
            let file_count = rows.len() - folder_count;
            let (mut folder_pos, mut file_pos) = (0usize, 0usize);
            for (position, (_, entry)) in rows.iter().enumerate() {
                if entry.is_folder {
                    let preceding = if folders_first {
                        0
                    } else {
                        file_count.div_ceil(per_column)
                    };
                    positions[position] =
                        (preceding + folder_pos / per_column, folder_pos % per_column);
                    folder_pos += 1;
                } else {
                    let preceding = if folders_first {
                        folder_count.div_ceil(per_column)
                    } else {
                        0
                    };
                    positions[position] =
                        (preceding + file_pos / per_column, file_pos % per_column);
                    file_pos += 1;
                }
            }
        } else {
            let mut visual = 0usize;
            let mut previous = None;
            for (position, (_, entry)) in rows.iter().enumerate() {
                if let Some(label) = group_label(entry, panel.view_options.group_by) {
                    if previous.as_ref() != Some(&label) {
                        visual += 1;
                        previous = Some(label);
                    }
                }
                positions[position] = (visual / per_column, visual % per_column);
                visual += 1;
            }
        }
        positions
    }

    pub(super) fn panel_move_list_horizontally(
        &mut self,
        id: PanelId,
        direction: isize,
        modifiers: Modifiers,
        cx: &mut Context<Self>,
    ) {
        let rows = self.panel_selection_rows(id);
        if rows.is_empty() {
            return;
        }
        let current = self.panels.get(&id).and_then(|panel| {
            let entries: Vec<&FileEntry> = rows.iter().map(|(_, entry)| entry).collect();
            panel.focus_position(&entries)
        });
        let Some(current) = current else {
            self.panel_move_selection(
                id,
                if direction < 0 {
                    rows.len() as isize - 1
                } else {
                    0
                },
                modifiers,
                cx,
            );
            return;
        };
        let positions = self.list_column_positions(id);
        let Some(&(column, offset)) = positions.get(current) else {
            return;
        };
        let target_column = column as isize + direction;
        if target_column < 0 {
            return;
        }
        // Prefer the row at the same visual height; fall back to the closest
        // one when the neighbouring column is shorter.
        let mut best: Option<(usize, usize)> = None;
        for (position, &(candidate_column, candidate_offset)) in positions.iter().enumerate() {
            if candidate_column as isize == target_column {
                let distance = candidate_offset.abs_diff(offset);
                if best.is_none_or(|(best_distance, _)| distance < best_distance) {
                    best = Some((distance, position));
                }
            }
        }
        if let Some((_, target)) = best {
            let delta = target as isize - current as isize;
            self.panel_move_selection(id, delta, modifiers, cx);
        }
    }

    pub(super) fn reveal_panel_selection(&self, id: PanelId) {
        let rows = self.panel_grouped_refs(id);
        self.reveal_panel_rows(id, &rows);
    }

    /// Scrolls the selection into view. `rows` are from `panel_grouped_refs`
    /// or `rows_from_indices`, so a key press can share one listing pass with
    /// the move.
    pub(super) fn reveal_panel_rows(&self, id: PanelId, rows: &[(usize, &FileEntry)]) {
        let Some(panel) = self.panels.get(&id) else {
            return;
        };
        let viewport = self
            .list_viewport_bounds
            .borrow()
            .get(&id)
            .map_or((panel.content_width, panel.content_height), |bounds| {
                (bounds.2, bounds.3)
            });
        let row_height = self.panel_row_height(id);
        if panel.view_options.view == ViewMode::Columns
            && panel
                .current_path
                .as_deref()
                .is_some_and(|path| !fs::is_recycle_bin_path(path))
        {
            let Some(parent) = panel
                .column_selection_parent
                .as_ref()
                .or(panel.current_path.as_ref())
            else {
                return;
            };
            let paths: Vec<_> = self
                .panel_column_rows(id, parent)
                .iter()
                .filter_map(|entry| row_target_path(Some(parent), entry))
                .collect();
            let selected: Vec<_> = paths
                .iter()
                .filter(|path| panel.selection.contains_path(path))
                .cloned()
                .collect();
            if let Some(position) = panels::selection_focus_position(
                &paths,
                &selected,
                panel.selection.anchor_path().as_ref(),
            ) {
                let scroll = self.tab_scroll(id, format!("columns-{}", parent.to_string_lossy()));
                reveal_scroll_region(
                    &scroll,
                    (240.0, (viewport.1 - 28.0).max(1.0)),
                    (0.0, position as f32 * row_height, 0.0, row_height),
                );
                let Some(current) = panel.current_path.as_deref() else {
                    return;
                };
                let chain = self.panel_columns_visible_chain(id, current);
                let column = if parent.as_path() == current
                    && chain.last().is_some_and(|path| path != current)
                {
                    Some(chain.len().saturating_sub(1))
                } else {
                    chain.iter().position(|path| path == parent)
                };
                if let Some(column) = column {
                    reveal_scroll_region(
                        &self.tab_scroll(id, "columns-horizontal"),
                        viewport,
                        (column as f32 * 240.0, 0.0, 240.0, 0.0),
                    );
                }
            }
            return;
        }
        let order = self.selection_order(id, rows);
        let entries: Vec<&FileEntry> = order.iter().map(|(_, entry)| *entry).collect();
        let target = panel
            .cursor_position(&entries)
            .map(|position| order[position].0);
        let view = if panel
            .current_path
            .as_deref()
            .is_none_or(fs::is_recycle_bin_path)
            && matches!(panel.view_options.view, ViewMode::Tree | ViewMode::Columns)
        {
            ViewMode::Details
        } else {
            panel.view_options.view
        };
        let region = match view {
            ViewMode::Grid => {
                let Some(target) = target else { return };
                let (columns, card_height, gap) = self.grid_scroll_geometry(id);
                let items = virtual_rows::grid_rows(
                    rows.iter()
                        .map(|(_, entry)| group_label(entry, panel.view_options.group_by)),
                    &panel.collapsed_groups,
                    columns,
                );
                let mut top = gap * 1.5;
                let mut found = None;
                for item in items {
                    let height = match item {
                        virtual_rows::GridRow::Group(_) => row_height + 4.0,
                        virtual_rows::GridRow::Files(range) => {
                            if rows[range].iter().any(|(index, _)| *index == target) {
                                found = Some(top);
                                break;
                            }
                            card_height + gap
                        }
                    };
                    top += height;
                }
                found.map(|top| ("grid", 0.0, top, 0.0, card_height))
            }
            ViewMode::Photos => {
                let Some(target) = target else { return };
                let Some(position) = rows.iter().position(|(index, _)| *index == target) else {
                    return;
                };
                let layout = self.photos_layout_for_rows(id, rows);
                layout
                    .top_of_pos(position)
                    .map(|(top, height)| ("photos", 0.0, top, 0.0, height))
            }
            ViewMode::Details => {
                let Some(target) = target else { return };
                let mut top = self.settings.rem_size_px() * 0.25;
                let mut previous = None;
                let mut found = None;
                for (index, entry) in rows {
                    if let Some(label) = group_label(entry, panel.view_options.group_by) {
                        if previous.as_ref() != Some(&label) {
                            top += row_height + 4.0;
                            previous = Some(label.clone());
                        }
                        if panel.collapsed_groups.contains(&label) {
                            continue;
                        }
                    }
                    if *index == target {
                        found = Some(top);
                        break;
                    }
                    top += row_height;
                }
                found.map(|top| ("details", 0.0, top, 0.0, row_height))
            }
            ViewMode::Tree => {
                let tree_rows = self.panel_tree_rows(id);
                let paths: Vec<_> = tree_rows.iter().map(|(path, _, _)| path.clone()).collect();
                let Some(position) = panels::selection_focus_position(
                    &paths,
                    &panel.selection.native_paths(),
                    panel.selection.anchor_path().as_ref(),
                ) else {
                    return;
                };
                let placeholders = tree_rows[..position]
                    .iter()
                    .filter(|(path, entry, _)| {
                        entry.is_folder
                            && panel.expanded_tree_dirs.contains(path)
                            && (self.directory_read_pending(path)
                                || self.backend.read_dir_error(path).is_some())
                    })
                    .count();
                Some((
                    "tree",
                    0.0,
                    (position + placeholders) as f32 * row_height,
                    0.0,
                    row_height,
                ))
            }
            ViewMode::List => {
                let Some(target) = target else { return };
                let Some(position) = rows.iter().position(|(index, _)| *index == target) else {
                    return;
                };
                let per_column = (panel.content_height / row_height).floor().max(1.0) as usize;
                let column = if panel.view_options.group_by == GroupBy::None
                    && panel.view_options.folder_order != FolderOrder::Mixed
                {
                    let folder = rows[position].1.is_folder;
                    let prior = rows[..position]
                        .iter()
                        .filter(|(_, entry)| entry.is_folder == folder)
                        .count();
                    let first_section =
                        (panel.view_options.folder_order == FolderOrder::FoldersFirst) == folder;
                    let preceding = if first_section {
                        0
                    } else {
                        rows.iter()
                            .filter(|(_, entry)| entry.is_folder != folder)
                            .count()
                            .div_ceil(per_column)
                    };
                    preceding + prior / per_column
                } else {
                    let mut count = 0;
                    let mut previous = None;
                    for (index, entry) in rows {
                        if let Some(label) = group_label(entry, panel.view_options.group_by) {
                            if previous.as_ref() != Some(&label) {
                                count += 1;
                                previous = Some(label.clone());
                            }
                            if panel.collapsed_groups.contains(&label) {
                                continue;
                            }
                        }
                        if *index == target {
                            break;
                        }
                        count += 1;
                    }
                    count / per_column
                };
                Some((
                    "list",
                    column as f32 * (LIST_VIEW_COLUMN_WIDTH + 8.0),
                    0.0,
                    LIST_VIEW_COLUMN_WIDTH + 8.0,
                    0.0,
                ))
            }
            ViewMode::Columns => None,
        };
        let Some((kind, left, top, width, height)) = region else {
            return;
        };
        reveal_scroll_region(
            &self.tab_scroll(id, kind),
            viewport,
            (left, top, width, height),
        );
    }

    pub(super) fn panel_entries(&self, id: PanelId) -> &[FileEntry] {
        self.panels
            .get(&id)
            .map(|p| p.entries(&self.datasets))
            .unwrap_or_default()
    }

    pub(super) fn directory_read_pending(&self, path: &Path) -> bool {
        self.backend.directory_read_pending(path)
            || self.directory_watch.retry_pending.contains_key(path)
            || self
                .directory_watch
                .pending_external_refresh
                .as_ref()
                .is_some_and(|refresh| refresh.changed.contains(path))
    }

    pub(super) fn panel_click_row(
        &mut self,
        id: PanelId,
        idx: usize,
        modifiers: Modifiers,
        cx: &mut Context<Self>,
    ) {
        let rows = self.panel_selection_rows(id);
        let opened = self.panels.get_mut(&id).is_some_and(|panel| {
            panel.click_row(&rows, idx, modifiers);
            true
        });
        if opened {
            self.save_layout();
            cx.notify();
        }
    }

    pub(super) fn panel_context_row(&mut self, id: PanelId, idx: usize, cx: &mut Context<Self>) {
        self.active = id;
        if !self.is_selected(id, idx) {
            self.set_panel_selection(id, &[idx], Some(idx));
        }
        if let Some(panel) = self.panels.get_mut(&id) {
            panel.show_menu = false;
        }
        self.defer_context_menu(id, None, cx);
    }

    pub(super) fn defer_context_menu(
        &mut self,
        id: PanelId,
        background: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        self.active = id;
        self.pending_context_menu = Some(PendingContextMenu {
            panel_id: id,
            background,
        });
        cx.notify();
    }

    pub(super) fn open_pending_context_menu(
        &mut self,
        position: (f32, f32),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pending) = self.pending_context_menu.take() else {
            return;
        };
        if let Some(folder) = pending.background {
            self.show_background_context_menu(pending.panel_id, folder, position, window, cx);
        } else {
            self.show_selected_context_menu(pending.panel_id, position, window, cx);
        }
    }

    pub(super) fn select_path_in_panel(
        &mut self,
        id: PanelId,
        path: &Path,
        cx: &mut Context<Self>,
    ) {
        self.active = id;
        let parent = path.parent().unwrap_or(path).to_path_buf();
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned());
        self.panel_navigate_path(id, &parent, cx);
        if let Some(name) = name {
            self.select_panel_child(id, &parent, &name, false);
        }
        cx.notify();
    }

    pub(super) fn show_selected_context_menu(
        &mut self,
        id: PanelId,
        position: (f32, f32),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let portable_selected = self.panel_selected_portable(id);
        if !portable_selected.is_empty() {
            let single_selected_folder =
                portable_selected.len() == 1 && portable_selected[0].is_folder;
            self.show_file_context_menu(
                id,
                Vec::new(),
                single_selected_folder,
                position,
                window,
                cx,
            );
            return;
        }
        let selected_rows = self.panel_selected_rows(id);
        let single_selected_folder = selected_rows.len() == 1
            && selected_rows
                .first()
                .is_some_and(|(_, is_folder)| *is_folder);
        let selected: Vec<PathBuf> = selected_rows.into_iter().map(|(path, _)| path).collect();
        if !selected.is_empty() {
            self.show_file_context_menu(id, selected, single_selected_folder, position, window, cx);
        }
    }

    pub(super) fn is_double_click(event: &ClickEvent) -> bool {
        match event {
            ClickEvent::Mouse(mouse) => mouse.up.click_count >= 2,
            ClickEvent::Touch(touch) => touch.tap_count >= 2,
            ClickEvent::Keyboard(_) => false,
        }
    }

    pub(super) fn should_open_on_press(single_click_to_open: bool, click_count: usize) -> bool {
        if single_click_to_open {
            click_count == 1
        } else {
            click_count >= 2
        }
    }

    /// Ends any type-to-filter typing session, so Space previews again.
    pub(super) fn clear_filter_typing(&mut self) {
        for panel in self.panels.values_mut() {
            panel.listing.filter_typing = false;
        }
    }

    pub(super) fn panel_toggle_preview(&mut self, id: PanelId, cx: &mut Context<Self>) {
        if self
            .panels
            .get(&id)
            .and_then(|panel| panel.current_path.as_deref())
            .is_some_and(fs::is_recycle_bin_path)
        {
            return;
        }
        {
            let store = panels::Store {
                datasets: &mut self.datasets,
                backend: &mut self.backend,
                listing: fs::ListingOptions {
                    show_hidden: self.settings.show_hidden,
                    show_system_files: self.settings.show_system_files,
                },
                portable: Some(&mut self.locations.portable_device_worker),
                async_directory_reads: true,
            };
            if let Some(p) = self.panels.get_mut(&id) {
                p.toggle_preview(&store);
            }
        }
        cx.notify();
    }

    pub(super) fn panel_set_preview_fit(&mut self, id: PanelId, fit: bool, cx: &mut Context<Self>) {
        if let Some(panel) = self.panels.get_mut(&id) {
            panel.preview_fit = fit;
        }
        cx.notify();
    }

    pub(super) fn panel_toggle_preview_expanded(&mut self, id: PanelId, cx: &mut Context<Self>) {
        if let Some(panel) = self.panels.get_mut(&id) {
            panel.preview_expanded = !panel.preview_expanded;
        }
        cx.notify();
    }

    pub(super) fn panel_move_selection(
        &mut self,
        id: PanelId,
        delta: isize,
        modifiers: Modifiers,
        cx: &mut Context<Self>,
    ) {
        if self.panels.get(&id).is_some_and(|panel| {
            panel.view_options.view == ViewMode::Tree
                && panel
                    .current_path
                    .as_deref()
                    .is_some_and(|path| !fs::is_recycle_bin_path(path))
        }) {
            let rows = self.panel_tree_rows(id);
            if rows.is_empty() {
                return;
            }
            let order: Vec<PathBuf> = rows.iter().map(|(path, _, _)| path.clone()).collect();
            let (selected, anchor) = self
                .panels
                .get(&id)
                .map(|panel| {
                    (
                        panel.selection.native_paths(),
                        panel.selection.anchor_path(),
                    )
                })
                .unwrap_or_default();
            let current_index =
                panels::selection_focus_position(&order, &selected, anchor.as_ref());
            let next_index = current_index.map_or_else(
                || if delta < 0 { rows.len() - 1 } else { 0 },
                |index| {
                    (index as isize + delta).clamp(0, rows.len().saturating_sub(1) as isize)
                        as usize
                },
            );
            self.panel_select_tree_path(id, &rows[next_index].0, modifiers, cx);
            self.reveal_panel_selection(id);
            return;
        }
        if self.panels.get(&id).is_some_and(|panel| {
            panel.view_options.view == ViewMode::Columns
                && panel
                    .current_path
                    .as_deref()
                    .is_some_and(|path| !fs::is_recycle_bin_path(path))
        }) {
            let Some(parent) = self.panel_column_selection_directory(id) else {
                return;
            };
            let rows = self.panel_column_rows(id, &parent);
            if rows.is_empty() {
                return;
            }
            let order: Vec<PathBuf> = rows
                .iter()
                .map(|entry| parent.join(entry.view.name.as_ref()))
                .collect();
            let (selected, anchor) = self
                .panels
                .get(&id)
                .filter(|panel| panel.column_selection_parent.as_ref() == Some(&parent))
                .map(|panel| {
                    let selected = order
                        .iter()
                        .filter(|path| panel.selection.contains_path(path))
                        .cloned()
                        .collect::<Vec<_>>();
                    (selected, panel.selection.anchor_path())
                })
                .unwrap_or_default();
            let current_index =
                panels::selection_focus_position(&order, &selected, anchor.as_ref());
            let next_index = current_index.map_or_else(
                || if delta < 0 { rows.len() - 1 } else { 0 },
                |index| {
                    (index as isize + delta).clamp(0, rows.len().saturating_sub(1) as isize)
                        as usize
                },
            );
            if let Some(path) = order.get(next_index) {
                if modifiers.shift {
                    let anchor = anchor
                        .filter(|anchor| order.contains(anchor))
                        .unwrap_or_else(|| order[current_index.unwrap_or(next_index)].clone());
                    let anchor_index = order
                        .iter()
                        .position(|item| item == &anchor)
                        .unwrap_or(next_index);
                    let start = anchor_index.min(next_index);
                    let end = anchor_index.max(next_index);
                    let range: Vec<PathBuf> = order[start..=end].to_vec();
                    if let Some(panel) = self.panels.get_mut(&id) {
                        if panel.column_selection_parent.as_ref() != Some(&parent) {
                            panel.selection.clear();
                        }
                        panel.column_selection_parent = Some(parent.clone());
                        if modifiers.control {
                            panel
                                .selection
                                .extend(range.into_iter().map(Location::Native));
                            panel.selection.set_anchor(Some(Location::Native(anchor)));
                        } else {
                            panel.selection.replace_paths(range, Some(anchor));
                        }
                        panel.column_pending_first_item = None;
                        let current = panel.current_path.as_deref();
                        if current == Some(parent.as_path())
                            || current.is_some_and(|dir| parent.starts_with(dir))
                        {
                            panel.columns_scroll_pending = true;
                        }
                    }
                    self.active = id;
                    cx.notify();
                } else {
                    self.panel_select_column_path(id, &parent, path, false, cx);
                }
            }
            self.reveal_panel_selection(id);
            return;
        }
        // One listing pass serves both the move and the reveal. The indices
        // outlive the panel mutation; the rows are rebuilt without a sort.
        let grouped = self.grouped_indices(id);
        let step = {
            let rows = self.rows_from_indices(id, &grouped);
            let order = self.selection_order(id, &rows);
            self.panels
                .get(&id)
                .and_then(|panel| panel.plan_move(&order, delta, modifiers))
        };
        if let (Some(step), Some(panel)) = (step, self.panels.get_mut(&id)) {
            panel.apply_move(step);
        }
        let rows = self.rows_from_indices(id, &grouped);
        self.reveal_panel_rows(id, &rows);
        cx.notify();
    }

    /// Whether the panel's filter box has an active IME composition. Enter
    /// belongs to the IME while a composition is in progress, so the filter's
    /// key handling must leave it alone.
    pub(super) fn filter_is_composing(
        &self,
        id: PanelId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(panel) = self.panels.get(&id) else {
            return false;
        };
        let input = panel.listing.file_filter.clone();
        input.update(cx, |input, cx| {
            input.marked_text_range(window, cx).is_some()
        })
    }

    /// The filter's caret sits after the last character with nothing
    /// selected (an empty box counts), so Right would not move it.
    pub(super) fn filter_caret_at_end(&self, id: PanelId, cx: &App) -> bool {
        self.panels.get(&id).is_some_and(|panel| {
            let input = panel.listing.file_filter.read(cx);
            let range = input.selected_range();
            range.is_empty() && range.end >= input.value().len()
        })
    }

    /// Exactly one row is highlighted and it is a folder.
    pub(super) fn highlighted_single_folder(&self, id: PanelId) -> bool {
        let Some(panel) = self.panels.get(&id) else {
            return false;
        };
        let [selected] = panel.selection.items() else {
            return false;
        };
        let in_bin = panel.in_recycle_bin();
        panel
            .shown_rows(&self.datasets)
            .into_iter()
            .any(|(_, entry)| entry.is_folder && panel.entry_matches(entry, selected, in_bin))
    }

    pub(super) fn panel_open_selected(&mut self, id: PanelId, cx: &mut Context<Self>) {
        if self
            .panels
            .get(&id)
            .and_then(|panel| panel.current_path.as_deref())
            .is_some_and(fs::is_recycle_bin_path)
        {
            self.chrome.status_message =
                Some("Use Restore to return Recycle Bin items to their original locations".into());
            cx.notify();
            return;
        }
        let portable_entry = self.panels.get(&id).and_then(|panel| {
            let Some(Location::Portable(target)) = panel.selection.first() else {
                return None;
            };
            panel
                .shown_rows(&self.datasets)
                .into_iter()
                .find(|(_, entry)| entry.portable_target.as_ref() == Some(target))
                .map(|(_, entry)| entry.clone())
        });
        if let Some(entry) = portable_entry {
            if let Some(target) = entry.portable_target {
                if entry.is_folder {
                    self.panel_navigate(id, &target.key(), cx);
                } else {
                    self.open_portable_selection(id, cx);
                }
            }
            cx.notify();
            return;
        }
        let selected = if self
            .panels
            .get(&id)
            .is_some_and(|panel| panel.view_options.view == ViewMode::Columns)
        {
            self.panels
                .get(&id)
                .and_then(|panel| panel.column_selection_parent.clone())
                .and_then(|parent| {
                    let path = self.panel_column_focused_path(id, &parent)?;
                    let is_folder = self
                        .panel_column_rows(id, &parent)
                        .iter()
                        .find(|entry| parent.join(entry.view.name.as_ref()) == path)?
                        .is_folder;
                    Some((path, is_folder))
                })
        } else {
            self.panel_selected_rows(id).into_iter().next()
        };
        if let Some((path, is_folder)) = selected {
            let browse_archive = !is_folder
                && self.settings.open_archives_in_drift
                && path
                    .file_name()
                    .is_some_and(|name| archives::is_archive_name(&name.to_string_lossy()))
                && archives::is_location(&path);
            if is_folder || browse_archive {
                let is_columns = self
                    .panels
                    .get(&id)
                    .is_some_and(|panel| panel.view_options.view == ViewMode::Columns);
                if is_columns {
                    self.panel_enter_column_folder(id, &path, cx);
                } else {
                    self.panel_navigate_path(id, &path, cx);
                }
            } else {
                self.open_path_with_default_app(path, cx);
            }
        }
        cx.notify();
    }

    pub(super) fn panel_column_focused_path(&self, id: PanelId, parent: &Path) -> Option<PathBuf> {
        let panel = self.panels.get(&id)?;
        if panel.column_selection_parent.as_deref() != Some(parent) {
            return None;
        }
        let order: Vec<PathBuf> = self
            .panel_column_rows(id, parent)
            .into_iter()
            .map(|entry| parent.join(entry.view.name.as_ref()))
            .collect();
        let selected: Vec<PathBuf> = order
            .iter()
            .filter(|path| panel.selection.contains_path(path))
            .cloned()
            .collect();
        if selected.is_empty() {
            return None;
        }
        let focus = panels::selection_focus_position(
            &order,
            &selected,
            panel.selection.anchor_path().as_ref(),
        )?;
        order.get(focus).cloned()
    }

    pub(super) fn panel_move_columns_horizontally(
        &mut self,
        id: PanelId,
        direction: isize,
        cx: &mut Context<Self>,
    ) {
        let Some(panel) = self.panels.get(&id) else {
            return;
        };
        if panel.view_options.view != ViewMode::Columns
            || panel
                .current_path
                .as_deref()
                .is_none_or(fs::is_recycle_bin_path)
            || self.tab_locked(id, panel.active_tab)
        {
            return;
        }
        let Some(current) = panel.current_path.clone() else {
            return;
        };

        if direction < 0 {
            let Some(parent) = fs::navigation_parent(&current).filter(|parent| parent != &current)
            else {
                return;
            };
            let Some(name) = current
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
            else {
                return;
            };
            self.panel_navigate_path(id, &parent, cx);
            self.select_panel_child(id, &parent, &name, false);
            self.reveal_panel_selection(id);
            cx.notify();
            return;
        }

        let Some(parent) = self.panel_column_selection_directory(id) else {
            return;
        };
        let Some(target) = self.panel_column_focused_path(id, &parent) else {
            return;
        };
        let is_folder = self
            .panel_column_rows(id, &parent)
            .iter()
            .any(|entry| entry.is_folder && parent.join(entry.view.name.as_ref()) == target);
        if !is_folder {
            return;
        }

        self.panel_enter_column_folder(id, &target, cx);
    }

    pub(super) fn open_path_with_default_app(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let worker_path = path.clone();
            let result = cx
                .background_executor()
                .spawn(async move { fs::open_with_default_app(&worker_path) })
                .await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(()) => this.record_recent_item(&path),
                    Err(error) => this.chrome.status_message = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn panel_selected_rows(&self, id: PanelId) -> Vec<(PathBuf, bool)> {
        let Some(panel) = self.panels.get(&id) else {
            return Vec::new();
        };
        if panel.selection.is_empty() {
            return Vec::new();
        }
        if panel.in_recycle_bin() {
            return self
                .panel_visible(id)
                .into_iter()
                .filter(|(_, entry)| panel.is_entry_selected(entry))
                .filter_map(|(_, entry)| entry.path.map(|id| (id, entry.is_folder)))
                .collect();
        }
        if panel.view_options.view == ViewMode::Tree
            && panel
                .current_path
                .as_deref()
                .is_some_and(|path| !fs::is_recycle_bin_path(path))
        {
            return self
                .panel_tree_rows(id)
                .into_iter()
                .filter_map(|(path, entry, _)| {
                    panel
                        .selection
                        .contains_path(&path)
                        .then_some((path, entry.is_folder))
                })
                .collect();
        }
        if panel.view_options.view == ViewMode::Columns
            && panel
                .current_path
                .as_deref()
                .is_some_and(|path| !fs::is_recycle_bin_path(path))
        {
            let Some(parent) = panel.column_selection_parent.as_ref() else {
                return Vec::new();
            };
            let key = parent.to_string_lossy();
            let Some(entries) = self.datasets.get(key.as_ref()) else {
                return Vec::new();
            };
            return entries
                .iter()
                .filter_map(|entry| {
                    let path = parent.join(entry.view.name.as_ref());
                    panel
                        .selection
                        .contains_path(&path)
                        .then_some((path, entry.is_folder))
                })
                .collect();
        }
        self.panel_visible(id)
            .into_iter()
            .filter(|(_, entry)| panel.is_entry_selected(entry))
            .filter_map(|(_, entry)| {
                let path = row_target_path(panel.current_path.as_deref(), &entry)?;
                Some((path, entry.is_folder))
            })
            .collect()
    }

    pub(super) fn panel_directory(&self, id: PanelId) -> Option<PathBuf> {
        self.panels
            .get(&id)?
            .current_path
            .clone()
            .filter(|path| !fs::is_recycle_bin_path(path))
    }

    pub(super) fn select_created_path(&mut self, path: &Path) {
        let Some(parent) = path.parent() else { return };
        let Some(name) = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
        else {
            return;
        };
        for panel in self.panels.values_mut() {
            if panel.current_path.as_deref() == Some(parent) {
                panel.pending_selection = Some((name.clone(), false));
            }
        }
    }

    pub(super) fn set_active(&mut self, id: PanelId, cx: &mut Context<Self>) {
        if self.panels.contains_key(&id) && self.active != id {
            self.active = id;
            self.close_overlays();
            cx.notify();
        }
    }

    pub(super) fn focus_panel_direction(
        &mut self,
        direction: tab_workspace::PanelFocusDirection,
        cx: &mut Context<Self>,
    ) {
        let next = {
            self.tab_ui
                .geometry
                .borrow()
                .neighbor(self.active, direction)
        };
        if let Some(next) = next {
            self.set_active(next, cx);
        }
    }
}
pub(crate) fn path_chain(path: &Path) -> Vec<PathBuf> {
    let mut chain = vec![path.to_path_buf()];
    let mut cursor = path.to_path_buf();
    while let Some(parent) = cursor.parent() {
        let parent = parent.to_path_buf();
        if parent == cursor {
            break;
        }
        chain.push(parent.clone());
        cursor = parent;
    }
    chain.reverse();
    chain
}

pub(crate) fn recent_item_rank(
    path: &Path,
    recent_items: &[String],
    recents: &[String],
) -> Option<usize> {
    recent_items
        .iter()
        .chain(recents)
        .position(|item| Path::new(item) == path)
}

pub(crate) const MAX_EXPANDED_TREE_ROWS: usize = 100_000;

pub(crate) const MAX_EXPANDED_TREE_DEPTH: usize = 16_384;

pub(crate) fn flattened_tree_rows(
    root: &Path,
    datasets: &HashMap<String, Vec<FileEntry>>,
    expanded: &HashSet<PathBuf>,
    options: TreeRowsOptions<'_>,
) -> Vec<(PathBuf, FileEntry, usize)> {
    let TreeRowsOptions {
        sort_key,
        sort_ascending,
        folder_order,
        recent_items,
        recents,
    } = options;
    struct TreeFrame {
        directory: PathBuf,
        entries: Vec<FileEntry>,
        next_entry: usize,
        depth: usize,
        visited_key: Option<PathBuf>,
    }

    let sorted_entries = |directory: &Path| {
        let key = directory.to_string_lossy().into_owned();
        let mut entries = datasets.get(&key).cloned().unwrap_or_default();
        entries.sort_by(|a, b| compare_file_entries(a, b, sort_key, sort_ascending, folder_order));
        entries.sort_by_key(|entry| {
            let path = directory.join(entry.view.name.as_ref());
            recent_item_rank(&path, recent_items, recents).unwrap_or(usize::MAX)
        });
        entries
    };

    let mut rows = Vec::new();
    let mut visited = HashSet::new();
    let root_real = root.canonicalize().ok();
    if let Some(real) = root_real.as_ref() {
        visited.insert(real.clone());
    }
    let mut stack = vec![TreeFrame {
        directory: root.to_path_buf(),
        entries: sorted_entries(root),
        next_entry: 0,
        depth: 0,
        visited_key: None,
    }];

    while !stack.is_empty() && rows.len() < MAX_EXPANDED_TREE_ROWS {
        let next = {
            let Some(frame) = stack.last_mut() else {
                break;
            };
            if frame.next_entry >= frame.entries.len() {
                None
            } else {
                let entry = frame.entries[frame.next_entry].clone();
                frame.next_entry += 1;
                Some((frame.directory.clone(), entry, frame.depth))
            }
        };

        let Some((directory, entry, depth)) = next else {
            let Some(frame) = stack.pop() else {
                break;
            };
            if let Some(visited_key) = frame.visited_key {
                visited.remove(&visited_key);
            }
            continue;
        };

        let path = directory.join(entry.view.name.as_ref());
        let is_folder = entry.is_folder;
        rows.push((path.clone(), entry, depth));

        if is_folder && depth < MAX_EXPANDED_TREE_DEPTH && expanded.contains(&path) {
            // Folders inside an archive have no filesystem identity, and an
            // archive cannot hold a link loop, so their own path is the key.
            let real = path
                .canonicalize()
                .ok()
                .or_else(|| archives::is_location(&path).then(|| path.clone()));
            if let Some(real) = real {
                if visited.insert(real.clone()) {
                    stack.push(TreeFrame {
                        directory: path.clone(),
                        entries: sorted_entries(&path),
                        next_entry: 0,
                        depth: depth + 1,
                        visited_key: Some(real),
                    });
                }
            }
        }
    }

    rows
}

#[cfg(test)]
mod path_chain_tests {
    use super::path_chain;
    use std::path::{Path, PathBuf};

    #[test]
    fn path_chain_lists_ancestors_from_the_root_down_to_the_path() {
        let chain = path_chain(Path::new(r"C:\projects\drift"));
        assert_eq!(
            chain,
            vec![
                PathBuf::from(r"C:\"),
                PathBuf::from(r"C:\projects"),
                PathBuf::from(r"C:\projects\drift"),
            ]
        );
    }
}

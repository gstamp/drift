use super::*;
use crate::model::Location;

impl Drift {
    pub(super) fn cache_column_ancestors(&mut self, id: PanelId) {
        if !self
            .panels
            .get(&id)
            .is_some_and(|panel| panel.view_options.view == ViewMode::Columns)
        {
            return;
        }
        let Some(mut path) = self
            .panels
            .get(&id)
            .and_then(|panel| panel.current_path.clone())
        else {
            return;
        };
        let mut ancestors = Vec::new();
        while let Some(parent) = path.parent() {
            let parent = parent.to_path_buf();
            if parent == path {
                break;
            }
            ancestors.push(parent.clone());
            path = parent;
        }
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
        for ancestor in ancestors.into_iter().rev() {
            let key = ancestor.to_string_lossy().into_owned();
            store.ensure_dataset(&key, Some(&ancestor));
        }
    }

    pub(super) fn cache_expanded_tree_directories(&mut self, id: PanelId) {
        let Some(panel) = self.panels.get(&id) else {
            return;
        };
        let Some(root) = panel.current_path.as_deref() else {
            return;
        };
        let mut expanded: Vec<PathBuf> = panel
            .expanded_tree_dirs
            .iter()
            .filter(|path| path.starts_with(root))
            .cloned()
            .collect();
        expanded.sort_by_key(|path| path.components().count());
        for path in expanded {
            let key = path.to_string_lossy().into_owned();
            if self.datasets.contains_key(&key) {
                continue;
            }
            if self
                .backend
                .cached_directory(&path, self.listing_options())
                .is_some()
            {
                let rows = self.backend.read_dir(&path, self.listing_options());
                let folder_names = rows
                    .iter()
                    .filter(|entry| entry.is_folder)
                    .map(|entry| entry.view.name.to_string())
                    .collect();
                self.backend.request_sizes(&path, folder_names);
                self.datasets.insert(key, rows);
            } else {
                self.schedule_tree_directory_read(path);
            }
        }
    }

    pub(super) fn toggle_tree_dir(&mut self, id: PanelId, path: PathBuf, cx: &mut Context<Self>) {
        let expanded = self
            .panels
            .get(&id)
            .is_some_and(|panel| panel.expanded_tree_dirs.contains(&path));
        if expanded {
            if let Some(panel) = self.panels.get_mut(&id) {
                panel.expanded_tree_dirs.remove(&path);
            }
        } else {
            let key = path.to_string_lossy().into_owned();
            if !self.datasets.contains_key(&key) {
                if self
                    .backend
                    .cached_directory(&path, self.listing_options())
                    .is_some()
                {
                    let rows = self.backend.read_dir(&path, self.listing_options());
                    let names = rows
                        .iter()
                        .filter(|row| row.is_folder)
                        .map(|row| row.view.name.to_string())
                        .collect();
                    self.backend.request_sizes(&path, names);
                    self.datasets.insert(key, rows);
                } else {
                    self.schedule_tree_directory_read(path.clone());
                }
            }
            if let Some(panel) = self.panels.get_mut(&id) {
                panel.expanded_tree_dirs.insert(path);
            }
        }
        cx.notify();
    }

    pub(super) fn panel_select_column_path(
        &mut self,
        id: PanelId,
        parent: &Path,
        path: &Path,
        additive: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(panel) = self.panels.get_mut(&id) {
            if panel.column_selection_parent.as_deref() != Some(parent) {
                panel.column_selection_parent = Some(parent.to_path_buf());
                panel.selection.clear();
            }
            let location = Location::Native(path.to_path_buf());
            if additive {
                panel.selection.toggle(location);
            } else {
                panel.selection.select_only(location);
            }
            panel.column_pending_first_item = None;
            let current = panel.current_path.as_deref();
            if current == Some(parent) || current.is_some_and(|dir| parent.starts_with(dir)) {
                panel.columns_scroll_pending = true;
            }
        }
        self.save_folder_preferences(id);
        self.active = id;
        cx.notify();
    }

    pub(super) fn panel_select_tree_path(
        &mut self,
        id: PanelId,
        path: &Path,
        modifiers: Modifiers,
        cx: &mut Context<Self>,
    ) {
        let order: Vec<PathBuf> = self
            .panel_tree_rows(id)
            .into_iter()
            .map(|(row_path, _, _)| row_path)
            .collect();
        let Some(panel) = self.panels.get_mut(&id) else {
            return;
        };

        if modifiers.shift {
            let anchor = panel
                .selection
                .anchor_path()
                .filter(|anchor| order.contains(anchor))
                .or_else(|| {
                    panel
                        .selection
                        .native_paths()
                        .into_iter()
                        .next()
                        .filter(|anchor| order.contains(anchor))
                })
                .unwrap_or_else(|| path.to_path_buf());
            let Some(from) = order.iter().position(|row_path| *row_path == anchor) else {
                return;
            };
            let Some(to) = order.iter().position(|row_path| row_path == path) else {
                return;
            };
            let range = &order[from.min(to)..=from.max(to)];
            if !modifiers.control {
                panel.selection.clear();
            }
            panel
                .selection
                .extend(range.iter().cloned().map(Location::Native));
            panel.selection.set_anchor(Some(Location::Native(anchor)));
        } else if modifiers.control {
            panel.selection.toggle(Location::Native(path.to_path_buf()));
        } else {
            panel
                .selection
                .select_only(Location::Native(path.to_path_buf()));
        }
        self.active = id;
        cx.notify();
    }

    pub(super) fn panel_select_all(&mut self, id: PanelId, cx: &mut Context<Self>) {
        let tree = self
            .panels
            .get(&id)
            .is_some_and(|panel| panel.view_options.view == ViewMode::Tree);
        if tree {
            let paths: Vec<PathBuf> = self
                .panel_tree_rows(id)
                .into_iter()
                .map(|(path, _, _)| path)
                .collect();
            let all_selected = self.panels.get(&id).is_some_and(|panel| {
                !paths.is_empty() && paths.iter().all(|path| panel.selection.contains_path(path))
            });
            if let Some(panel) = self.panels.get_mut(&id) {
                if all_selected {
                    panel.selection.clear();
                } else {
                    let anchor = paths.first().cloned();
                    panel.selection.replace_paths(paths, anchor);
                }
            }
            cx.notify();
            return;
        }
        let columns = self
            .panels
            .get(&id)
            .is_some_and(|panel| panel.view_options.view == ViewMode::Columns);
        if columns {
            let Some(parent) = self.panel_column_selection_directory(id) else {
                return;
            };
            let paths: Vec<PathBuf> = self
                .panel_column_rows(id, &parent)
                .into_iter()
                .map(|entry| parent.join(entry.view.name.as_ref()))
                .collect();
            let all_selected = self.panels.get(&id).is_some_and(|panel| {
                panel.column_selection_parent.as_ref() == Some(&parent)
                    && !paths.is_empty()
                    && paths.iter().all(|path| panel.selection.contains_path(path))
            });
            if let Some(panel) = self.panels.get_mut(&id) {
                panel.column_pending_first_item = None;
                let current = panel.current_path.as_deref();
                panel.columns_scroll_pending = current == Some(parent.as_path())
                    || current.is_some_and(|dir| parent.starts_with(dir));
                panel.column_selection_parent = Some(parent);
                if all_selected {
                    panel.selection.clear();
                } else {
                    let anchor = paths.first().cloned();
                    panel.selection.replace_paths(paths, anchor);
                }
            }
            cx.notify();
            return;
        }
        let Some(panel) = self.panels.get(&id) else {
            return;
        };
        let locations: Vec<Location> = panel
            .visible(&self.datasets)
            .into_iter()
            .map(|(_, entry)| panel.location_of(entry))
            .collect();
        let all = !locations.is_empty()
            && locations
                .iter()
                .all(|location| panel.selection.contains(location));
        if let Some(p) = self.panels.get_mut(&id) {
            if all {
                p.selection.clear();
            } else {
                let anchor = locations.first().cloned();
                p.selection.replace(locations, anchor);
            }
        }
        cx.notify();
    }

    pub(super) fn panel_toggle_selection(
        &mut self,
        id: PanelId,
        idx: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(location) = self.panel_location_at(id, idx) else {
            return;
        };
        let Some(panel) = self.panels.get_mut(&id) else {
            return;
        };
        if panel.selection.remove(&location) {
            if panel.preview == Some(idx) {
                panel.preview = None;
            }
        } else {
            panel.selection.insert(location.clone());
        }
        panel.selection.set_anchor(Some(location));
        self.active = id;
        cx.notify();
    }

    /// Ctrl+Space: toggle the file under the keyboard cursor (list and grid).
    pub(super) fn panel_toggle_cursor(&mut self, id: PanelId, cx: &mut Context<Self>) {
        let rows = self.panel_selection_rows(id);
        let Some(panel) = self.panels.get(&id) else {
            return;
        };
        let entries: Vec<&FileEntry> = rows.iter().map(|(_, entry)| entry).collect();
        // The anchor is the file Ctrl+arrows or the last Ctrl+Space landed on,
        // so it is the cursor even when it is selected.
        let target = panel
            .selection
            .anchor()
            .and_then(panel.row_locator(&entries))
            .or_else(|| panel.cursor_position(&entries))
            .map(|position| rows[position].0);
        if let Some(idx) = target {
            self.panel_toggle_selection(id, idx, cx);
        }
    }

    /// Ctrl+Up/Down: move the cursor without changing the selection, so the
    /// next Ctrl+Space adds or removes the file it lands on.
    pub(super) fn panel_move_cursor(&mut self, id: PanelId, delta: isize, cx: &mut Context<Self>) {
        let rows = self.panel_selection_rows(id);
        if rows.is_empty() {
            return;
        }
        self.active = id;
        let Some(panel) = self.panels.get_mut(&id) else {
            return;
        };
        let entries: Vec<&FileEntry> = rows.iter().map(|(_, entry)| entry).collect();
        let next = match panel.cursor_position(&entries) {
            Some(position) => {
                (position as isize + delta).clamp(0, entries.len() as isize - 1) as usize
            }
            None if delta < 0 => entries.len() - 1,
            None => 0,
        };
        let cursor = panel.location_of(entries[next]);
        panel.selection.set_anchor(Some(cursor));
        self.reveal_panel_selection(id);
        cx.notify();
    }

    pub(super) fn panel_sweep_selection(
        &mut self,
        sweep: &SelectionSweep,
        to_idx: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(from) = sweep
            .order
            .iter()
            .position(|row_idx| *row_idx == sweep.last_idx)
        else {
            return;
        };
        let Some(to) = sweep.order.iter().position(|row_idx| *row_idx == to_idx) else {
            return;
        };
        let indices = sweep.order[from.min(to)..=from.max(to)].to_vec();
        let Some(panel) = self.panels.get(&sweep.panel_id) else {
            return;
        };
        let rows = panel.entries(&self.datasets);
        let locations = panel.locations_at(rows, &indices);
        let start = panel.locations_at(rows, &[sweep.start_idx]).pop();
        if let Some(panel) = self.panels.get_mut(&sweep.panel_id) {
            for location in locations {
                if sweep.select {
                    panel.selection.insert(location);
                } else {
                    panel.selection.remove(&location);
                }
            }
            panel.selection.set_anchor(start);
            if panel.preview.is_some() && panel.selection.len() != 1 {
                panel.preview = None;
            }
        }
        self.active = sweep.panel_id;
        cx.notify();
    }

    pub(super) fn update_selection_sweep(
        &mut self,
        id: PanelId,
        idx: usize,
        event: &MouseMoveEvent,
        cx: &mut Context<Self>,
    ) {
        if !event.dragging() {
            return;
        }
        let Some(mut sweep) = self.gestures.selection_sweep.clone() else {
            return;
        };
        if sweep.panel_id != id {
            return;
        }
        let x = f32::from(event.position.x);
        let y = f32::from(event.position.y);
        let dx = x - sweep.start_x;
        let dy = y - sweep.start_y;
        if dx * dx + dy * dy < 16.0 {
            return;
        }
        if sweep.last_idx != idx || sweep.start_idx == idx {
            self.panel_sweep_selection(&sweep, idx, cx);
        }
        sweep.last_idx = idx;
        if let Some(current) = self.gestures.selection_sweep.as_mut() {
            if current.panel_id == id && current.start_idx == sweep.start_idx {
                current.last_idx = sweep.last_idx;
            }
        }
    }

    pub(super) fn update_tree_selection_sweep(
        &mut self,
        id: PanelId,
        idx: usize,
        event: &MouseMoveEvent,
        cx: &mut Context<Self>,
    ) {
        if !event.dragging() {
            return;
        }
        let Some(mut sweep) = self.gestures.tree_selection_sweep.clone() else {
            return;
        };
        if sweep.panel_id != id || idx >= sweep.order.len() {
            return;
        }
        let x = f32::from(event.position.x);
        let y = f32::from(event.position.y);
        let dx = x - sweep.start_x;
        let dy = y - sweep.start_y;
        if dx * dx + dy * dy < 16.0 {
            return;
        }
        if sweep.last_idx != idx || sweep.start_idx == idx {
            let from = sweep.start_idx.min(idx);
            let to = sweep.start_idx.max(idx);
            let paths = sweep.order[from..=to].to_vec();
            if let Some(panel) = self.panels.get_mut(&id) {
                for path in paths {
                    let location = Location::Native(path);
                    if sweep.select {
                        panel.selection.insert(location);
                    } else {
                        panel.selection.remove(&location);
                    }
                }
                panel.selection.set_anchor(
                    sweep
                        .order
                        .get(sweep.start_idx)
                        .cloned()
                        .map(Location::Native),
                );
            }
            self.active = id;
            cx.notify();
        }
        sweep.last_idx = idx;
        if let Some(current) = self.gestures.tree_selection_sweep.as_mut() {
            if current.panel_id == id && current.start_idx == sweep.start_idx {
                current.last_idx = sweep.last_idx;
            }
        }
    }

    pub(super) fn begin_rectangle_selection(&mut self, id: PanelId, event: &MouseDownEvent) {
        if self.gestures.selection_row_pressed.take().is_some() {
            return;
        }
        let initial_selection = self
            .panels
            .get(&id)
            .map(|panel| panel.selection.items().to_vec())
            .unwrap_or_default();
        let tree_initial_selection = self.panels.get(&id).and_then(|panel| {
            (panel.view_options.view == ViewMode::Tree).then(|| panel.selection.native_paths())
        });
        let x = f32::from(event.position.x);
        let y = f32::from(event.position.y);
        self.gestures.rectangle_selection = Some(RectangleSelection {
            panel_id: id,
            start_x: x,
            start_y: y,
            current_x: x,
            current_y: y,
            initial_selection,
            tree_initial_selection,
            additive: event.modifiers.control,
            moved: false,
        });
    }

    pub(super) fn update_rectangle_selection(
        &mut self,
        event: &MouseMoveEvent,
        cx: &mut Context<Self>,
    ) {
        if !event.dragging() {
            return;
        }
        let Some(mut rectangle) = self.gestures.rectangle_selection.clone() else {
            return;
        };
        let x = f32::from(event.position.x);
        let y = f32::from(event.position.y);
        let dx = x - rectangle.start_x;
        let dy = y - rectangle.start_y;
        if dx * dx + dy * dy < 16.0 {
            return;
        }
        rectangle.current_x = x;
        rectangle.current_y = y;
        rectangle.moved = true;
        self.gestures.rectangle_selection = Some(rectangle.clone());

        let left = rectangle.start_x.min(x);
        let top = rectangle.start_y.min(y);
        let right = rectangle.start_x.max(x);
        let bottom = rectangle.start_y.max(y);
        let mut hits: Vec<(usize, f32, f32)> = self
            .gestures
            .selection_bounds
            .borrow()
            .iter()
            .filter_map(|(&(panel_id, idx), bounds)| {
                if panel_id != rectangle.panel_id {
                    return None;
                }
                let row_left = f32::from(bounds.origin.x);
                let row_top = f32::from(bounds.origin.y);
                let row_right = row_left + f32::from(bounds.size.width);
                let row_bottom = row_top + f32::from(bounds.size.height);
                (left < row_right && right > row_left && top < row_bottom && bottom > row_top)
                    .then_some((idx, row_top, row_left))
            })
            .collect();
        hits.sort_by(|left, right| {
            left.1
                .total_cmp(&right.1)
                .then_with(|| left.2.total_cmp(&right.2))
        });
        let hits: Vec<usize> = hits.into_iter().map(|(idx, _, _)| idx).collect();

        if let Some(initial_paths) = rectangle.tree_initial_selection.clone() {
            let rows = self.panel_tree_rows(rectangle.panel_id);
            let mut selected = if rectangle.additive {
                initial_paths
            } else {
                Vec::new()
            };
            for idx in hits.iter().copied() {
                if let Some((path, _, _)) = rows.get(idx) {
                    if !selected.contains(path) {
                        selected.push(path.clone());
                    }
                }
            }
            if let Some(panel) = self.panels.get_mut(&rectangle.panel_id) {
                let anchor = hits
                    .first()
                    .and_then(|idx| rows.get(*idx))
                    .map(|(path, _, _)| path.clone())
                    .or_else(|| selected.first().cloned());
                panel.selection.replace_paths(selected, anchor);
            }
            self.active = rectangle.panel_id;
            cx.notify();
            return;
        }

        let Some(panel) = self.panels.get(&rectangle.panel_id) else {
            return;
        };
        let hit_locations = panel.locations_at(panel.entries(&self.datasets), &hits);
        let mut selection = crate::model::Selection::new();
        if rectangle.additive {
            selection.extend(rectangle.initial_selection);
        }
        selection.extend(hit_locations.iter().cloned());
        let anchor = hit_locations.first().or_else(|| selection.first()).cloned();
        selection.set_anchor(anchor);
        if let Some(panel) = self.panels.get_mut(&rectangle.panel_id) {
            panel.selection = selection;
            if panel.preview.is_some() && panel.selection.len() != 1 {
                panel.preview = None;
            }
        }
        self.active = rectangle.panel_id;
        cx.notify();
    }

    pub(super) fn selection_rectangle_overlay(&self, id: PanelId) -> Option<AnyElement> {
        let palette = self.palette;
        let rectangle = self
            .gestures
            .rectangle_selection
            .as_ref()
            .filter(|rectangle| rectangle.panel_id == id && rectangle.moved)
            .cloned()?;
        Some(
            canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    let left = rectangle.start_x.min(rectangle.current_x);
                    let top = rectangle.start_y.min(rectangle.current_y);
                    let right = rectangle.start_x.max(rectangle.current_x);
                    let bottom = rectangle.start_y.max(rectangle.current_y);
                    let clip_left = f32::from(bounds.origin.x);
                    let clip_top = f32::from(bounds.origin.y);
                    let clip_right = clip_left + f32::from(bounds.size.width);
                    let clip_bottom = clip_top + f32::from(bounds.size.height);
                    let left = left.max(clip_left);
                    let top = top.max(clip_top);
                    let right = right.min(clip_right);
                    let bottom = bottom.min(clip_bottom);
                    if right <= left || bottom <= top {
                        return;
                    }
                    let box_bounds = Bounds::new(
                        point(px(left), px(top)),
                        size(px(right - left), px(bottom - top)),
                    );
                    window.paint_quad(fill(box_bounds, accent(palette).alpha(0.14)));
                    let border = accent(palette);
                    window.paint_quad(fill(
                        Bounds::new(point(px(left), px(top)), size(px(right - left), px(1.0))),
                        border,
                    ));
                    window.paint_quad(fill(
                        Bounds::new(
                            point(px(left), px((bottom - 1.0).max(top))),
                            size(px(right - left), px(1.0)),
                        ),
                        border,
                    ));
                    window.paint_quad(fill(
                        Bounds::new(point(px(left), px(top)), size(px(1.0), px(bottom - top))),
                        border,
                    ));
                    window.paint_quad(fill(
                        Bounds::new(
                            point(px((right - 1.0).max(left)), px(top)),
                            size(px(1.0), px(bottom - top)),
                        ),
                        border,
                    ));
                },
            )
            .absolute()
            .size_full()
            .into_any_element(),
        )
    }

    pub(super) fn panel_clear_selection(&mut self, id: PanelId, cx: &mut Context<Self>) {
        if let Some(p) = self.panels.get_mut(&id) {
            p.selection.clear();
            p.preview = None;
        }
        cx.notify();
    }
}

impl Drift {
    /// Whether the row at listing index `idx` is selected.
    pub(super) fn is_selected(&self, id: PanelId, idx: usize) -> bool {
        self.panels.get(&id).is_some_and(|panel| {
            panel
                .entries(&self.datasets)
                .get(idx)
                .is_some_and(|entry| panel.is_entry_selected(entry))
        })
    }

    /// The selection key of the row at listing index `idx`.
    pub(super) fn panel_location_at(&self, id: PanelId, idx: usize) -> Option<Location> {
        let panel = self.panels.get(&id)?;
        panel
            .entries(&self.datasets)
            .get(idx)
            .map(|entry| panel.location_of(entry))
    }

    /// Listing indices of the selected rows, in selection order.
    #[cfg(test)]
    pub(super) fn panel_selected_indices(&self, id: PanelId) -> Vec<usize> {
        self.panels
            .get(&id)
            .map(|panel| panel.selected_indices(panel.entries(&self.datasets)))
            .unwrap_or_default()
    }

    /// Listing index of the selection anchor.
    #[cfg(test)]
    pub(super) fn panel_anchor_index(&self, id: PanelId) -> Option<usize> {
        let panel = self.panels.get(&id)?;
        panel.anchor_index(panel.entries(&self.datasets))
    }

    /// Listing index of the first selected row.
    pub(super) fn panel_first_selected_index(&self, id: PanelId) -> Option<usize> {
        let panel = self.panels.get(&id)?;
        panel.first_selected_index(panel.entries(&self.datasets))
    }

    /// Replaces the panel's selection with the rows at listing `indices`,
    /// anchored at `anchor`.
    pub(super) fn set_panel_selection(
        &mut self,
        id: PanelId,
        indices: &[usize],
        anchor: Option<usize>,
    ) {
        let Some(panel) = self.panels.get(&id) else {
            return;
        };
        let rows = panel.entries(&self.datasets);
        let items = panel.locations_at(rows, indices);
        let anchor = anchor.and_then(|anchor| panel.locations_at(rows, &[anchor]).pop());
        if let Some(panel) = self.panels.get_mut(&id) {
            panel.selection.replace(items, anchor);
        }
    }
}

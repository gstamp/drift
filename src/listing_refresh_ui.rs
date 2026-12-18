use super::*;

impl Drift {
    pub(super) fn capture_listing_refresh_state(&self) -> HashMap<PanelId, ListingRefreshState> {
        let mut states: HashMap<PanelId, ListingRefreshState> = self
            .panels
            .iter()
            .map(|(id, panel)| {
                let directory = panel.current_path.clone();
                let current_path = directory.as_deref();
                let selected_paths = panel
                    .visible(&self.datasets)
                    .into_iter()
                    .filter(|(_, entry)| panel.is_entry_selected(entry))
                    .filter_map(|(_, entry)| row_target_path(current_path, entry))
                    .collect();
                let entries = panel.entries(&self.datasets);
                let entry_path = |index: usize| {
                    entries
                        .get(index)
                        .and_then(|entry| row_target_path(current_path, entry))
                };
                (
                    *id,
                    ListingRefreshState {
                        directory: directory.clone(),
                        selected_paths,
                        selection_anchor_path: panel.anchor_index(entries).and_then(entry_path),
                        preview_path: panel.preview.and_then(entry_path),
                    },
                )
            })
            .collect();
        for (id, state) in &self.session.pending_listing_refresh_states {
            if self
                .panels
                .get(id)
                .is_some_and(|panel| panel.current_path == state.directory)
            {
                states.insert(*id, state.clone());
            }
        }
        states
    }

    pub(super) fn restore_listing_refresh_state(
        &mut self,
        states: HashMap<PanelId, ListingRefreshState>,
    ) {
        let mut ready = HashMap::new();
        for (id, state) in states {
            let Some(current_path) = self.panels.get(&id).map(|panel| panel.current_path.clone())
            else {
                self.session.pending_listing_refresh_states.remove(&id);
                continue;
            };
            if current_path != state.directory {
                self.session.pending_listing_refresh_states.remove(&id);
                continue;
            }
            if current_path
                .as_deref()
                .is_some_and(|path| self.directory_read_pending(path))
            {
                self.session
                    .pending_listing_refresh_states
                    .insert(id, state);
                continue;
            }
            self.session.pending_listing_refresh_states.remove(&id);
            ready.insert(id, state);
        }
        self.apply_listing_refresh_state(ready);
    }

    pub(super) fn apply_pending_listing_refresh_state(&mut self, path: &Path) {
        let ready_ids: Vec<PanelId> = self
            .session
            .pending_listing_refresh_states
            .iter()
            .filter(|(_, state)| state.directory.as_deref() == Some(path))
            .map(|(id, _)| *id)
            .collect();
        let ready: HashMap<PanelId, ListingRefreshState> = ready_ids
            .into_iter()
            .filter_map(|id| {
                self.session
                    .pending_listing_refresh_states
                    .remove(&id)
                    .map(|state| (id, state))
            })
            .collect();
        self.restore_listing_refresh_state(ready);
    }

    pub(super) fn apply_listing_refresh_state(
        &mut self,
        states: HashMap<PanelId, ListingRefreshState>,
    ) {
        for (id, state) in states {
            let Some(current_path) = self.panels.get(&id).map(|panel| panel.current_path.clone())
            else {
                continue;
            };
            if current_path != state.directory {
                continue;
            }
            let current_path = current_path.as_deref();
            let visible = self.panel_visible(id);
            let selected: Vec<usize> = visible
                .iter()
                .filter_map(|(index, entry)| {
                    row_target_path(current_path, entry)
                        .is_some_and(|path| state.selected_paths.contains(&path))
                        .then_some(*index)
                })
                .collect();
            let index_for_path = |target: &PathBuf| {
                visible.iter().find_map(|(index, entry)| {
                    (row_target_path(current_path, entry).as_ref() == Some(target))
                        .then_some(*index)
                })
            };
            let selection_anchor = state
                .selection_anchor_path
                .as_ref()
                .and_then(index_for_path)
                .or_else(|| selected.last().copied());
            let preview = self
                .panel_entries(id)
                .iter()
                .enumerate()
                .find_map(|(index, entry)| {
                    (row_target_path(current_path, entry).as_ref() == state.preview_path.as_ref())
                        .then_some(index)
                });
            // Tree and Columns keep a path selection that a flat refresh
            // does not describe.
            if self
                .panels
                .get(&id)
                .is_some_and(|panel| !panel.uses_path_selection())
            {
                self.set_panel_selection(id, &selected, selection_anchor);
            }
            if let Some(panel) = self.panels.get_mut(&id) {
                panel.preview = preview;
            }
        }
    }

    /// Put a folder's previous rows back while its fresh read is still
    /// queued. Without this a refresh shows "Reading folder…" for a frame or
    /// two, the listing blinks, and the scroll position collapses to the top.
    /// The read replaces these rows when it lands.
    pub(super) fn keep_rows_while_reading(&mut self, previous: HashMap<String, Vec<FileEntry>>) {
        for (key, rows) in previous {
            if rows.is_empty() {
                continue;
            }
            let (_, path) = PanelView::canonical_key(&key);
            let Some(path) = path else {
                continue;
            };
            let reading = self.backend.directory_read_pending(&path)
                && self.datasets.get(&key).is_none_or(Vec::is_empty);
            if reading {
                self.datasets.insert(key, rows);
            }
        }
    }

    /// Fresh rows for `directory` replace `previous`. A subfolder whose size
    /// is being recalculated keeps its last known size until the new one
    /// arrives, so the Size column does not flash to "calculating".
    pub(super) fn carry_pending_folder_sizes(
        &self,
        directory: &Path,
        previous: Option<&[FileEntry]>,
        rows: &mut [FileEntry],
    ) {
        let Some(previous) = previous.filter(|rows| !rows.is_empty()) else {
            return;
        };
        let old_totals: HashMap<&str, &FileEntry> = previous
            .iter()
            .filter(|entry| entry.is_folder && entry.folder_totals.is_some())
            .map(|entry| (entry.view.name.as_ref(), entry))
            .collect();
        if old_totals.is_empty() {
            return;
        }
        for row in rows
            .iter_mut()
            .filter(|row| row.is_folder && row.folder_totals.is_none())
        {
            let Some(old) = old_totals.get(row.view.name.as_ref()) else {
                continue;
            };
            if !self
                .backend
                .size_pending(&directory.join(row.view.name.as_ref()))
            {
                continue;
            }
            row.folder_totals = old.folder_totals.clone();
            row.view.folders = old.view.folders.clone();
            row.view.files = old.view.files.clone();
            row.view.folder_usage = old.view.folder_usage.clone();
            row.view.size = old.view.size.clone();
            row.size_mb = old.size_mb;
        }
    }

    pub(super) fn refresh_panel_data(&mut self) {
        let listing_state = self.capture_listing_refresh_state();
        self.session.pending_listing_refresh_states.clear();
        for (id, panel) in &mut self.panels {
            if panel.listing.include_subfolders {
                if let Some(state) = listing_state.get(id) {
                    panel.listing.pending_scope_selection = Some(crate::panels::ScopedSelection {
                        names: state
                            .selected_paths
                            .iter()
                            .map(|p| p.to_string_lossy().into_owned())
                            .collect(),
                        anchor: state
                            .selection_anchor_path
                            .as_ref()
                            .map(|p| p.to_string_lossy().into_owned()),
                        preview: state
                            .preview_path
                            .as_ref()
                            .map(|p| p.to_string_lossy().into_owned()),
                    });
                }
                panel.listing.descendants = None;
            }
        }
        self.invalidate_preview_cache();
        self.invalidate_goto_directory_read(None);
        self.backend
            .invalidate(&crate::operation_impact::MutationImpact::Unknown);
        self.locations.portable_device_worker.refresh();
        self.reset_search_index();
        let previous_rows = std::mem::take(&mut self.datasets);
        self.datasets
            .insert("This PC".into(), self.this_pc_entries());
        self.directory_watch.stamps.clear();
        let panel_ids: Vec<PanelId> = self.panels.keys().copied().collect();
        {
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
            for panel in self.panels.values_mut() {
                let key = panel.current.clone();
                panel.ensure_rows(&mut store, &key);
            }
        }
        for id in panel_ids {
            self.cache_column_ancestors(id);
            self.cache_expanded_tree_directories(id);
        }
        if let Some(changed) = self
            .directory_watch
            .pending_external_refresh
            .as_ref()
            .map(|refresh| refresh.changed.clone())
        {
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
            for directory in changed {
                let key = directory.to_string_lossy().into_owned();
                store.ensure_dataset(&key, Some(&directory));
            }
        }
        self.keep_rows_while_reading(previous_rows);
        self.restore_listing_refresh_state(listing_state);
    }

    pub(super) fn refresh_affected_panel_data(
        &mut self,
        impact: &crate::operation_impact::MutationImpact,
    ) {
        let mut listing_state = self.capture_listing_refresh_state();
        let path_moves = PathMoveIndex::new(impact.path_moves());
        remap_listing_refresh_states(&mut listing_state, &path_moves);
        self.session.pending_listing_refresh_states.clear();
        if !path_moves.moves.is_empty() {
            self.remap_paths_after_moves_with_index(&path_moves);
        }

        if self
            .goto_state
            .read_pending
            .as_ref()
            .is_some_and(|(path, ..)| impact.invalidates_directory(path))
        {
            self.goto_state.read_generation =
                self.goto_state.read_generation.wrapping_add(1).max(1);
            self.goto_state.read_pending = None;
        }

        self.backend.invalidate(impact);
        // A deleted, moved or renamed folder may be a bookmark.
        self.request_bookmark_check();
        self.directory_watch
            .retry_pending
            .retain(|path, _| !impact.invalidates_directory(path));
        self.directory_watch
            .stamps
            .retain(|path, _| !impact.invalidates_directory(path));
        let stale_keys: Vec<String> = self
            .datasets
            .keys()
            .filter(|key| {
                *key != "This PC"
                    && PanelView::canonical_key(key)
                        .1
                        .is_some_and(|path| impact.invalidates_directory(&path))
            })
            .cloned()
            .collect();
        let previous_rows: HashMap<String, Vec<FileEntry>> = stale_keys
            .into_iter()
            .filter_map(|key| self.datasets.remove(&key).map(|rows| (key, rows)))
            .collect();
        self.invalidate_preview_cache_for_impact(impact);
        self.reset_search_index();

        // Selection is kept by location and the stale rows stay on screen
        // until the fresh read lands, so the selection and preview are left in
        // place; `restore_listing_refresh_state` reconciles them with the new
        // rows.
        for (id, panel) in &mut self.panels {
            if panel.listing.include_subfolders
                && panel.current_path.as_deref().is_some_and(|root| {
                    impact
                        .locations()
                        .iter()
                        .any(|location| crate::cloud_sync::path_is_within(location, root))
                        || impact.subtree_roots().iter().any(|changed| {
                            crate::cloud_sync::path_is_within(changed, root)
                                || crate::cloud_sync::path_is_within(root, changed)
                        })
                })
            {
                if let Some(state) = listing_state.get(id) {
                    panel.listing.pending_scope_selection = Some(crate::panels::ScopedSelection {
                        names: state
                            .selected_paths
                            .iter()
                            .map(|path| path.to_string_lossy().into_owned())
                            .collect(),
                        anchor: state
                            .selection_anchor_path
                            .as_ref()
                            .map(|path| path.to_string_lossy().into_owned()),
                        preview: state
                            .preview_path
                            .as_ref()
                            .map(|path| path.to_string_lossy().into_owned()),
                    });
                }
                panel.listing.descendants = None;
                if !panel.uses_path_selection() {
                    panel.selection.clear();
                }
                panel.preview = None;
            }
        }

        {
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
            for panel in self.panels.values_mut() {
                if panel
                    .current_path
                    .as_deref()
                    .is_some_and(|path| impact.invalidates_directory(path))
                {
                    let key = panel.current.clone();
                    panel.ensure_rows(&mut store, &key);
                }
            }
        }

        let panel_ids: Vec<PanelId> = self.panels.keys().copied().collect();
        for id in &panel_ids {
            self.cache_column_ancestors(*id);
            self.cache_expanded_tree_directories(*id);
        }
        let visible_columns: Vec<PathBuf> = panel_ids
            .iter()
            .filter_map(|id| {
                let panel = self.panels.get(id)?;
                (panel.view_options.view == ViewMode::Columns)
                    .then_some(panel.current_path.as_deref())
                    .flatten()
                    .map(|current| self.panel_columns_visible_chain(*id, current))
            })
            .flatten()
            .collect();
        for directory in visible_columns {
            self.ensure_column_directory(&directory);
        }
        self.keep_rows_while_reading(previous_rows);
        self.restore_listing_refresh_state(listing_state);
    }

    pub(super) fn invalidate_preview_cache_for_impact(
        &mut self,
        impact: &crate::operation_impact::MutationImpact,
    ) {
        self.previews.cache.retain(|key, _| {
            key.source
                .filesystem_path()
                .is_none_or(|path| !impact.affects_subtree(path))
        });
        self.previews.cache_order.retain(|key| {
            key.source
                .filesystem_path()
                .is_none_or(|path| !impact.affects_subtree(path))
        });
        self.previews.worker.cancel_where(|key| {
            key.source
                .filesystem_path()
                .is_some_and(|path| impact.affects_subtree(path))
        });
    }

    pub(super) fn cache_selected_external_file_identities(&mut self) {
        let mut paths = HashSet::new();
        for panel in self.panels.values() {
            if let Some(directory) = panel.current_path.as_deref() {
                for (index, entry) in panel.visible(&self.datasets) {
                    if (panel.preview == Some(index) || panel.is_entry_selected(entry))
                        && entry.path.is_none()
                    {
                        paths.insert(directory.join(entry.view.name.as_ref()));
                    }
                }
            }
            if panel.uses_path_selection() {
                paths.extend(panel.selection.native_paths());
            }
            for (tab_index, tab) in panel.tabs.iter().enumerate() {
                if tab_index == panel.active_tab {
                    continue;
                }
                let (_, Some(directory)) = PanelView::canonical_key(tab) else {
                    continue;
                };
                let Some(snapshot) = panel
                    .tabs
                    .state(tab_index)
                    .and_then(Clone::clone)
                    .filter(|snapshot| snapshot.path == *tab)
                else {
                    continue;
                };
                paths.extend(
                    snapshot
                        .selected_names
                        .iter()
                        .map(|name| directory.join(name)),
                );
                paths.extend(
                    snapshot
                        .selection_anchor_name
                        .iter()
                        .chain(snapshot.preview_name.iter())
                        .map(|name| directory.join(name)),
                );
                paths.extend(snapshot.tree_selected_paths.iter().map(PathBuf::from));
            }
        }
        self.directory_watch
            .identity_cache
            .retain(|path, _| paths.contains(path));
        for path in paths {
            if self.directory_watch.identity_cache.contains_key(&path) {
                continue;
            }
            if let Some(identity) = fs::file_identity(&path) {
                self.directory_watch.identity_cache.insert(path, identity);
            }
        }
    }

    pub(super) fn poll_directory_retry_results(&mut self) -> bool {
        let mut changed = false;
        while let Ok(completion) = self.directory_watch.retry_rx.try_recv() {
            if self.directory_watch.retry_pending.get(&completion.path)
                != Some(&completion.generation)
            {
                continue;
            }
            let current_show_hidden = self.settings.show_hidden;
            let current_show_system_files = self.settings.show_system_files;
            if completion.show_hidden != current_show_hidden
                || completion.show_system_files != current_show_system_files
            {
                let tx = self.directory_watch.retry_tx.clone();
                let path = completion.path.clone();
                let generation = completion.generation;
                thread::spawn(move || {
                    let result = fs::read_directory_snapshot(
                        &path,
                        current_show_hidden,
                        current_show_system_files,
                    );
                    let _ = tx.send(DirectoryRetryComplete {
                        path,
                        generation,
                        show_hidden: current_show_hidden,
                        show_system_files: current_show_system_files,
                        result,
                    });
                });
                continue;
            }
            self.directory_watch.retry_pending.remove(&completion.path);
            let path = completion.path;
            let external_refresh_pending = self
                .directory_watch
                .pending_external_refresh
                .as_ref()
                .is_some_and(|refresh| refresh.changed.contains(&path));
            let listing_state =
                (!external_refresh_pending).then(|| self.capture_listing_refresh_state());
            self.backend.cancel_directory_read(&path);
            let rows = self
                .backend
                .install_directory_read(&path, completion.result);
            if !external_refresh_pending {
                let folder_names = rows
                    .iter()
                    .filter(|entry| entry.is_folder)
                    .map(|entry| entry.view.name.to_string())
                    .collect();
                self.datasets
                    .insert(path.to_string_lossy().into_owned(), rows);
                // The folder's own total first: the last request is the
                // newest, and the rows on screen should be sized first.
                if let (Some(parent), Some(name)) = (path.parent(), path.file_name()) {
                    self.backend
                        .request_sizes(parent, vec![name.to_string_lossy().into_owned()]);
                }
                self.backend.request_sizes(&path, folder_names);
                if let Some(listing_state) = listing_state {
                    self.restore_listing_refresh_state(listing_state);
                    self.apply_pending_panel_selection(&path);
                }
            }

            let search_root = self
                .panels
                .get(&self.active)
                .and_then(|panel| panel.current_path.as_deref());
            if self.overlays.is(Overlay::Search)
                && search_root.is_some_and(|root| path.starts_with(root))
            {
                self.reset_search_index();
            }
            if completion.generation == self.directory_watch.retry_generation
                && self.chrome.status_message.as_deref() == Some("Retrying folder…")
            {
                self.chrome.status_message = Some(self.backend.read_dir_error(&path).map_or_else(
                    || "Folder refreshed".into(),
                    |error| format!("Could not read folder: {error}"),
                ));
            }
            changed = true;
        }
        changed
    }

    pub(super) fn poll_goto_directory_results(&mut self) -> bool {
        let mut changed = false;
        for (_, completion) in self.goto_state.read.drain() {
            let Some((pending_path, generation, pending_show_hidden, pending_show_system_files)) =
                self.goto_state.read_pending.as_ref()
            else {
                continue;
            };
            if pending_path != &completion.path
                || *generation != completion.generation
                || *pending_show_hidden != completion.show_hidden
                || *pending_show_system_files != completion.show_system_files
            {
                continue;
            }

            let current_show_hidden = self.settings.show_hidden;
            let current_show_system_files = self.settings.show_system_files;
            if completion.show_hidden != current_show_hidden
                || completion.show_system_files != current_show_system_files
            {
                self.goto_state.read_pending = Some((
                    completion.path.clone(),
                    completion.generation,
                    current_show_hidden,
                    current_show_system_files,
                ));
                self.spawn_goto_directory_read(
                    completion.path,
                    completion.generation,
                    current_show_hidden,
                    current_show_system_files,
                );
                continue;
            }

            self.goto_state.read_pending = None;
            self.backend
                .install_directory_read(&completion.path, completion.result);
            changed = true;
        }
        changed
    }

    pub(super) fn capture_external_refresh_state(
        &self,
        changed: &HashSet<PathBuf>,
    ) -> (
        Vec<listing_refresh::InactiveTabRefresh>,
        HashMap<PanelId, listing_refresh::ExternalSelectionSnapshot>,
    ) {
        let inactive_tab_snapshots: Vec<listing_refresh::InactiveTabRefresh> = self
            .panels
            .values()
            .flat_map(|panel| {
                panel
                    .tabs
                    .iter()
                    .enumerate()
                    .filter_map(|(tab_index, tab)| {
                        if tab_index == panel.active_tab {
                            return None;
                        }
                        let (_, directory) = PanelView::canonical_key(tab);
                        let directory = directory?;
                        let tab_state = panel
                            .tabs
                            .state(tab_index)
                            .and_then(Clone::clone)
                            .filter(|snapshot| snapshot.path == *tab)?;
                        let root_changed = changed.contains(&directory);
                        let changed_tree_dirs: Vec<PathBuf> = tab_state
                            .expanded_tree_dirs
                            .iter()
                            .map(PathBuf::from)
                            .filter(|path| changed.contains(path))
                            .collect();
                        if !root_changed && changed_tree_dirs.is_empty() {
                            return None;
                        }

                        let previous_rows = if root_changed {
                            self.datasets
                                .get(&directory.to_string_lossy().into_owned())
                                .cloned()
                        } else {
                            None
                        };
                        let mut previous_tree_rows = HashMap::new();
                        if let Some(rows) = previous_rows.as_ref() {
                            previous_tree_rows.insert(directory.clone(), rows.clone());
                        }
                        for tree_directory in changed_tree_dirs {
                            if let Some(rows) = self
                                .datasets
                                .get(&tree_directory.to_string_lossy().into_owned())
                            {
                                previous_tree_rows.insert(tree_directory, rows.clone());
                            }
                        }
                        Some(listing_refresh::InactiveTabRefresh {
                            tab_id: panel.tabs.id(tab_index)?,
                            tab_generation: panel.tabs.record(tab_index)?.generation,
                            directory,
                            previous_rows,
                            previous_tree_rows,
                            tab_state,
                        })
                    })
                    .collect::<Vec<_>>()
            })
            .collect();
        let selections: HashMap<PanelId, listing_refresh::ExternalSelectionSnapshot> = self
            .panels
            .iter()
            .filter(|(_, panel)| {
                panel
                    .current_path
                    .as_ref()
                    .is_some_and(|path| changed.contains(path))
                    || panel
                        .expanded_tree_dirs
                        .iter()
                        .any(|path| changed.contains(path))
                    || (panel.uses_path_selection()
                        && panel.selection.native_paths().iter().any(|path| {
                            path.parent().is_some_and(|parent| changed.contains(parent))
                        }))
            })
            .map(|(id, panel)| {
                let rows = panel.visible(&self.datasets);
                let previous_rows: Vec<FileEntry> =
                    rows.iter().map(|(_, entry)| (*entry).clone()).collect();
                let path_selection = panel.uses_path_selection();
                let selected_rows = rows
                    .iter()
                    .filter(|(_, entry)| !path_selection && panel.is_entry_selected(entry))
                    .map(|(_, entry)| (*entry).clone())
                    .collect();
                let tree_paths = if path_selection {
                    panel.selection.native_paths()
                } else {
                    Vec::new()
                };
                let tree_anchor_path = path_selection
                    .then(|| panel.selection.anchor_path())
                    .flatten();
                let preview = panel.preview.and_then(|preview| {
                    rows.iter()
                        .find(|(index, _)| *index == preview)
                        .map(|(_, entry)| (*entry).clone())
                });
                let expanded_rows: HashMap<PathBuf, Vec<FileEntry>> = changed
                    .iter()
                    .filter_map(|directory| {
                        self.datasets
                            .get(&directory.to_string_lossy().into_owned())
                            .map(|rows| (directory.clone(), rows.clone()))
                    })
                    .collect();
                let tree_selected = tree_paths
                    .iter()
                    .filter(|path| path.parent().is_some_and(|parent| changed.contains(parent)))
                    .filter_map(|path| {
                        listing_refresh::cached_tree_entry_for_path(path, &self.datasets)
                            .map(|entry| (path.clone(), entry))
                    })
                    .collect();
                let tree_anchor_changed = tree_anchor_path
                    .as_ref()
                    .and_then(|path| path.parent())
                    .is_some_and(|parent| changed.contains(parent));
                let tree_anchor = tree_anchor_changed
                    .then_some(tree_anchor_path.as_ref())
                    .flatten()
                    .and_then(|path| {
                        listing_refresh::cached_tree_entry_for_path(path, &self.datasets)
                            .map(|entry| (path.clone(), entry))
                    });
                (
                    *id,
                    listing_refresh::ExternalSelectionSnapshot {
                        directory: panel.current_path.clone(),
                        previous_rows,
                        selected_rows,
                        preview,
                        expanded_rows,
                        tree_selected,
                        tree_anchor,
                        tree_anchor_changed,
                    },
                )
            })
            .collect();
        (inactive_tab_snapshots, selections)
    }

    pub(super) fn poll_external_changes(&mut self) -> bool {
        let now = self.clock.now();
        let mut changed = Vec::new();
        let refresh_in_progress = self.directory_watch.pending_external_refresh.is_some()
            || !self.session.pending_listing_refresh_states.is_empty();
        let snapshots = (!refresh_in_progress)
            .then(|| self.directory_watch.poll_rx.try_recv().ok())
            .flatten();
        if let Some(snapshots) = snapshots {
            self.directory_watch.poll_pending = false;
            if !refresh_in_progress {
                for (directory, stamp) in snapshots {
                    // A directory seen for the first time only establishes its
                    // baseline stamp. Its listing was just read from disk
                    // during navigation/startup, so treating the first sighting
                    // as a change would re-read and re-render every folder
                    // unconditionally (~1s after each navigation).
                    let changed_since_last_poll = self
                        .directory_watch
                        .stamps
                        .get(&directory)
                        .is_some_and(|previous| previous != &stamp);
                    if changed_since_last_poll {
                        changed.push(directory.clone());
                    }
                    self.directory_watch.stamps.insert(directory, stamp);
                }
            }
        }
        if clock::directory_poll_due(self.directory_watch.next_poll, now)
            && !self.directory_watch.poll_pending
            && self.directory_watch.pending_external_refresh.is_none()
            && self.session.pending_listing_refresh_states.is_empty()
        {
            self.directory_watch.next_poll = now + clock::DIRECTORY_POLL_INTERVAL;
            let mut watched = HashSet::new();
            for panel in self.panels.values() {
                if let Some(path) = &panel.current_path {
                    watched.insert(path.clone());
                }
                if let Some(path) = panel
                    .preview
                    .and_then(|index| self.datasets.get(&panel.current)?.get(index))
                    .filter(|entry| entry.is_folder)
                    .and_then(|entry| {
                        panel
                            .current_path
                            .as_ref()
                            .and_then(|directory| row_target_path(Some(directory), entry))
                    })
                {
                    watched.insert(path);
                }
                for (tab_index, tab) in panel.tabs.iter().enumerate() {
                    let (_, path) = PanelView::canonical_key(tab);
                    if let Some(path) = path {
                        watched.insert(path);
                    }
                    if let Some(snapshot) = panel
                        .tabs
                        .state(tab_index)
                        .and_then(Option::as_ref)
                        .filter(|snapshot| snapshot.path == *tab)
                    {
                        watched.extend(snapshot.expanded_tree_dirs.iter().map(PathBuf::from));
                    }
                }
                watched.extend(panel.expanded_tree_dirs.iter().cloned());
            }
            self.directory_watch
                .stamps
                .retain(|directory, _| watched.contains(directory));
            self.directory_watch.poll_pending = true;
            if self
                .directory_watch
                .poll_tx
                .send(watched.into_iter().collect())
                .is_err()
            {
                self.directory_watch.poll_pending = false;
            }
        }
        let batch = if let Some(batch) = self.directory_watch.pending_external_refresh.take() {
            if batch.changed.iter().any(|directory| {
                self.backend.directory_read_pending(directory)
                    || self.directory_watch.retry_pending.contains_key(directory)
            }) {
                self.directory_watch.pending_external_refresh = Some(batch);
                return false;
            }
            batch
        } else {
            if changed.is_empty() {
                return false;
            }

            let changed: HashSet<PathBuf> = changed.into_iter().collect();
            let (inactive_tab_snapshots, selections) =
                self.capture_external_refresh_state(&changed);
            let mut previous_rows = HashMap::new();
            for directory in &changed {
                self.invalidate_goto_directory_read(Some(directory));
                self.backend
                    .invalidate(&crate::operation_impact::MutationImpact::subtree(
                        directory.clone(),
                    ));
                let key = directory.to_string_lossy().into_owned();
                if let Some(rows) = self.datasets.remove(&key) {
                    previous_rows.insert(key, rows);
                }
            }
            self.previews.cache.retain(|key, _| {
                !key.source
                    .filesystem_path()
                    .and_then(Path::parent)
                    .is_some_and(|parent| changed.contains(parent))
            });
            self.previews.cache_order.retain(|key| {
                !key.source
                    .filesystem_path()
                    .and_then(Path::parent)
                    .is_some_and(|parent| changed.contains(parent))
            });
            self.previews.worker.cancel_where(|key| {
                key.source
                    .filesystem_path()
                    .and_then(Path::parent)
                    .is_some_and(|parent| changed.contains(parent))
            });
            self.reset_search_index();
            {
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
                for directory in &changed {
                    let key = directory.to_string_lossy().into_owned();
                    store.ensure_dataset(&key, Some(directory));
                }
                for panel in self.panels.values_mut() {
                    let key = panel.current.clone();
                    if panel
                        .current_path
                        .as_ref()
                        .is_some_and(|path| changed.contains(path))
                    {
                        panel.ensure_rows(&mut store, &key);
                    }
                }
            }
            self.keep_rows_while_reading(previous_rows);
            let batch = PendingExternalRefresh {
                changed,
                inactive_tab_snapshots,
                selections,
            };
            if batch.changed.iter().any(|directory| {
                self.backend.directory_read_pending(directory)
                    || self.directory_watch.retry_pending.contains_key(directory)
            }) {
                self.directory_watch.pending_external_refresh = Some(batch);
                return true;
            }
            batch
        };
        for directory in &batch.changed {
            let key = directory.to_string_lossy().into_owned();
            let mut rows = self
                .backend
                .cached_directory(directory, self.listing_options())
                .or_else(|| self.datasets.get(&key).cloned())
                .unwrap_or_default();
            let folder_names = rows
                .iter()
                .filter(|entry| entry.is_folder)
                .map(|entry| entry.view.name.to_string())
                .collect();
            // The folder's own total first, so its rows are the newest request.
            if let (Some(parent), Some(name)) = (directory.parent(), directory.file_name()) {
                self.backend
                    .request_sizes(parent, vec![name.to_string_lossy().into_owned()]);
            }
            self.backend.request_sizes(directory, folder_names);
            self.carry_pending_folder_sizes(
                directory,
                self.datasets.get(&key).map(Vec::as_slice),
                &mut rows,
            );
            self.datasets.insert(key, rows);
            self.apply_pending_listing_refresh_state(directory);
        }
        let inactive_tab_snapshots = batch.inactive_tab_snapshots;
        let selections = batch.selections;
        let mut reconciliation =
            listing_refresh::Reconciliation::new(&self.directory_watch.identity_cache);
        for mut snapshot in inactive_tab_snapshots {
            let current_rows: HashMap<PathBuf, Vec<FileEntry>> = snapshot
                .previous_tree_rows
                .keys()
                .filter_map(|directory| {
                    self.datasets
                        .get(&directory.to_string_lossy().into_owned())
                        .cloned()
                        .map(|rows| (directory.clone(), rows))
                })
                .collect();
            reconciliation.restore_inactive_tab(&mut snapshot, &current_rows);

            if let Some(panel) = self
                .panels
                .values_mut()
                .find(|p| p.tabs.index_of(snapshot.tab_id).is_some())
            {
                let Some(index) = panel.tabs.index_of(snapshot.tab_id) else {
                    continue;
                };
                if index != panel.active_tab
                    && panel.tabs.get(index) == Some(&snapshot.tab_state.path)
                    && panel
                        .tabs
                        .record(index)
                        .is_some_and(|r| r.generation == snapshot.tab_generation)
                {
                    if let Some(slot) = panel.tabs.state_mut(index) {
                        *slot = Some(snapshot.tab_state);
                    }
                }
            }
        }
        for (id, snapshot) in selections {
            if self
                .panels
                .get(&id)
                .is_none_or(|panel| panel.current_path != snapshot.directory)
            {
                continue;
            }
            let rows = self.panel_visible(id);
            let current_tree_rows: HashMap<PathBuf, Vec<FileEntry>> = snapshot
                .expanded_rows
                .keys()
                .map(|directory| {
                    let rows = self
                        .datasets
                        .get(&directory.to_string_lossy().into_owned())
                        .cloned()
                        .unwrap_or_default();
                    (directory.clone(), rows)
                })
                .collect();
            let path_selection = self
                .panels
                .get(&id)
                .is_some_and(|panel| panel.uses_path_selection());
            let (tree_selected_paths, tree_anchor) = self
                .panels
                .get(&id)
                .filter(|_| path_selection)
                .map(|panel| {
                    (
                        panel.selection.native_paths(),
                        panel.selection.anchor_path(),
                    )
                })
                .unwrap_or_default();
            let restored = reconciliation.restore_active_panel(
                &snapshot,
                &rows,
                &current_tree_rows,
                tree_selected_paths,
                tree_anchor,
            );
            if path_selection {
                if let Some(panel) = self.panels.get_mut(&id) {
                    panel.selection.replace_paths(
                        restored.tree_selected_paths,
                        restored.tree_selection_anchor,
                    );
                }
            } else {
                self.set_panel_selection(id, &restored.selected_indices, restored.selection_anchor);
            }
            if let Some(panel) = self.panels.get_mut(&id) {
                panel.preview = restored.preview_index;
            }
        }
        for directory in &batch.changed {
            self.apply_pending_panel_selection(directory);
        }
        true
    }

    pub(super) fn refresh_after_shell_action(&mut self, paths: &[PathBuf]) {
        let listing_state = self.capture_listing_refresh_state();
        let directories: HashSet<PathBuf> = if paths.is_empty() {
            self.panels
                .get(&self.active)
                .and_then(|panel| panel.current_path.clone())
                .into_iter()
                .collect()
        } else {
            paths
                .iter()
                .filter_map(|path| path.parent().map(Path::to_path_buf))
                .collect()
        };
        let mut previous_rows = HashMap::new();
        for directory in &directories {
            self.invalidate_goto_directory_read(Some(directory));
            self.backend
                .invalidate(&crate::operation_impact::MutationImpact::subtree(
                    directory.clone(),
                ));
            let key = directory.to_string_lossy().into_owned();
            if let Some(rows) = self.datasets.remove(&key) {
                previous_rows.insert(key, rows);
            }
        }
        self.previews.cache.retain(|key, _| {
            !key.source
                .filesystem_path()
                .and_then(Path::parent)
                .is_some_and(|parent| directories.contains(parent))
        });
        self.previews.cache_order.retain(|key| {
            !key.source
                .filesystem_path()
                .and_then(Path::parent)
                .is_some_and(|parent| directories.contains(parent))
        });
        self.previews.worker.cancel_where(|key| {
            key.source
                .filesystem_path()
                .and_then(Path::parent)
                .is_some_and(|parent| directories.contains(parent))
        });
        self.reset_search_index();
        for directory in &directories {
            self.backend
                .request_directory_read(directory, self.listing_options());
        }
        self.keep_rows_while_reading(previous_rows);
        self.restore_listing_refresh_state(listing_state);
    }
}

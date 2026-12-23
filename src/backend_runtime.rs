use super::*;

impl Drift {
    pub(super) fn poll_backend(&mut self) -> bool {
        self.cache_selected_external_file_identities();
        let mut git_refresh_needed = self.poll_external_changes();
        let mut changed = git_refresh_needed;
        self.locations
            .portable_device_worker
            .request_discovery_if_due();
        self.locations
            .portable_device_worker
            .retry_storage_less_roots(self.panels.values().map(|panel| panel.current.as_str()));
        changed |= self.poll_cloud_storage_roots();
        changed |= self.reload_changed_portable_locations();
        changed |= self.poll_portable_device_updates();
        changed |= self.poll_subfolder_scans();

        let (directory_changed, directory_git_refresh_needed) = self.poll_directory_reads();
        changed |= directory_changed;
        git_refresh_needed |= directory_git_refresh_needed;

        changed |= self.recover_startup_targets();
        let external_changes = self.poll_external_changes();
        changed |= external_changes;
        git_refresh_needed |= external_changes;
        changed |= self.poll_navigation_search_results();
        changed |= self.poll_shell_asset_results();
        changed |= self.poll_mapped_drive_inventory();
        changed |= self.poll_network_share_inventory();
        self.request_network_shares(crate::app_startup::NetworkScanTrigger::ThisPcShown);
        changed |= self.poll_preview_results();
        changed |= self.poll_file_operation_results();
        changed |= self.poll_folder_size_results();
        changed |= self.poll_search_index();
        self.request_git_statuses(git_refresh_needed);
        changed |= self.poll_git_status_results();
        changed
    }

    fn poll_cloud_storage_roots(&mut self) -> bool {
        match self
            .locations
            .cloud_storage_roots_rx
            .as_ref()
            .map(|receiver| receiver.try_recv())
        {
            Some(Ok(roots)) => {
                self.locations.cloud_storage_roots_rx = None;
                self.locations.cloud_storage_roots = roots;
                true
            }
            Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) => {
                self.locations.cloud_storage_roots_rx = None;
                false
            }
            _ => false,
        }
    }

    fn poll_portable_device_updates(&mut self) -> bool {
        let mut changed = false;
        for update in self.locations.portable_device_worker.poll() {
            match update {
                portable_devices::PortableUpdate::Devices(Ok(devices)) => {
                    let connected: HashSet<&str> =
                        devices.iter().map(|device| device.id.as_str()).collect();
                    // Discovery runs every few seconds. Only a real change to
                    // what the window shows should trigger a redraw.
                    let this_pc_before = self.datasets.get("This PC").cloned();
                    self.previews.cache.retain(|key, _| {
                        key.source
                            .portable_device_id()
                            .is_none_or(|device_id| connected.contains(device_id))
                    });
                    self.previews.cache_order.retain(|key| {
                        key.source
                            .portable_device_id()
                            .is_none_or(|device_id| connected.contains(device_id))
                    });
                    self.previews.worker.cancel_where(|key| {
                        key.source
                            .portable_device_id()
                            .is_some_and(|device_id| !connected.contains(device_id))
                    });
                    let stale_keys: Vec<String> = self
                        .datasets
                        .keys()
                        .filter(|key| {
                            portable_devices::parse_location_key(key).is_some_and(|location| {
                                !connected.contains(location.device_id.as_str())
                            })
                        })
                        .cloned()
                        .collect();
                    // A removed server account says so in its panel, and the
                    // sign-out already reported itself, so only devices that
                    // went away on their own get a status message.
                    let disconnected_current = self.panels.values().any(|panel| {
                        portable_devices::parse_location_key(&panel.current).is_some_and(
                            |location| {
                                !connected.contains(location.device_id.as_str())
                                    && !crate::webdav::is_server_device(&location.device_id)
                            },
                        )
                    });
                    let stale_removed = !stale_keys.is_empty();
                    for key in stale_keys {
                        self.datasets.remove(&key);
                    }
                    self.datasets
                        .insert("This PC".into(), self.this_pc_entries());
                    let this_pc_changed = this_pc_before.as_ref() != self.datasets.get("This PC");
                    if disconnected_current {
                        self.chrome.status_message = Some(
                            "A portable device disconnected. Use Back or Up to leave its location."
                                .into(),
                        );
                    }
                    // A tab left on a device location can recover immediately
                    // when that same device reconnects; no extra navigation is
                    // required to request its current directory again.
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
                        for panel in self.panels.values() {
                            if portable_devices::parse_location_key(&panel.current).is_some_and(
                                |location| connected.contains(location.device_id.as_str()),
                            ) {
                                store.ensure_dataset(&panel.current, None);
                            }
                        }
                    }
                    changed |= stale_removed || disconnected_current || this_pc_changed;
                }
                portable_devices::PortableUpdate::Devices(Err(error)) => {
                    self.chrome.status_message = Some(format!(
                        "Could not check portable devices and servers: {error}"
                    ));
                    changed = true;
                }
                portable_devices::PortableUpdate::Directory {
                    key,
                    location,
                    entries,
                    replace,
                    complete,
                    error,
                } => {
                    let shown = self.panels.values().any(|panel| panel.current == key);
                    if let Some(error) = error.filter(|_| shown) {
                        self.chrome.status_message = Some(error);
                    }
                    if location.is_device_root() {
                        // Storage rows carry capacity read after the listing,
                        // so a device root is rebuilt whole once complete.
                        if complete || replace {
                            let rows = self
                                .locations
                                .portable_device_worker
                                .cached_directory(&key)
                                .map(|directory| {
                                    portable_devices::storage_file_entries(
                                        &location,
                                        &directory.entries,
                                        self.locations.portable_device_worker.storages(),
                                    )
                                })
                                .unwrap_or_default();
                            self.datasets.insert(key.clone(), rows);
                        }
                    } else {
                        let rows = portable_devices::file_entries(&location, &entries);
                        if replace {
                            self.datasets.insert(key.clone(), rows);
                        } else {
                            self.datasets.entry(key.clone()).or_default().extend(rows);
                        }
                    }
                    self.apply_pending_portable_selection(&key);
                    changed = true;
                }
            }
        }
        changed
    }

    fn poll_subfolder_scans(&mut self) -> bool {
        let mut changed = false;
        for panel in self.panels.values_mut() {
            if panel.listing.include_subfolders {
                if let Some(root) = panel
                    .current_path
                    .as_ref()
                    .filter(|path| !fs::is_recycle_bin_path(path))
                {
                    let restart = panel.listing.descendants.as_ref().is_none_or(|scan| {
                        scan.root != *root
                            || scan.hidden != self.settings.show_hidden
                            || scan.system != self.settings.show_system_files
                    });
                    if restart {
                        panel.listing.descendants = Some(listing_scope::Scan::new(
                            root.clone(),
                            self.settings.show_hidden,
                            self.settings.show_system_files,
                        ));
                        changed = true;
                    }
                    if let Some(scan) = panel.listing.descendants.as_mut() {
                        changed |= scan.poll();
                    }
                }
            } else {
                panel.listing.descendants = None;
            }
        }

        let ready: Vec<_> = self
            .panels
            .iter()
            .filter(|(_, panel)| {
                panel.listing.pending_scope_selection.is_some()
                    && panel
                        .listing
                        .descendants
                        .as_ref()
                        .is_some_and(|scan| !scan.scanning)
            })
            .map(|(id, _)| *id)
            .collect();
        for id in ready {
            let rows = self.panel_visible(id);
            let Some(panel) = self.panels.get_mut(&id) else {
                continue;
            };
            if let Some(pending) = panel.listing.pending_scope_selection.take() {
                let matches = |entry: &FileEntry, name: &str| {
                    entry
                        .path
                        .as_ref()
                        .is_some_and(|path| path.to_string_lossy() == name)
                        || entry.view.name.as_ref() == name
                };
                let selected: Vec<_> = rows
                    .iter()
                    .filter(|(_, entry)| pending.names.iter().any(|name| matches(entry, name)))
                    .map(|(_, entry)| panel.location_of(entry))
                    .collect();
                let anchor = pending.anchor.as_ref().and_then(|name| {
                    rows.iter()
                        .find(|(_, entry)| matches(entry, name))
                        .map(|(_, entry)| panel.location_of(entry))
                });
                panel.selection.replace(selected, anchor);
                panel.preview = pending.preview.as_ref().and_then(|name| {
                    rows.iter()
                        .find(|(_, entry)| matches(entry, name))
                        .map(|(index, _)| *index)
                });
                changed = true;
            }
        }
        changed
    }

    fn poll_directory_reads(&mut self) -> (bool, bool) {
        let mut changed = self.poll_directory_retry_results();
        let mut git_refresh_needed = false;
        for update in self.backend.poll_directory_reads() {
            git_refresh_needed = true;
            let failed = self.backend.read_dir_error(&update.path).is_some();
            if !failed {
                self.remember_network_share(&update.path);
            }
            self.note_bookmark_read(&update.path, failed);
            let external_refresh_pending = self
                .directory_watch
                .pending_external_refresh
                .as_ref()
                .is_some_and(|refresh| refresh.changed.contains(&update.path));
            if !external_refresh_pending {
                let key = update.path.to_string_lossy().into_owned();
                let folder_names = update
                    .rows
                    .iter()
                    .filter(|entry| entry.is_folder)
                    .map(|entry| entry.view.name.to_string())
                    .collect();
                self.backend.request_sizes(&update.path, folder_names);
                let mut rows = update.rows;
                self.carry_pending_folder_sizes(
                    &update.path,
                    self.datasets.get(&key).map(Vec::as_slice),
                    &mut rows,
                );
                self.datasets.insert(key, rows);
                self.apply_pending_listing_refresh_state(&update.path);
                self.apply_pending_panel_selection(&update.path);
                self.apply_pending_column_first_item(&update.path);
            }
            changed = true;
        }
        (changed, git_refresh_needed)
    }

    fn poll_navigation_search_results(&mut self) -> bool {
        let mut changed = self.poll_goto_directory_results();
        self.request_goto_index_poll();
        changed |= self.poll_goto_index_replies();
        changed
    }

    fn poll_shell_asset_results(&mut self) -> bool {
        let mut changed = false;
        for (extension, result) in self.shell_assets.icon_worker.drain() {
            let image = result
                .png
                .map(|bytes| Arc::new(Image::from_bytes(ImageFormat::Png, bytes)));
            self.shell_assets
                .icon_cache
                .insert(extension.clone(), image);
            self.shell_assets
                .type_cache
                .insert(extension, result.type_name.map(SharedString::from));
            changed = true;
        }
        for (key, png) in self.shell_assets.path_icon_worker.drain() {
            let bytes = png.as_ref().map_or(0, Vec::len);
            let image = png.map(|png| Arc::new(Image::from_bytes(ImageFormat::Png, png)));
            self.shell_assets.path_icon_cache.insert(key, image, bytes);
            changed = true;
        }
        for (key, image) in self.thumbnails.worker.drain() {
            let retired = self.thumbnails.cache.insert(key, image);
            self.thumbnails.retired.extend(retired);
            changed = true;
        }
        for (_, result) in self.shell_assets.shortcut_worker.drain() {
            self.shell_assets
                .shortcut_targets
                .insert(result.path.clone(), result.target);
            let image = result
                .icon
                .map(|bytes| Arc::new(Image::from_bytes(ImageFormat::Png, bytes)));
            self.shell_assets.shortcut_icons.insert(result.path, image);
            changed = true;
        }
        changed |= self.photo_dimensions.poll();
        changed
    }

    fn poll_mapped_drive_inventory(&mut self) -> bool {
        match self
            .locations
            .mapped_drive_rx
            .as_ref()
            .map(|receiver| receiver.try_recv())
        {
            Some(Ok(drives)) => {
                self.locations.mapped_drive_rx = None;
                self.apply_mapped_drives(drives);
                true
            }
            Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) => {
                self.locations.mapped_drive_rx = None;
                false
            }
            _ => false,
        }
    }

    /// Show mapped drives' labels and capacity in This PC and the sidebar.
    pub(super) fn apply_mapped_drives(&mut self, drives: Vec<fs::NetworkDriveInfo>) {
        if drives.is_empty() {
            return;
        }
        let listing_state = self.capture_listing_refresh_state();
        for drive in drives {
            if let Some(usage) = drive.usage {
                self.locations
                    .drive_inventory
                    .usage_by_letter
                    .insert(drive.letter, usage);
            }
            self.locations.network_drives.insert(drive.letter, drive);
        }
        let entries = self.this_pc_entries();
        self.datasets.insert("This PC".into(), entries);
        self.restore_listing_refresh_state(listing_state);
    }

    fn poll_network_share_inventory(&mut self) -> bool {
        match self
            .locations
            .network_share_rx
            .as_ref()
            .map(|(_, receiver)| receiver.try_recv())
        {
            Some(Ok(result)) => {
                let listing_state = self.capture_listing_refresh_state();
                self.locations.network_share_rx = None;
                let scan = result.scan;
                let retried = result.retried;
                let inventory = result.inventory;
                if scan == fs::NetworkScan::Full {
                    self.locations.network_full_scan_applied = true;
                }
                self.locations.drive_inventory = inventory.drives;
                // `fs::network_inventory` already adds every remembered share to its result, so
                // this normally finds nothing missing. It is a safety net, not the main path. Only a
                // fast result is checked, and a re-run (`retried`) is never checked again, so it
                // runs at most once.
                let needs_refresh = scan == fs::NetworkScan::Fast
                    && !retried
                    && self.settings.known_network_shares.iter().any(|root| {
                        !inventory.shares.iter().any(|share| {
                            share.path.as_ref().is_some_and(|path| {
                                path.to_string_lossy().eq_ignore_ascii_case(root)
                            })
                        })
                    });
                self.locations.network_shares = fs::shares_after_scan(
                    std::mem::take(&mut self.locations.network_shares),
                    inventory.shares,
                    scan,
                    self.locations.network_full_scan_applied,
                    &self.settings.known_network_shares,
                );
                self.locations.network_drives = inventory
                    .mapped_drives
                    .into_iter()
                    .map(|drive| (drive.letter, drive))
                    .collect();
                let entries = self.this_pc_entries();
                self.datasets.insert("This PC".into(), entries);
                self.restore_listing_refresh_state(listing_state);
                if needs_refresh {
                    self.start_network_share_scan(fs::NetworkScan::Fast, true);
                }
                true
            }
            Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) => {
                // The browse thread ended without a result. Forget a lost full walk, so the
                // next This PC poll can start it again.
                if let Some((scan, _)) = self.locations.network_share_rx.take() {
                    if scan == fs::NetworkScan::Full {
                        self.locations.network_full_scan_started = false;
                    }
                }
                false
            }
            _ => false,
        }
    }

    fn poll_preview_results(&mut self) -> bool {
        let mut changed = false;
        // A result, or a request the worker skipped, settles its key and changes what is shown.
        let pending_before = self.previews.worker.pending_len();
        for (key, result) in self.previews.worker.drain() {
            self.cache_preview(key, result);
        }
        changed |= self.previews.worker.pending_len() != pending_before;
        for (root, result) in self.git.diff_worker.drain() {
            self.cache_git_diff(root, result);
            changed = true;
        }
        changed
    }

    fn poll_file_operation_results(&mut self) -> bool {
        let mut changed = false;
        while let Ok(completed) = self.operations_hub.rx.try_recv() {
            self.apply_operation_completion(completed);
            changed = true;
        }
        // Redraw for job progress and timed card/pill states only when
        // something visible changed, not on every poll while a job runs.
        let now = self.clock.now();
        let visible_change = self
            .operations_hub
            .jobs
            .take_visible_change(now, self.overlays.is(Overlay::OperationList));
        self.sync_operation_taskbar(now);
        changed || visible_change
    }

    fn poll_folder_size_results(&mut self) -> bool {
        let mut changed = false;
        for update in self.backend.poll_sizes() {
            let (Some(dir), Some(name)) = (update.path.parent(), update.path.file_name()) else {
                continue;
            };
            let key = dir.to_string_lossy();
            let name = name.to_string_lossy();
            if let Some(rows) = self.datasets.get_mut(key.as_ref()) {
                if let Some(row) = rows
                    .iter_mut()
                    .find(|entry| entry.view.name.as_ref() == name.as_ref())
                {
                    let (size, mb) = fs::format_size(update.bytes);
                    row.folder_totals = update.known.then_some(FolderTotals {
                        bytes: update.bytes,
                        folders: update.folders,
                        files: update.files,
                        complete: update.complete,
                    });
                    if update.known {
                        let marker = if update.complete { "" } else { "≥ " };
                        row.view.folders =
                            format!("{marker}{}", fs::format_count(update.folders)).into();
                        row.view.files =
                            format!("{marker}{}", fs::format_count(update.files)).into();
                        row.view.folder_usage = format!("{marker}{size}").into();
                        row.view.size = format!("{marker}{size}").into();
                    } else {
                        row.view.folders = "Partial".into();
                        row.view.files = "Partial".into();
                        row.view.folder_usage = "Partial".into();
                        row.view.size = "Partial".into();
                    }
                    row.size_mb = mb;
                    changed = true;
                }
            }
        }
        // Read after the drain: a scan that started or ended adds or clears
        // "calculating" marks.
        changed |= self.backend.take_size_pending_changed();
        changed
    }

    fn poll_search_index(&mut self) -> bool {
        let now = self.clock.now();
        self.request_content_index_poll();
        let mut changed = self.poll_content_index_replies();
        if self.overlays.is(Overlay::Search)
            && !self.search.text().is_empty()
            && self.search_state.query_stale_during_indexing
            && !self.search_state.query_pending
            && self.search_state.content_scanning
            && clock::search_results_stale(self.search_state.query_stale_since, now)
        {
            self.search_state.query_key = None;
            self.search_state.query_results = None;
            self.search_state.query_stale_during_indexing = false;
            self.search_state.query_stale_since = None;
            changed = true;
        }
        changed
    }
}

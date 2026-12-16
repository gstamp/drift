use super::*;
use crate::listing_sort::group_label;

impl Drift {
    #[allow(clippy::too_many_lines)]
    pub(super) fn run_action(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let active = self.active;
        if self
            .panels
            .get(&active)
            .and_then(|panel| panel.current_path.as_deref())
            .is_some_and(|path| fs::unc_server_path(path).is_some())
            && !server_location_allows_action(id)
        {
            self.chrome.status_message = Some("Open a share to manage its files".into());
            cx.notify();
            return;
        }
        let in_recycle_bin = self
            .panels
            .get(&active)
            .and_then(|panel| panel.current_path.as_deref())
            .is_some_and(fs::is_recycle_bin_path);
        if in_recycle_bin && !recycle_bin_allows_action(id) {
            self.chrome.status_message =
                Some("Recycle Bin entries support Restore and path copy".into());
            cx.notify();
            return;
        }
        let in_archive = self
            .panels
            .get(&active)
            .and_then(|panel| panel.current_path.as_deref())
            .is_some_and(archives::is_location);
        if in_archive && !archive_location_allows_action(id) {
            self.chrome.status_message = Some(format!(
                "{}. Copy items out to change them.",
                archives::READ_ONLY_MESSAGE
            ));
            cx.notify();
            return;
        }
        if self.run_portable_action(id, window, cx) {
            return;
        }
        match id {
            "file.undo" => {
                self.queue_file_history(file_history::HistoryDirection::Undo);
                cx.notify();
            }
            "file.redo" => {
                self.queue_file_history(file_history::HistoryDirection::Redo);
                cx.notify();
            }
            "filter.focus" => {
                if let Some(p) = self.panels.get(&active) {
                    window.focus(&p.listing.file_filter.read(cx).focus_handle(cx), cx);
                }
            }
            "listing.subfolders" => self.panel_toggle_subfolders(active, cx),
            "content.zoom-in" => self.panel_zoom(active, render::CONTENT_ZOOM_STEP, cx),
            "content.zoom-out" => self.panel_zoom(active, -render::CONTENT_ZOOM_STEP, cx),
            "inspector.layout" => {
                if let Some(p) = self.panels.get_mut(&active) {
                    p.inspector_layout = if p.inspector_layout == "right" {
                        "bottom"
                    } else {
                        "right"
                    }
                    .into();
                }
                self.save_layout();
                cx.notify();
            }
            "preview.toggle" | "inspector.toggle" => self.panel_toggle_preview(active, cx),
            "quick.open" => {
                self.toggle_quick_commands(window, cx);
            }
            "inspector.details" => {
                self.inspector_state.details = !self.inspector_state.details;
                cx.notify();
            }
            "inspector.word-wrap" => {
                self.settings.inspector_word_wrap = !self.settings.inspector_word_wrap;
                self.save_settings();
                cx.notify();
            }
            "inspector.whitespace" => {
                self.settings.inspector_whitespace = !self.settings.inspector_whitespace;
                self.save_settings();
                cx.notify();
            }
            "inspector.line-numbers" => {
                self.settings.inspector_line_numbers = !self.settings.inspector_line_numbers;
                self.save_settings();
                cx.notify();
            }
            "inspector.filter" => {
                if self.inspector_state.filter_open.remove(&active) {
                    self.inspector_state.filters.remove(&active);
                    if let Some(input) = self.inspector_state.filter_inputs.get(&active).cloned() {
                        input.update(cx, |input, cx| input.set_value("", window, cx));
                    }
                } else {
                    self.inspector_state.filter_open.insert(active);
                }
                cx.notify();
            }
            "inspector.image-minimap" => {
                self.inspector_state.minimap = !self.inspector_state.minimap;
                cx.notify();
            }
            "inspector.image-scale" => self.panel_set_preview_fit(
                active,
                !self
                    .panels
                    .get(&active)
                    .is_some_and(|panel| panel.preview_fit),
                cx,
            ),
            "state.clear-bookmarks" => {
                self.confirm_clear = Some("bookmarks");
                cx.notify();
            }
            "state.clear-recents" => {
                self.confirm_clear = Some("recents");
                cx.notify();
            }
            "state.clear-folder-views" => {
                self.confirm_clear = Some("folder-views");
                cx.notify();
            }
            "fullscreen.toggle" => {
                toggle_window_fullscreen(window);
                cx.notify();
            }
            "palette.open" => {
                self.remember_inline_focus(window, cx);
                self.close_other_overlays();
                self.open_overlay(Overlay::CommandPalette);
                self.pickers.palette_sel = 0;
                self.pickers.palette_scroll.scroll_to_item(0);
                self.pickers.palette.input.update(cx, |input, cx| {
                    input.set_selected_range(0..input.value().len(), cx);
                });
                let h = self.pickers.palette.input.read(cx).focus_handle(cx);
                window.focus(&h, cx);
                cx.notify();
            }
            "goto.open" => {
                self.close_overlays();
                self.open_overlay(Overlay::GoTo);
                self.goto_state.sel = 0;
                let h = self.goto_state.query.input.read(cx).focus_handle(cx);
                window.focus(&h, cx);
                cx.notify();
            }
            "navigation.folder-dropdown" => {
                if let Some(panel) = self.panels.get(&active) {
                    let key = panel.current.clone();
                    let position = self
                        .layout_cache
                        .measures(active)
                        .breadcrumb_dropdown_anchor
                        .get();
                    self.show_breadcrumb_menu(active, key, true, position, window, cx);
                }
            }
            "selection.toggle-cursor" | "selection.cursor-up" | "selection.cursor-down" => {
                let view = self
                    .panels
                    .get(&active)
                    .map(|panel| panel.view_options.view);
                if matches!(view, Some(ViewMode::Tree | ViewMode::Columns)) {
                    self.chrome.status_message =
                        Some("Keyboard selection with Ctrl works in list and grid views".into());
                    cx.notify();
                    return;
                }
                match id {
                    "selection.toggle-cursor" => self.panel_toggle_cursor(active, cx),
                    "selection.cursor-up" => self.panel_move_cursor(active, -1, cx),
                    _ => self.panel_move_cursor(active, 1, cx),
                }
            }
            "navigation.up" => self.panel_go_parent(active, cx),
            "navigation.back" => self.panel_go_relative_history(active, false, cx),
            "navigation.forward" => self.panel_go_relative_history(active, true, cx),
            "search.open" => {
                let Some(panel) = self.panels.get(&active) else {
                    return;
                };
                if panel
                    .current_path
                    .as_deref()
                    .is_none_or(fs::is_recycle_bin_path)
                {
                    return;
                }
                let recursive = panel.listing.include_subfolders;
                self.close_overlays();
                if !recursive {
                    self.panel_toggle_subfolders(active, cx);
                }
                // Hierarchical views do not render the flattened scope.
                if self.panels.get(&active).is_some_and(|panel| {
                    matches!(panel.view_options.view, ViewMode::Tree | ViewMode::Columns)
                }) {
                    self.panel_set_view(active, ViewMode::Details, cx);
                }
                if let Some(panel) = self.panels.get(&active) {
                    window.focus(&panel.listing.file_filter.read(cx).focus_handle(cx), cx);
                }
                cx.notify();
            }
            "search.fuzzy" => {
                self.close_overlays();
                self.open_overlay(Overlay::Search);
                self.search_offset = 0;
                self.search_sel = 0;
                self.search_selected_path = None;
                self.search_scroll_target = Some(0);
                self.ensure_search_indexed();
                let h = self.search.input.read(cx).focus_handle(cx);
                window.focus(&h, cx);
                cx.notify();
            }
            "rename.open" => {
                self.start_inline_rename(window, cx);
            }
            "rename.batch" => {
                if !self.panel_selected_rows(active).is_empty() {
                    self.close_overlays();
                    self.open_overlay(Overlay::Rename);
                    window.focus(&self.rename.find.input.read(cx).focus_handle(cx), cx);
                    cx.notify();
                }
            }
            "rename.sequential" => self.start_sequential_rename(window, cx),
            "rename.next" if self.rename.inline.is_some() => {
                self.advance_inline_rename(1, window, cx)
            }
            "rename.previous" if self.rename.inline.is_some() => {
                self.advance_inline_rename(-1, window, cx)
            }
            "rename.insert-id" => {
                self.insert_inline_value(rename_commands::Insertion::IncrementalId, window, cx)
            }
            "rename.insert-current-date" => {
                self.insert_inline_value(rename_commands::Insertion::CurrentDate, window, cx)
            }
            "rename.insert-created-date" => {
                self.insert_inline_value(rename_commands::Insertion::CreatedDate, window, cx)
            }
            "rename.insert-modified-date" => {
                self.insert_inline_value(rename_commands::Insertion::ModifiedDate, window, cx)
            }
            "rename.next" => self.move_rename_prompt(1, window, cx),
            "rename.previous" => self.move_rename_prompt(-1, window, cx),
            "file.open" => self.panel_open_selected(active, cx),
            "file.copy" => self.set_file_clipboard(fs::TransferMode::Copy, cx),
            "file.cut" => self.set_file_clipboard(fs::TransferMode::Move, cx),
            "file.paste" => self.paste_files(cx),
            "file.paste-shortcut" => self.paste_shortcuts(cx),
            "file.duplicate" => self.duplicate_files(cx),
            "file.extract-here" => self.extract_selected_archives(false, cx),
            "file.extract-folder" => self.extract_selected_archives(true, cx),
            "file.compress" => self.compress_selected(cx),
            "file.copy-next-panel" => {
                self.transfer_selected_to_neighbor_panel(1, fs::TransferMode::Copy);
                cx.notify();
            }
            "file.copy-previous-panel" => {
                self.transfer_selected_to_neighbor_panel(-1, fs::TransferMode::Copy);
                cx.notify();
            }
            "file.move-next-panel" => {
                self.transfer_selected_to_neighbor_panel(1, fs::TransferMode::Move);
                cx.notify();
            }
            "file.move-previous-panel" => {
                self.transfer_selected_to_neighbor_panel(-1, fs::TransferMode::Move);
                cx.notify();
            }
            "file.delete" => {
                let paths = self
                    .panel_selected_rows(active)
                    .into_iter()
                    .map(|(path, _)| path)
                    .collect();
                self.queue_delete(paths);
                cx.notify();
            }
            "file.permanent-delete" => {
                if self.operations_hub.pending {
                    self.chrome.status_message =
                        Some("Wait for the current file operation to finish".into());
                    cx.notify();
                    return;
                }
                let paths = self
                    .panel_selected_rows(active)
                    .into_iter()
                    .map(|(path, _)| path)
                    .collect::<Vec<_>>();
                self.queue_permanent_delete(paths, windows_tab_drag::handle(window));
                cx.notify();
            }
            "operations.show" => {
                self.open_operation_list();
                cx.notify();
            }
            "file.empty-trash" => {
                if self.operations_hub.pending {
                    self.chrome.status_message =
                        Some("Wait for the current file operation to finish".into());
                    cx.notify();
                    return;
                }
                match fs::recycle_bin_item_count() {
                    Some(0) => self.chrome.status_message = Some("Recycle Bin is empty".into()),
                    Some(count) => {
                        self.queue_empty_recycle_bin(count, windows_tab_drag::handle(window))
                    }
                    None => {
                        self.chrome.status_message =
                            Some("Could not inspect the Recycle Bin".into())
                    }
                }
                cx.notify();
            }
            "file.restore-trash" => {
                let ids = self
                    .panel_selected_rows(active)
                    .into_iter()
                    .map(|(path, _)| path)
                    .collect::<Vec<_>>();
                if ids.is_empty() {
                    self.chrome.status_message =
                        Some("Select one or more Recycle Bin items to restore".into());
                    cx.notify();
                } else {
                    self.queue_restore(Some(ids), cx);
                }
            }
            "file.restore-trash-all" => self.queue_restore(None, cx),
            "file.new-folder" | "file.new-file" => {
                if let Some(dir) = self.panel_directory(active) {
                    let (prompt, value) = if id == "file.new-folder" {
                        (NamePrompt::NewFolder(dir), "New folder".to_string())
                    } else {
                        (NamePrompt::NewFile(dir), "New file.txt".to_string())
                    };
                    self.start_name_prompt(prompt, value, window, cx);
                } else {
                    self.chrome.status_message =
                        Some("Open a folder before creating an item".into());
                    cx.notify();
                }
            }
            "file.copy-path" | "file.copy-path-smart" => {
                let paths = self
                    .panel_selected_rows(active)
                    .into_iter()
                    .map(|(path, _)| path)
                    .collect::<Vec<_>>();
                let fallback = self
                    .panels
                    .get(&active)
                    .and_then(|p| p.current_path.as_deref());
                let text = if id == "file.copy-path-smart" {
                    fs::smart_path_text(&paths, fallback)
                } else if paths.is_empty() {
                    fallback
                        .map(|path| path.to_string_lossy().into_owned())
                        .unwrap_or_default()
                } else {
                    paths
                        .iter()
                        .map(|path| path.to_string_lossy())
                        .collect::<Vec<_>>()
                        .join("\n")
                };
                if !text.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                    self.operations_hub.pending_transfer = None;
                    self.chrome.status_message = Some("Path copied".to_string());
                }
                cx.notify();
            }
            "config.create" => {
                if self.operations_hub.pending {
                    self.chrome.status_message =
                        Some("Wait for the current file operation to finish".into());
                    cx.notify();
                    return;
                }
                let path = self.config_store.settings_path();
                let detail = format!(
                    "Create a default configuration file at {}? Existing files are never overwritten.",
                    path.display()
                );
                let owner = windows_tab_drag::handle(window);
                self.begin_file_operation();
                self.chrome.status_message = Some("Waiting for configuration confirmation…".into());
                let tx = self.operations_hub.tx.clone();
                thread::spawn(move || {
                    let complete =
                        if confirm_destructive_action("Create default config file", &detail, owner)
                        {
                            match config::create_default_config(&path) {
                                Ok(()) => file_operations::Completion::message(format!(
                                    "Default configuration created at {}",
                                    path.display()
                                ))
                                .with_mutation_impact(
                                    crate::operation_impact::MutationImpact::from_changed_paths(
                                        [path.clone()],
                                        [],
                                    ),
                                ),
                                Err(error) => file_operations::Completion::error(format!(
                                    "Could not create configuration: {error}"
                                )),
                            }
                        } else {
                            file_operations::Completion::message("Configuration creation canceled")
                        };
                    let _ = tx.send(complete);
                });
                cx.notify();
            }
            "setup.open" => {
                let previous_context_menu = self.settings.windows_shell.context_menu;
                self.chrome.status_message =
                    match setup::run(previous_context_menu, &mut setup::WindowsPrompt) {
                        Ok(Some(result)) => {
                            self.settings.windows_shell.context_menu = result.context_menu_enabled;
                            self.save_settings();
                            Some(
                                if result.installed {
                                    "Drift setup completed"
                                } else {
                                    "Drift integrations removed"
                                }
                                .into(),
                            )
                        }
                        Ok(None) => Some("Drift setup canceled".into()),
                        Err(error) => {
                            if let Some(context_menu_enabled) = error.context_menu_enabled {
                                self.settings.windows_shell.context_menu = context_menu_enabled;
                                self.save_settings();
                            }
                            Some(format!("Drift setup failed: {}", error.message))
                        }
                    };
                cx.notify();
            }
            "file.terminal" => {
                let path = self
                    .panel_selected_rows(active)
                    .first()
                    .map(|(path, is_dir)| {
                        if *is_dir {
                            path.clone()
                        } else {
                            path.parent().unwrap_or(path).to_path_buf()
                        }
                    })
                    .or_else(|| self.panel_directory(active));
                if let Some(path) = path {
                    if let Err(error) = fs::open_terminal(
                        &path,
                        self.settings.terminal_profile.key(),
                        &self.settings.terminal_custom_program,
                    ) {
                        self.chrome.status_message = Some(error.to_string());
                    }
                }
                cx.notify();
            }
            "file.properties" => {
                if let Some((path, _)) = self.panel_selected_rows(active).first() {
                    if let Err(error) = fs::show_properties(path) {
                        self.chrome.status_message = Some(error.to_string());
                    }
                }
                cx.notify();
            }
            "file.reveal" => {
                if let Some((path, _)) = self.panel_selected_rows(active).first() {
                    if let Err(error) = fs::reveal_in_explorer(path) {
                        self.chrome.status_message = Some(error.to_string());
                    }
                }
                cx.notify();
            }
            "file.pin" => {
                let path = self
                    .panel_selected_rows(active)
                    .first()
                    .and_then(|(path, is_dir)| is_dir.then(|| path.clone()))
                    .or_else(|| self.panel_directory(active));
                if let Some(path) = path {
                    self.toggle_bookmark(&path);
                }
                cx.notify();
            }
            "options.open" => {
                self.close_overlays();
                self.open_overlay(Overlay::Options);
                cx.notify();
            }
            "tab.new" => self.panel_new_tab(active, window, cx),
            "tab.duplicate" => self.panel_duplicate_tab(active, window, cx),
            "tab.duplicate-window" => self.duplicate_tab_in_new_window(active, cx),
            "tab.move-left" => self.panel_move_active_tab(active, true, cx),
            "tab.move-right" => self.panel_move_active_tab(active, false, cx),
            "tab.close" => {
                let t = self.panels.get(&active).map_or(0, |p| p.active_tab);
                self.panel_close_tab(active, t, window, cx);
            }
            "tab.close-left" => self.panel_close_left_tabs(active, cx),
            "tab.close-right" => self.panel_close_right_tabs(active, cx),
            "tab.close-others" => self.panel_close_other_tabs(active, cx),
            "tab.close-all" => self.panel_close_all_tabs(active, window, cx),
            "tab.reopen" => self.reopen_closed_tab(0, window, cx),
            "tab.search" => {
                self.close_overlays();
                self.open_overlay(Overlay::TabSwitcher(active));
                self.pickers.tab_switcher.reset_text();
                let matching_tabs = self.tab_switcher_matches(active);
                self.pickers.tab_switcher.input.update(cx, |state, cx| {
                    state.set_value("", window, cx);
                    state.set_placeholder(
                        format!("Search {} tabs...", matching_tabs.len()),
                        window,
                        cx,
                    );
                });
                let active_tab = self.panels.get(&active).map_or(0, |panel| panel.active_tab);
                self.pickers.tab_switcher_sel = matching_tabs
                    .iter()
                    .position(|(panel, tab)| *panel == active && *tab == active_tab)
                    .unwrap_or(0);
                self.pickers
                    .tab_switcher_scroll
                    .scroll_to_item(self.pickers.tab_switcher_sel);
                let focus = self.pickers.tab_switcher.input.read(cx).focus_handle(cx);
                window.focus(&focus, cx);
                cx.notify();
            }
            "tab.first" => self.panel_activate_tab(active, 0, window, cx),
            "tab.last" => {
                if let Some(index) = self
                    .panels
                    .get(&active)
                    .and_then(|panel| panel.tabs.len().checked_sub(1))
                {
                    self.panel_activate_tab(active, index, window, cx);
                }
            }
            "tab.next" => {
                if let Some(panel) = self.panels.get(&active) {
                    let count = panel.tabs.len();
                    if count > 1 {
                        self.panel_activate_tab(active, (panel.active_tab + 1) % count, window, cx);
                    }
                }
            }
            action if action.starts_with("tab.select-") => {
                if let Ok(number) = action["tab.select-".len()..].parse::<usize>() {
                    let index = number.saturating_sub(1);
                    if self
                        .panels
                        .get(&active)
                        .is_some_and(|panel| index < panel.tabs.len())
                    {
                        self.panel_activate_tab(active, index, window, cx);
                    }
                }
            }
            "panel.split-v" => self.split_active(active, SplitDir::SideBySide, window, cx),
            "panel.split-h" => self.split_active(active, SplitDir::Stacked, window, cx),
            "panel.focus-left" => {
                self.focus_panel_direction(tab_workspace::PanelFocusDirection::Left, cx)
            }
            "panel.focus-right" => {
                self.focus_panel_direction(tab_workspace::PanelFocusDirection::Right, cx)
            }
            "panel.focus-up" => {
                self.focus_panel_direction(tab_workspace::PanelFocusDirection::Up, cx)
            }
            "panel.focus-down" => {
                self.focus_panel_direction(tab_workspace::PanelFocusDirection::Down, cx)
            }
            "panel.equalize-all" => {
                self.tree.equalize_all();
                self.save_layout();
                self.sync_active_saved_layout_ratios();
                cx.notify();
            }
            "panel.equalize-siblings" => {
                if self.tree.equalize_siblings(active) {
                    self.save_layout();
                    self.sync_active_saved_layout_ratios();
                    cx.notify();
                }
            }
            "panel.close" => self.close_panel(active, window, cx),
            "view.details" => self.panel_set_view(active, ViewMode::Details, cx),
            "view.list" => self.panel_set_view(active, ViewMode::List, cx),
            "view.grid" => self.panel_set_view(active, ViewMode::Grid, cx),
            "view.columns" => self.panel_set_view(active, ViewMode::Columns, cx),
            "view.tree" => self.panel_set_view(active, ViewMode::Tree, cx),
            "group.none" => self.panel_set_group(active, GroupBy::None, cx),
            "group.name" => self.panel_set_group(active, GroupBy::Name, cx),
            "group.type" => self.panel_set_group(active, GroupBy::Type, cx),
            "group.size" => self.panel_set_group(active, GroupBy::Size, cx),
            "group.modified" => self.panel_set_group(active, GroupBy::Modified, cx),
            "group.created" => self.panel_set_group(active, GroupBy::Created, cx),
            "group.accessed" => self.panel_set_group(active, GroupBy::Accessed, cx),
            "group.total-items" => self.panel_set_group(active, GroupBy::TotalItems, cx),
            "group.volume-usage" => self.panel_set_group(active, GroupBy::VolumeUsage, cx),
            "group.folder-usage" => self.panel_set_group(active, GroupBy::FolderUsage, cx),
            "group.free-space" => self.panel_set_group(active, GroupBy::FreeSpace, cx),
            "group.filesystem" => self.panel_set_group(active, GroupBy::FileSystem, cx),
            "group.date-deleted" => self.panel_set_group(active, GroupBy::DateDeleted, cx),
            "group.original-location" => {
                self.panel_set_group(active, GroupBy::OriginalLocation, cx)
            }
            "group.expand-all" => {
                if let Some(panel) = self.panels.get_mut(&active) {
                    panel.collapsed_groups.clear();
                }
                self.save_folder_preferences(active);
                cx.notify();
            }
            "group.collapse-all" => {
                let labels: HashSet<String> = self
                    .panel_visible(active)
                    .iter()
                    .filter_map(|(_, entry)| {
                        self.panels
                            .get(&active)
                            .and_then(|panel| group_label(entry, panel.view_options.group_by))
                    })
                    .collect();
                if let Some(panel) = self.panels.get_mut(&active) {
                    panel.collapsed_groups = labels;
                }
                self.save_folder_preferences(active);
                cx.notify();
            }
            "sort.name" => self.panel_sort(active, SortKey::Name, cx),
            "sort.type" => self.panel_sort(active, SortKey::Type, cx),
            "sort.date" => self.panel_sort(active, SortKey::Modified, cx),
            "sort.created" => self.panel_sort(active, SortKey::Created, cx),
            "sort.accessed" => self.panel_sort(active, SortKey::Accessed, cx),
            "sort.total-items" => self.panel_sort(active, SortKey::TotalItems, cx),
            "sort.folders" => self.panel_sort(active, SortKey::Folders, cx),
            "sort.files" => self.panel_sort(active, SortKey::Files, cx),
            "sort.volume-usage" => self.panel_sort(active, SortKey::VolumeUsage, cx),
            "sort.percent-full" => self.panel_sort(active, SortKey::PercentFull, cx),
            "sort.folder-usage" => self.panel_sort(active, SortKey::FolderUsage, cx),
            "sort.free-space" => self.panel_sort(active, SortKey::FreeSpace, cx),
            "sort.filesystem" => self.panel_sort(active, SortKey::FileSystem, cx),
            "sort.size" => self.panel_sort(active, SortKey::Size, cx),
            "sort.date-deleted" => self.panel_sort(active, SortKey::DateDeleted, cx),
            "sort.original-location" => self.panel_sort(active, SortKey::OriginalLocation, cx),
            "sort.cycle-folder-order" => {
                if let Some(panel) = self.panels.get_mut(&active) {
                    panel.view_options.folder_order = match panel.view_options.folder_order {
                        FolderOrder::FoldersFirst => FolderOrder::FilesFirst,
                        FolderOrder::FilesFirst => FolderOrder::Mixed,
                        FolderOrder::Mixed => FolderOrder::FoldersFirst,
                    };
                    self.save_folder_preferences(active);
                }
                cx.notify();
            }
            "filter.all" => self.panel_set_filter(active, FilterMode::All, cx),
            "filter.files" => {
                let mode = if self
                    .panels
                    .get(&active)
                    .is_some_and(|p| p.listing.filter == FilterMode::FilesOnly)
                {
                    FilterMode::All
                } else {
                    FilterMode::FilesOnly
                };
                self.panel_set_filter(active, mode, cx);
            }
            "visibility.files.toggle" => {
                let visible = self
                    .panels
                    .get(&active)
                    .is_some_and(|panel| panel.listing.show_files);
                self.panel_set_visibility(active, Some(!visible), None, cx);
            }
            "visibility.folders.toggle" => {
                let visible = self
                    .panels
                    .get(&active)
                    .is_some_and(|panel| panel.listing.show_folders);
                self.panel_set_visibility(active, None, Some(!visible), cx);
            }
            "filter.folders" => self.panel_set_filter(active, FilterMode::FoldersOnly, cx),
            "filter.large" => self.panel_set_filter(active, FilterMode::LargeOnly, cx),
            "hidden.toggle" => {
                self.settings.show_hidden = !self.settings.show_hidden;
                self.apply_settings(cx);
                self.reset_search_index();
            }
            "system-files.toggle" => {
                self.settings.show_system_files = !self.settings.show_system_files;
                self.apply_settings(cx);
                self.reset_search_index();
            }
            "extensions.toggle" => {
                self.settings.show_file_extensions = !self.settings.show_file_extensions;
                self.save_settings();
                cx.notify();
            }
            "recents.highlight.toggle" => {
                self.settings.highlight_recents = !self.settings.highlight_recents;
                self.save_settings();
                cx.notify();
            }
            "sidebar.quick-access.toggle" => {
                self.settings.quick_access_visible = !self.settings.quick_access_visible;
                self.save_settings();
                cx.notify();
            }
            "scheme.tidewater" => {
                self.settings.scheme = "tidewater".into();
                self.apply_settings(cx);
            }
            "scheme.tidewater-dark" => {
                self.settings.scheme = "tidewater-dark".into();
                self.apply_settings(cx);
            }
            "scheme.sirius" => {
                self.settings.scheme = "sirius".into();
                self.apply_settings(cx);
            }
            "scheme.altair" => {
                self.settings.scheme = "altair".into();
                self.apply_settings(cx);
            }
            "scheme.system" => {
                self.settings.scheme = "system".into();
                self.apply_settings(cx);
            }
            "density.cycle" => {
                use crate::config::Density;
                self.settings.density = match self.settings.density {
                    Density::Compact => Density::Comfortable,
                    Density::Comfortable => Density::Spacious,
                    Density::Spacious => Density::Compact,
                };
                self.apply_settings(cx);
            }
            "refresh" => {
                self.refresh_panel_data();
                self.request_network_shares(crate::app_startup::NetworkScanTrigger::Refresh);
                self.request_git_statuses(true);
                cx.notify();
            }
            "git.status.refresh" => {
                if self.settings.show_git_status {
                    self.request_git_statuses(true);
                    self.chrome.status_message = Some("Git status refresh requested".into());
                } else {
                    self.chrome.status_message = Some("Git status is disabled".into());
                }
                cx.notify();
            }
            "layout.save" => self.open_layout_save(window, cx),
            "layout.load" => self.open_layout_load(window, cx),
            "layout.reset" => {
                self.tree = PanelNode::Leaf(active);
                self.panels.retain(|k, _| *k == active);
                self.save_layout();
                cx.notify();
            }
            _ => {}
        }
    }
}

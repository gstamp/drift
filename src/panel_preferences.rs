use super::*;
use crate::details_columns::default_details_column_width;
use crate::details_columns::normalize_details_column_order;
use crate::details_columns::normalize_details_column_widths;
use crate::details_columns::normalize_hidden_details_columns;
use crate::details_columns::DETAILS_COLUMNS;

impl Drift {
    pub(super) fn panel_sort(&mut self, id: PanelId, key: SortKey, cx: &mut Context<Self>) {
        if let Some(p) = self.panels.get_mut(&id) {
            if p.view_options.sort_key == key {
                p.view_options.sort_asc = !p.view_options.sort_asc;
            } else {
                p.view_options.sort_key = key;
                p.view_options.sort_asc = matches!(key, SortKey::Name | SortKey::Type);
            }
        }
        self.save_folder_preferences(id);
        cx.notify();
    }

    pub(super) fn panel_detail_column_width(&self, id: PanelId, column: &str) -> f32 {
        self.panels
            .get(&id)
            .and_then(|panel| panel.view_options.details_column_widths.get(column))
            .copied()
            .filter(|width| width.is_finite())
            .unwrap_or_else(|| default_details_column_width(column))
            .clamp(48.0, 900.0)
    }

    pub(super) fn details_horizontal_scroll_handle(
        &self,
        id: PanelId,
        path: Option<&Path>,
    ) -> ScrollHandle {
        let _ = path;
        self.tab_scroll(id, "details")
    }

    pub(super) fn panel_reorder_detail_column(
        &mut self,
        id: PanelId,
        source: &str,
        target: &str,
        cx: &mut Context<Self>,
    ) {
        if source == target {
            return;
        }
        let Some(panel) = self.panels.get_mut(&id) else {
            return;
        };
        let Some(source_index) = panel
            .view_options
            .details_column_order
            .iter()
            .position(|column| column == source)
        else {
            return;
        };
        let Some(target_index) = panel
            .view_options
            .details_column_order
            .iter()
            .position(|column| column == target)
        else {
            return;
        };
        let column = panel.view_options.details_column_order.remove(source_index);
        let target_index = panel
            .view_options
            .details_column_order
            .iter()
            .position(|target_column| target_column == target)
            .unwrap_or(target_index.min(panel.view_options.details_column_order.len()));
        panel
            .view_options
            .details_column_order
            .insert(target_index, column);
        self.save_folder_preferences(id);
        cx.notify();
    }

    pub(super) fn panel_shift_detail_column(
        &mut self,
        id: PanelId,
        column: &str,
        direction: isize,
        cx: &mut Context<Self>,
    ) {
        let Some(panel) = self.panels.get_mut(&id) else {
            return;
        };
        let visible: Vec<String> = panel
            .view_options
            .details_column_order
            .iter()
            .filter(|column| !panel.view_options.hidden_details_columns.contains(*column))
            .cloned()
            .collect();
        let Some(source_index) = visible.iter().position(|candidate| candidate == column) else {
            return;
        };
        let Some(target_index) = source_index.checked_add_signed(direction) else {
            return;
        };
        let Some(target) = visible.get(target_index) else {
            return;
        };
        let Some(source_order_index) = panel
            .view_options
            .details_column_order
            .iter()
            .position(|candidate| candidate == column)
        else {
            return;
        };
        let Some(target_order_index) = panel
            .view_options
            .details_column_order
            .iter()
            .position(|candidate| candidate == target)
        else {
            return;
        };
        panel
            .view_options
            .details_column_order
            .swap(source_order_index, target_order_index);
        self.save_folder_preferences(id);
        cx.notify();
    }

    pub(super) fn detail_column_fit_width(&self, id: PanelId, column: &str) -> f32 {
        if column == "status" {
            return 48.0;
        }
        let label_len = DETAILS_COLUMNS
            .iter()
            .find(|(key, _)| *key == column)
            .map(|(_, label)| label.chars().count())
            .unwrap_or_default();
        let content_len = self
            .panel_visible(id)
            .iter()
            .map(|(_, entry)| {
                if column == "name" {
                    return display_file_name(
                        entry.view.name.as_ref(),
                        entry.is_folder,
                        self.settings.show_file_extensions,
                    )
                    .chars()
                    .count();
                }
                let value = match column {
                    "type" => entry.view.kind.as_ref(),
                    "created" => entry.view.created.as_ref(),
                    "modified" => entry.view.modified.as_ref(),
                    "accessed" => entry.view.accessed.as_ref(),
                    "date_deleted" => entry.view.deleted.as_ref(),
                    "original_location" => entry.view.original_location.as_ref(),
                    "free_space" => entry.view.free_space.as_ref(),
                    "filesystem" => entry.view.filesystem.as_ref(),
                    "folders" => entry.view.folders.as_ref(),
                    "files" => entry.view.files.as_ref(),
                    "size" => entry.view.size.as_ref(),
                    "volume_usage" => entry.view.volume_usage.as_ref(),
                    "folder_usage" => entry.view.folder_usage.as_ref(),
                    _ => "",
                };
                value.chars().count()
            })
            .max()
            .unwrap_or_default();
        let horizontal_padding = if column == "name" { 52.0 } else { 24.0 };
        ((label_len.max(content_len) as f32) * 7.4 + horizontal_padding).clamp(48.0, 900.0)
    }

    pub(super) fn panel_size_detail_column_to_fit(
        &mut self,
        id: PanelId,
        column: &str,
        cx: &mut Context<Self>,
    ) {
        let width = self.detail_column_fit_width(id, column);
        if let Some(panel) = self.panels.get_mut(&id) {
            panel
                .view_options
                .details_column_widths
                .insert(column.to_string(), width);
        }
        self.save_folder_preferences(id);
        cx.notify();
    }

    pub(super) fn panel_size_all_detail_columns_to_fit(
        &mut self,
        id: PanelId,
        cx: &mut Context<Self>,
    ) {
        let columns: Vec<String> = self
            .panels
            .get(&id)
            .map(|panel| {
                panel
                    .view_options
                    .details_column_order
                    .iter()
                    .filter(|column| !panel.view_options.hidden_details_columns.contains(*column))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        let widths: HashMap<String, f32> = columns
            .iter()
            .map(|column| (column.clone(), self.detail_column_fit_width(id, column)))
            .collect();
        if let Some(panel) = self.panels.get_mut(&id) {
            panel.view_options.details_column_widths.extend(widths);
        }
        self.save_folder_preferences(id);
        cx.notify();
    }

    pub(super) fn panel_apply_detail_columns(
        &mut self,
        id: PanelId,
        order: Vec<String>,
        widths: HashMap<String, f32>,
        hidden: HashSet<String>,
        cx: &mut Context<Self>,
    ) {
        if let Some(panel) = self.panels.get_mut(&id) {
            panel.view_options.details_column_order = order;
            panel.view_options.details_column_widths = widths;
            panel.view_options.hidden_details_columns = hidden;
        }
        self.save_folder_preferences(id);
        cx.notify();
    }

    pub(super) fn panel_restore_default_detail_columns(
        &mut self,
        id: PanelId,
        cx: &mut Context<Self>,
    ) {
        let preferences = &self.settings.default_folder_view;
        let order = normalize_details_column_order(preferences.details_column_order.as_deref());
        let widths = normalize_details_column_widths(preferences.details_column_widths.as_ref());
        let hidden =
            normalize_hidden_details_columns(preferences.hidden_details_columns.as_deref());
        self.panel_apply_detail_columns(id, order, widths, hidden, cx);
    }

    pub(super) fn panel_restore_factory_detail_columns(
        &mut self,
        id: PanelId,
        cx: &mut Context<Self>,
    ) {
        self.panel_apply_detail_columns(
            id,
            normalize_details_column_order(None),
            HashMap::new(),
            normalize_hidden_details_columns(None),
            cx,
        );
    }

    pub(super) fn panel_run_detail_column_action(
        &mut self,
        id: PanelId,
        column: &str,
        action: DetailsColumnAction,
        cx: &mut Context<Self>,
    ) {
        match action {
            DetailsColumnAction::ShiftLeft => self.panel_shift_detail_column(id, column, -1, cx),
            DetailsColumnAction::ShiftRight => self.panel_shift_detail_column(id, column, 1, cx),
            DetailsColumnAction::SizeColumn => self.panel_size_detail_column_to_fit(id, column, cx),
            DetailsColumnAction::SizeAllColumns => {
                self.panel_size_all_detail_columns_to_fit(id, cx)
            }
            DetailsColumnAction::CloseColumn => self.panel_toggle_detail_column(id, column, cx),
            DetailsColumnAction::RestoreDefault => {
                self.panel_restore_default_detail_columns(id, cx)
            }
            DetailsColumnAction::RestoreFactory => {
                self.panel_restore_factory_detail_columns(id, cx)
            }
        }
    }

    pub(super) fn panel_toggle_detail_column(
        &mut self,
        id: PanelId,
        column: &str,
        cx: &mut Context<Self>,
    ) {
        if column == "name" {
            return;
        }
        let Some(panel) = self.panels.get_mut(&id) else {
            return;
        };
        if column == "total_items" {
            let total_items_visible = !panel
                .view_options
                .hidden_details_columns
                .contains("folders")
                && !panel.view_options.hidden_details_columns.contains("files");
            for child_column in ["folders", "files"] {
                if total_items_visible {
                    panel
                        .view_options
                        .hidden_details_columns
                        .insert(child_column.to_string());
                } else {
                    panel
                        .view_options
                        .hidden_details_columns
                        .remove(child_column);
                }
            }
        } else if !DETAILS_COLUMNS.iter().any(|(key, _)| *key == column) {
            return;
        } else if !panel.view_options.hidden_details_columns.remove(column) {
            panel
                .view_options
                .hidden_details_columns
                .insert(column.to_string());
        }
        self.save_folder_preferences(id);
        cx.notify();
    }

    pub(super) fn panel_start_detail_column_resize(
        &mut self,
        id: PanelId,
        column: &str,
        start_x: f32,
    ) {
        self.gestures.column_resize_drag = Some(ColumnResizeDrag {
            panel_id: id,
            column: column.to_string(),
            start_x,
            start_width: self.panel_detail_column_width(id, column),
        });
        self.active = id;
        self.gestures.rectangle_selection = None;
    }

    pub(super) fn panel_finish_detail_column_resize(&mut self, cx: &mut Context<Self>) {
        if let Some(drag) = self.gestures.column_resize_drag.take() {
            self.save_folder_preferences(drag.panel_id);
            cx.notify();
        }
    }

    pub(super) fn panel_set_filter(
        &mut self,
        id: PanelId,
        mode: FilterMode,
        cx: &mut Context<Self>,
    ) {
        if let Some(p) = self.panels.get_mut(&id) {
            p.listing.filter = mode;
            p.listing.show_filter = false;
        }
        if let Some(panel) = self.panels.get_mut(&id) {
            if !panel.uses_path_selection() {
                panel.prune_selection_to_shown(&self.datasets);
            }
        }
        self.save_folder_preferences(id);
        cx.notify();
    }

    pub(super) fn panel_set_visibility(
        &mut self,
        id: PanelId,
        files: Option<bool>,
        folders: Option<bool>,
        cx: &mut Context<Self>,
    ) {
        if let Some(panel) = self.panels.get_mut(&id) {
            if let Some(files) = files {
                panel.listing.show_files = files;
            }
            if let Some(folders) = folders {
                panel.listing.show_folders = folders;
            }
        }
        if let Some(panel) = self.panels.get_mut(&id) {
            if !panel.uses_path_selection() {
                panel.prune_selection_to_shown(&self.datasets);
            }
        }
        self.save_folder_preferences(id);
        cx.notify();
    }

    pub(super) fn panel_set_view(&mut self, id: PanelId, view: ViewMode, cx: &mut Context<Self>) {
        self.set_details_columns_menu(None);
        // One selection serves every view. A flat view shows only the current
        // folder's rows, so it drops what the Tree or Columns view had
        // selected elsewhere.
        if let Some(p) = self.panels.get_mut(&id) {
            p.view_options.view = view;
            p.columns_scroll_pending = view == ViewMode::Columns;
            p.column_pending_first_item = None;
            if view == ViewMode::Columns {
                if p.column_selection_parent.is_none() && !p.selection.is_empty() {
                    p.column_selection_parent = p.current_path.clone();
                }
            } else {
                p.column_selection_parent = None;
            }
            if !p.uses_path_selection() {
                p.prune_selection_to_shown(&self.datasets);
            }
        }
        self.save_folder_preferences(id);
        self.cache_column_ancestors(id);
        cx.notify();
    }

    pub(super) fn panel_set_group(&mut self, id: PanelId, group: GroupBy, cx: &mut Context<Self>) {
        if let Some(panel) = self.panels.get_mut(&id) {
            panel.view_options.group_by = group;
            panel.collapsed_groups.clear();
        }
        self.save_folder_preferences(id);
        cx.notify();
    }

    pub(super) fn panel_set_grid_size(
        &mut self,
        id: PanelId,
        grid_size: &str,
        cx: &mut Context<Self>,
    ) {
        let grid_size = match grid_size {
            "small" => "small",
            "large" => "large",
            "extra-large" => "extra-large",
            _ => "medium",
        };
        if let Some(panel) = self.panels.get_mut(&id) {
            panel.view_options.grid_size = grid_size.to_string();
        }
        self.save_folder_preferences(id);
        cx.notify();
    }

    pub(super) fn panel_toggle_group(
        &mut self,
        id: PanelId,
        label: String,
        cx: &mut Context<Self>,
    ) {
        if let Some(panel) = self.panels.get_mut(&id) {
            if !panel.collapsed_groups.remove(&label) {
                panel.collapsed_groups.insert(label);
            }
        }
        self.save_folder_preferences(id);
        cx.notify();
    }

    pub(super) fn normalized_folder_key(path: &Path) -> String {
        path.to_string_lossy().to_lowercase()
    }

    pub(super) fn folder_key_is_descendant(candidate: &str, ancestor: &str) -> bool {
        if candidate == ancestor {
            return false;
        }
        let mut prefix = ancestor.to_string();
        while prefix.ends_with('\\') || prefix.ends_with('/') {
            prefix.pop();
        }
        candidate
            .strip_prefix(&prefix)
            .is_some_and(|remainder| remainder.starts_with('\\') || remainder.starts_with('/'))
    }

    pub(super) fn apply_folder_preferences_for_key(
        &mut self,
        key: &str,
        include_descendants: bool,
    ) {
        let panel_ids: Vec<PanelId> = self
            .panels
            .iter()
            .filter_map(|(panel_id, panel)| {
                let path = panel.current_path.as_ref()?;
                let candidate = Self::normalized_folder_key(path);
                (candidate == key
                    || (include_descendants && Self::folder_key_is_descendant(&candidate, key)))
                .then_some(*panel_id)
            })
            .collect();
        for panel_id in panel_ids {
            self.apply_folder_preferences(panel_id);
        }
    }

    pub(super) fn capture_folder_view_settings(
        panel: &PanelView,
        scope: Option<&str>,
    ) -> config::FolderViewSettings {
        let mut collapsed_groups: Vec<String> = panel.collapsed_groups.iter().cloned().collect();
        collapsed_groups.sort();
        let mut hidden_details_columns: Vec<String> = panel
            .view_options
            .hidden_details_columns
            .iter()
            .cloned()
            .collect();
        hidden_details_columns.sort();
        config::FolderViewSettings {
            scope: scope.map(str::to_string),
            view: Some(
                match panel.view_options.view {
                    ViewMode::Details => "details",
                    ViewMode::List => "list",
                    ViewMode::Grid => "grid",
                    ViewMode::Photos => "photos",
                    ViewMode::Columns => "columns",
                    ViewMode::Tree => "tree",
                }
                .to_string(),
            ),
            group_by: Some(
                match panel.view_options.group_by {
                    GroupBy::None => "none",
                    GroupBy::Name => "name",
                    GroupBy::Type => "type",
                    GroupBy::Size => "size",
                    GroupBy::Modified => "modified",
                    GroupBy::Created => "created",
                    GroupBy::Accessed => "accessed",
                    GroupBy::TotalItems => "total_items",
                    GroupBy::VolumeUsage => "volume_usage",
                    GroupBy::FolderUsage => "folder_usage",
                    GroupBy::FreeSpace => "free_space",
                    GroupBy::FileSystem => "filesystem",
                    GroupBy::DateDeleted => "date_deleted",
                    GroupBy::OriginalLocation => "original_location",
                }
                .to_string(),
            ),
            grid_size: Some(panel.view_options.grid_size.clone()),
            sort_key: Some(
                match panel.view_options.sort_key {
                    SortKey::Name => "name",
                    SortKey::Type => "type",
                    SortKey::Modified => "modified",
                    SortKey::Created => "created",
                    SortKey::Accessed => "accessed",
                    SortKey::Folders => "folders",
                    SortKey::Files => "files",
                    SortKey::TotalItems => "total_items",
                    SortKey::Size => "size",
                    SortKey::VolumeUsage => "volume_usage",
                    SortKey::PercentFull => "percent_full",
                    SortKey::FolderUsage => "folder_usage",
                    SortKey::FreeSpace => "free_space",
                    SortKey::FileSystem => "filesystem",
                    SortKey::DateDeleted => "date_deleted",
                    SortKey::OriginalLocation => "original_location",
                }
                .to_string(),
            ),
            sort_ascending: Some(panel.view_options.sort_asc),
            folder_order: Some(
                match panel.view_options.folder_order {
                    FolderOrder::FoldersFirst => "folders_first",
                    FolderOrder::FilesFirst => "files_first",
                    FolderOrder::Mixed => "mixed",
                }
                .to_string(),
            ),
            show_files: Some(panel.listing.show_files),
            show_folders: Some(panel.listing.show_folders),
            collapsed_groups: Some(collapsed_groups),
            details_column_order: Some(panel.view_options.details_column_order.clone()),
            details_column_widths: Some(panel.view_options.details_column_widths.clone()),
            hidden_details_columns: Some(hidden_details_columns),
        }
    }

    pub(super) fn save_folder_preferences(&mut self, id: PanelId) {
        let (key, scope, preferences) = {
            let Some(panel) = self.panels.get(&id) else {
                return;
            };
            let Some(path) = panel.current_path.as_ref() else {
                return;
            };
            let key = Self::normalized_folder_key(path);
            let Some(existing) = self.settings.folder_views.get(&key) else {
                return;
            };
            let scope = existing.scope.as_deref().unwrap_or("hierarchy").to_string();
            if !matches!(scope.as_str(), "folder" | "hierarchy") {
                return;
            }
            let preferences = Self::capture_folder_view_settings(panel, Some(&scope));
            (key, scope, preferences)
        };
        self.settings.folder_views.insert(key.clone(), preferences);
        self.save_settings();
        self.apply_folder_preferences_for_key(&key, scope == "hierarchy");
    }

    pub(super) fn panel_set_folder_view_scope(
        &mut self,
        id: PanelId,
        scope: &str,
        cx: &mut Context<Self>,
    ) {
        let (key, preferences) = {
            let Some(panel) = self.panels.get(&id) else {
                return;
            };
            let Some(path) = panel.current_path.as_ref() else {
                return;
            };
            (
                Self::normalized_folder_key(path),
                Self::capture_folder_view_settings(panel, Some(scope)),
            )
        };
        let previous_scope = self
            .settings
            .folder_views
            .get(&key)
            .map_or("none", |preferences| {
                preferences.scope.as_deref().unwrap_or("hierarchy")
            })
            .to_string();
        match scope {
            "none" => {
                self.settings.folder_views.remove(&key);
            }
            "folder" | "hierarchy" => {
                self.settings.folder_views.insert(key.clone(), preferences);
            }
            _ => return,
        }
        self.overlays
            .close_if_matches(|o| matches!(o, Overlay::FolderViewMenu(_)));
        self.save_settings();
        self.apply_folder_preferences_for_key(
            &key,
            scope == "hierarchy" || previous_scope == "hierarchy",
        );
        cx.notify();
    }

    pub(super) fn panel_set_folder_view_default(&mut self, id: PanelId, cx: &mut Context<Self>) {
        let Some(panel) = self.panels.get(&id) else {
            return;
        };
        self.settings.default_folder_view = Self::capture_folder_view_settings(panel, None);
        self.overlays
            .close_if_matches(|o| matches!(o, Overlay::FolderViewMenu(_)));
        self.save_settings();
        let panel_ids: Vec<PanelId> = self.panels.keys().copied().collect();
        for panel_id in panel_ids {
            self.apply_folder_preferences(panel_id);
        }
        cx.notify();
    }

    pub(super) fn folder_view_scope_for(&self, id: PanelId) -> String {
        let Some(path) = self
            .panels
            .get(&id)
            .and_then(|panel| panel.current_path.as_ref())
        else {
            return "none".to_string();
        };
        self.settings
            .folder_views
            .get(&Self::normalized_folder_key(path))
            .map_or_else(
                || "none".to_string(),
                |preferences| {
                    preferences
                        .scope
                        .as_deref()
                        .unwrap_or("hierarchy")
                        .to_string()
                },
            )
    }

    pub(super) fn apply_folder_preferences(&mut self, id: PanelId) {
        self.apply_folder_preferences_with_view_fallback(id, None);
    }

    pub(super) fn apply_folder_preferences_with_view_fallback(
        &mut self,
        id: PanelId,
        view_fallback: Option<ViewMode>,
    ) {
        let Some(path) = self
            .panels
            .get(&id)
            .and_then(|panel| panel.current_path.clone())
        else {
            return;
        };
        let visibility_path = path.clone();
        let mut cursor = Some(path);
        let mut inherited_view = None;
        let mut inherited_group = None;
        let mut inherited_grid_size = None;
        let mut inherited_sort_key = None;
        let mut inherited_sort_ascending = None;
        let mut inherited_folder_order = None;
        let mut inherited_collapsed_groups = None;
        let mut inherited_details_column_order = None;
        let mut inherited_details_column_widths = None;
        let mut inherited_hidden_details_columns = None;
        let mut is_current = true;
        while let Some(path) = cursor {
            if let Some(preferences) = self
                .settings
                .folder_views
                .get(&Self::normalized_folder_key(&path))
            {
                let scope = preferences.scope.as_deref().unwrap_or("hierarchy");
                if is_current || scope == "hierarchy" {
                    if inherited_view.is_none() {
                        inherited_view = preferences.view.as_deref();
                    }
                    if inherited_group.is_none() {
                        inherited_group = preferences.group_by.as_deref();
                    }
                    if inherited_grid_size.is_none() {
                        inherited_grid_size = preferences.grid_size.as_deref();
                    }
                    if inherited_sort_key.is_none() {
                        inherited_sort_key = preferences.sort_key.as_deref();
                    }
                    if inherited_sort_ascending.is_none() {
                        inherited_sort_ascending = preferences.sort_ascending;
                    }
                    if inherited_folder_order.is_none() {
                        inherited_folder_order = preferences.folder_order.as_deref();
                    }
                    if inherited_collapsed_groups.is_none() {
                        inherited_collapsed_groups = preferences.collapsed_groups.as_deref();
                    }
                    if inherited_details_column_order.is_none() {
                        inherited_details_column_order =
                            preferences.details_column_order.as_deref();
                    }
                    if inherited_details_column_widths.is_none() {
                        inherited_details_column_widths =
                            preferences.details_column_widths.as_ref();
                    }
                    if inherited_hidden_details_columns.is_none() {
                        inherited_hidden_details_columns =
                            preferences.hidden_details_columns.as_deref();
                    }
                    if inherited_view.is_some()
                        && inherited_group.is_some()
                        && inherited_grid_size.is_some()
                        && inherited_sort_key.is_some()
                        && inherited_sort_ascending.is_some()
                        && inherited_folder_order.is_some()
                        && inherited_collapsed_groups.is_some()
                        && inherited_details_column_order.is_some()
                        && inherited_details_column_widths.is_some()
                        && inherited_hidden_details_columns.is_some()
                    {
                        break;
                    }
                }
            }
            cursor = path.parent().map(Path::to_path_buf);
            is_current = false;
        }
        let default = &self.settings.default_folder_view;
        let view_fallback = view_fallback.map(|view| match view {
            ViewMode::Details => "details",
            ViewMode::List => "list",
            ViewMode::Grid => "grid",
            ViewMode::Photos => "photos",
            ViewMode::Columns => "columns",
            ViewMode::Tree => "tree",
        });
        let view = inherited_view
            .or(view_fallback)
            .or(default.view.as_deref())
            .unwrap_or("details");
        let group = inherited_group
            .or(default.group_by.as_deref())
            .unwrap_or("none");
        let grid_size = inherited_grid_size
            .or(default.grid_size.as_deref())
            .unwrap_or("medium");
        let sort_key = inherited_sort_key
            .or(default.sort_key.as_deref())
            .unwrap_or("name");
        let sort_ascending = inherited_sort_ascending
            .or(default.sort_ascending)
            .unwrap_or(true);
        let folder_order = inherited_folder_order
            .or(default.folder_order.as_deref())
            .unwrap_or("folders_first");
        let show_files = inherited_folder_value(
            &self.settings.folder_views,
            &visibility_path,
            |preferences| preferences.show_files,
        )
        .or(default.show_files)
        .unwrap_or(true);
        let show_folders = inherited_folder_value(
            &self.settings.folder_views,
            &visibility_path,
            |preferences| preferences.show_folders,
        )
        .or(default.show_folders)
        .unwrap_or(true);
        let collapsed_groups = inherited_collapsed_groups
            .or(default.collapsed_groups.as_deref())
            .unwrap_or_default();
        let details_column_order = normalize_details_column_order(
            inherited_details_column_order.or(default.details_column_order.as_deref()),
        );
        let details_column_widths = normalize_details_column_widths(
            inherited_details_column_widths.or(default.details_column_widths.as_ref()),
        );
        let hidden_details_columns = normalize_hidden_details_columns(
            inherited_hidden_details_columns.or(default.hidden_details_columns.as_deref()),
        );
        if let Some(panel) = self.panels.get_mut(&id) {
            panel.view_options.view = match view {
                "list" => ViewMode::List,
                "grid" => ViewMode::Grid,
                "photos" => ViewMode::Photos,
                "columns" => ViewMode::Columns,
                "tree" => ViewMode::Tree,
                _ => ViewMode::Details,
            };
            if panel.view_options.view != ViewMode::Columns {
                panel.column_selection_parent = None;
            }
            panel.view_options.group_by = match group {
                "name" => GroupBy::Name,
                "type" => GroupBy::Type,
                "size" => GroupBy::Size,
                "modified" => GroupBy::Modified,
                "created" => GroupBy::Created,
                "accessed" => GroupBy::Accessed,
                "total_items" => GroupBy::TotalItems,
                "volume_usage" => GroupBy::VolumeUsage,
                "folder_usage" => GroupBy::FolderUsage,
                "free_space" => GroupBy::FreeSpace,
                "filesystem" => GroupBy::FileSystem,
                "date_deleted" => GroupBy::DateDeleted,
                "original_location" => GroupBy::OriginalLocation,
                _ => GroupBy::None,
            };
            panel.view_options.grid_size = match grid_size {
                "small" => "small",
                "large" => "large",
                _ => "medium",
            }
            .to_string();
            panel.view_options.sort_key = match sort_key {
                "type" => SortKey::Type,
                "modified" => SortKey::Modified,
                "created" => SortKey::Created,
                "accessed" => SortKey::Accessed,
                "folders" => SortKey::Folders,
                "files" => SortKey::Files,
                "total_items" => SortKey::TotalItems,
                "size" => SortKey::Size,
                "volume_usage" => SortKey::VolumeUsage,
                "percent_full" => SortKey::PercentFull,
                "folder_usage" => SortKey::FolderUsage,
                "free_space" => SortKey::FreeSpace,
                "filesystem" => SortKey::FileSystem,
                "date_deleted" => SortKey::DateDeleted,
                "original_location" => SortKey::OriginalLocation,
                _ => SortKey::Name,
            };
            panel.view_options.sort_asc = sort_ascending;
            panel.view_options.folder_order = match folder_order {
                "files_first" => FolderOrder::FilesFirst,
                "mixed" => FolderOrder::Mixed,
                _ => FolderOrder::FoldersFirst,
            };
            panel.listing.show_files = show_files;
            panel.listing.show_folders = show_folders;
            panel.collapsed_groups = collapsed_groups.iter().cloned().collect();
            panel.view_options.details_column_order = details_column_order;
            panel.view_options.details_column_widths = details_column_widths;
            panel.view_options.hidden_details_columns = hidden_details_columns;
        }
    }
}

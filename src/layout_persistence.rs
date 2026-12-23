use super::*;
use crate::details_columns::normalize_details_column_order;
use crate::details_columns::normalize_details_column_widths;
use crate::details_columns::normalize_hidden_details_columns;
use crate::ids::IdGen;
use crate::layout_plan::{self, PlannedNode};
impl Drift {
    /// Rebuild leaves from a saved layout tree. The tree is planned first,
    /// with no window, and the plan is then applied to create the panels.
    pub(super) fn build_layout(
        window: &mut Window,
        cx: &mut Context<Self>,
        store: &mut panels::Store,
        panels: &mut std::collections::HashMap<PanelId, PanelView>,
        panel_ids: &mut IdGen<PanelId>,
        tab_ids: &mut crate::ids::IdGen<crate::tabs::TabId>,
        node: &config::SerNode,
    ) -> PanelNode {
        let plan = layout_plan::plan_layout(node, &fs::restore_fallback);
        Self::apply_layout(window, cx, store, panels, panel_ids, tab_ids, &plan)
    }

    /// Create the panels a layout plan describes, numbering leaves in order.
    fn apply_layout(
        window: &mut Window,
        cx: &mut Context<Self>,
        store: &mut panels::Store,
        panels: &mut std::collections::HashMap<PanelId, PanelView>,
        panel_ids: &mut IdGen<PanelId>,
        tab_ids: &mut crate::ids::IdGen<crate::tabs::TabId>,
        node: &PlannedNode,
    ) -> PanelNode {
        match node {
            PlannedNode::Leaf(planned) => {
                let id = panel_ids.issue();
                let mut leaf = PanelView::build(window, cx, id, &planned.start, store, tab_ids);
                leaf.preview_ratio = planned.preview_ratio;
                if let Some(tabs) = &planned.tabs {
                    leaf.tabs = Tabs::restore(tabs.paths.clone(), tabs.states.clone(), tab_ids);
                    leaf.active_tab = tabs.active;
                    let current = leaf.tabs[leaf.active_tab].clone();
                    leaf.navigate(store, &current);
                }
                panels.insert(id, leaf);
                PanelNode::Leaf(id)
            }
            PlannedNode::Split {
                dir,
                ratio,
                first,
                second,
            } => PanelNode::Split {
                dir: *dir,
                ratio: *ratio,
                first: Box::new(Self::apply_layout(
                    window, cx, store, panels, panel_ids, tab_ids, first,
                )),
                second: Box::new(Self::apply_layout(
                    window, cx, store, panels, panel_ids, tab_ids, second,
                )),
            },
        }
    }

    pub(super) fn empty_tab_snapshot(path: String) -> config::ClosedTab {
        config::ClosedTab {
            path: path.clone(),
            breadcrumb_path: Some(path.clone()),
            view: None,
            grid_size: None,
            group_by: None,
            sort_key: None,
            sort_ascending: None,
            folder_order: None,
            filter: None,
            show_files: None,
            show_folders: None,
            file_query: None,
            selected_names: Vec::new(),
            selection_anchor_name: None,
            preview_name: None,
            preview_fit: None,
            preview_expanded: None,
            show_filter: None,
            column_selection_parent: None,
            column_selected_paths: Vec::new(),
            column_selection_anchor: None,
            collapsed_groups: Vec::new(),
            details_column_order: Vec::new(),
            details_column_widths: HashMap::new(),
            hidden_details_columns: Vec::new(),
            expanded_tree_dirs: Vec::new(),
            tree_selected_paths: Vec::new(),
            tree_selection_anchor: None,
            history: vec![path],
            history_idx: Some(0),
            include_subfolders: None,
            filter_pinned: None,
            content_zoom: None,
            inspector_layout: None,
            preview_ratio: None,
            scroll_offsets: HashMap::new(),
        }
    }

    pub(super) fn capture_tab_snapshot(
        &self,
        id: PanelId,
        tab_index: usize,
    ) -> Option<config::ClosedTab> {
        let panel = self.panels.get(&id)?;
        let path = panel.tabs.get(tab_index)?.clone();
        if tab_index != panel.active_tab {
            return Some(
                panel
                    .tabs
                    .state(tab_index)
                    .and_then(Clone::clone)
                    .filter(|snapshot| snapshot.path == path)
                    .unwrap_or_else(|| Self::empty_tab_snapshot(path)),
            );
        }
        if let Some(snapshot) = self
            .session
            .pending_tab_restores
            .get(&id)
            .filter(|snapshot| snapshot.path == path)
        {
            return Some(snapshot.snapshot.clone());
        }
        let pending_refresh = self
            .session
            .pending_listing_refresh_states
            .get(&id)
            .filter(|state| state.directory == panel.current_path);

        let selected_names =
            if matches!(panel.view_options.view, ViewMode::Tree | ViewMode::Columns) {
                Vec::new()
            } else if let Some((name, _)) = panel.pending_selection.as_ref() {
                vec![name.clone()]
            } else if let Some(state) = pending_refresh {
                let mut names: Vec<String> = state
                    .selected_paths
                    .iter()
                    .filter_map(|path| {
                        path.file_name()
                            .map(|name| name.to_string_lossy().into_owned())
                    })
                    .collect();
                names.sort();
                names
            } else {
                self.panel_selected_rows(id)
                    .into_iter()
                    .filter_map(|(selected_path, _)| {
                        selected_path
                            .file_name()
                            .map(|name| name.to_string_lossy().into_owned())
                    })
                    .collect()
            };
        let entries = self.panel_entries(id);
        let preview_name = panel
            .pending_selection
            .as_ref()
            .filter(|(_, preview)| *preview)
            .map(|(name, _)| name.clone())
            .or_else(|| {
                pending_refresh
                    .and_then(|state| state.preview_path.as_ref())
                    .and_then(|path| path.file_name())
                    .map(|name| name.to_string_lossy().into_owned())
            })
            .or_else(|| {
                panel
                    .preview
                    .and_then(|preview| entries.get(preview))
                    .map(|entry| entry.view.name.to_string())
            });
        let selection_anchor_name = panel
            .pending_selection
            .as_ref()
            .map(|(name, _)| name.clone())
            .or_else(|| {
                pending_refresh
                    .and_then(|state| state.selection_anchor_path.as_ref())
                    .and_then(|path| path.file_name())
                    .map(|name| name.to_string_lossy().into_owned())
            })
            .or_else(|| {
                panel
                    .anchor_index(entries)
                    .and_then(|anchor| entries.get(anchor))
                    .map(|entry| entry.view.name.to_string())
            });
        let (selected_names, selection_anchor_name, preview_name) =
            if panel.listing.include_subfolders {
                let path_for = |index: usize| {
                    entries
                        .get(index)
                        .and_then(|entry| entry.path.as_ref())
                        .map(|p| p.to_string_lossy().into_owned())
                };
                if let Some(pending) = panel.listing.pending_scope_selection.as_ref() {
                    (
                        pending.names.clone(),
                        pending.anchor.clone(),
                        pending.preview.clone(),
                    )
                } else {
                    (
                        panel
                            .selected_indices(entries)
                            .into_iter()
                            .filter_map(path_for)
                            .collect(),
                        panel.anchor_index(entries).and_then(path_for),
                        panel.preview.and_then(path_for),
                    )
                }
            } else {
                (selected_names, selection_anchor_name, preview_name)
            };
        let mut expanded_tree_dirs: Vec<String> = panel
            .expanded_tree_dirs
            .iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect();
        expanded_tree_dirs.sort();
        let view_paths = |view: ViewMode| -> (Vec<String>, Option<String>) {
            if panel.view_options.view != view {
                return (Vec::new(), None);
            }
            (
                panel
                    .selection
                    .native_paths()
                    .iter()
                    .map(|path| path.to_string_lossy().into_owned())
                    .collect(),
                panel
                    .selection
                    .anchor_path()
                    .map(|path| path.to_string_lossy().into_owned()),
            )
        };
        let (mut column_selected_paths, column_selection_anchor) = view_paths(ViewMode::Columns);
        column_selected_paths.sort();
        let (tree_selected_paths, tree_selection_anchor) = view_paths(ViewMode::Tree);
        let mut collapsed_groups: Vec<String> = panel.collapsed_groups.iter().cloned().collect();
        collapsed_groups.sort();
        let mut hidden_details_columns: Vec<String> = panel
            .view_options
            .hidden_details_columns
            .iter()
            .cloned()
            .collect();
        hidden_details_columns.sort();
        let breadcrumb_path = panel.tabs.record(tab_index)?.breadcrumb_path.clone();
        Some(config::ClosedTab {
            path,
            breadcrumb_path: Some(breadcrumb_path),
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
            grid_size: Some(panel.view_options.grid_size.clone()),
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
            filter: Some(
                match panel.listing.filter {
                    FilterMode::All => "all",
                    FilterMode::FoldersOnly => "folders",
                    FilterMode::FilesOnly => "files",
                    FilterMode::LargeOnly => "large",
                }
                .to_string(),
            ),
            file_query: Some(panel.listing.file_query.clone()),
            selected_names,
            selection_anchor_name,
            preview_name,
            preview_fit: Some(panel.preview_fit),
            preview_expanded: Some(panel.preview_expanded),
            show_filter: Some(panel.listing.show_filter),
            column_selection_parent: panel
                .column_selection_parent
                .as_ref()
                .map(|path| path.to_string_lossy().into_owned()),
            column_selected_paths,
            column_selection_anchor,
            collapsed_groups,
            details_column_order: panel.view_options.details_column_order.clone(),
            details_column_widths: panel.view_options.details_column_widths.clone(),
            hidden_details_columns,
            expanded_tree_dirs,
            tree_selected_paths,
            tree_selection_anchor,
            history: panel.history.entries.clone(),
            history_idx: Some(panel.history.index),
            include_subfolders: Some(panel.listing.include_subfolders),
            filter_pinned: Some(panel.listing.filter_pinned),
            content_zoom: Some(panel.content_zoom),
            inspector_layout: Some(panel.inspector_layout.clone()),
            preview_ratio: Some(panel.preview_ratio),
            scroll_offsets: panel
                .tabs
                .id(tab_index)
                .map(|tab| self.capture_tab_scroll(tab))
                .unwrap_or_default(),
        })
    }

    pub(super) fn store_active_tab_snapshot(&mut self, id: PanelId) {
        if self.session.pending_tab_restores.contains_key(&id) {
            return;
        }
        let Some(tab_index) = self.panels.get(&id).map(|panel| panel.active_tab) else {
            return;
        };
        let Some(snapshot) = self.capture_tab_snapshot(id, tab_index) else {
            return;
        };
        if let Some(panel) = self.panels.get_mut(&id) {
            if let Some(state) = panel.tabs.state_mut(tab_index) {
                *state = Some(snapshot);
            }
        }
    }

    pub(super) fn restore_tab_snapshot(
        &mut self,
        id: PanelId,
        snapshot: &config::ClosedTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(panel) = self.panels.get(&id) else {
            return false;
        };
        if panel.current != snapshot.path || panel.active_tab >= panel.tabs.len() {
            return false;
        }
        let root = panel.current_path.clone();
        let mut expanded_tree_dirs: Vec<PathBuf> = snapshot
            .expanded_tree_dirs
            .iter()
            .map(PathBuf::from)
            .filter(|path| root.as_deref().is_some_and(|root| path.starts_with(root)))
            .collect();
        expanded_tree_dirs.sort_by_key(|path| path.components().count());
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
        for path in &expanded_tree_dirs {
            let key = path.to_string_lossy().into_owned();
            store.ensure_dataset(&key, Some(path));
        }

        let tree_selected_paths: Vec<PathBuf> = snapshot
            .tree_selected_paths
            .iter()
            .map(PathBuf::from)
            .filter(|path| root.as_deref().is_some_and(|root| path.starts_with(root)))
            .collect();
        let tree_selection_anchor = snapshot
            .tree_selection_anchor
            .as_deref()
            .map(PathBuf::from)
            .filter(|path| root.as_deref().is_some_and(|root| path.starts_with(root)));
        let column_selection_parent = snapshot
            .column_selection_parent
            .as_deref()
            .map(PathBuf::from)
            .filter(|path| {
                root.as_deref()
                    .is_some_and(|root| path.starts_with(root) || root.starts_with(path))
            });
        let mut column_selected_paths: Vec<PathBuf> = snapshot
            .column_selected_paths
            .iter()
            .map(PathBuf::from)
            .filter(|path| {
                column_selection_parent
                    .as_deref()
                    .is_some_and(|parent| path.starts_with(parent))
            })
            .collect();
        column_selected_paths.sort();
        column_selected_paths.dedup();
        let column_selection_anchor = snapshot
            .column_selection_anchor
            .as_deref()
            .map(PathBuf::from)
            .filter(|path| column_selected_paths.contains(path))
            .or_else(|| column_selected_paths.first().cloned());

        if let Some(panel) = self.panels.get_mut(&id) {
            panel.view_options.view = match snapshot.view.as_deref() {
                Some("list") => ViewMode::List,
                Some("grid") => ViewMode::Grid,
                Some("photos") => ViewMode::Photos,
                Some("columns") => ViewMode::Columns,
                Some("tree") => ViewMode::Tree,
                _ => ViewMode::Details,
            };
            panel.view_options.grid_size = match snapshot.grid_size.as_deref() {
                Some("small") => "small",
                Some("large") => "large",
                _ => "medium",
            }
            .to_string();
            panel.view_options.group_by = match snapshot.group_by.as_deref() {
                Some("name") => GroupBy::Name,
                Some("type") => GroupBy::Type,
                Some("size") => GroupBy::Size,
                Some("modified") => GroupBy::Modified,
                Some("created") => GroupBy::Created,
                Some("accessed") => GroupBy::Accessed,
                Some("total_items") => GroupBy::TotalItems,
                Some("volume_usage") => GroupBy::VolumeUsage,
                Some("folder_usage") => GroupBy::FolderUsage,
                Some("free_space") => GroupBy::FreeSpace,
                Some("filesystem") => GroupBy::FileSystem,
                Some("date_deleted") => GroupBy::DateDeleted,
                Some("original_location") => GroupBy::OriginalLocation,
                _ => GroupBy::None,
            };
            panel.view_options.sort_key = match snapshot.sort_key.as_deref() {
                Some("type") => SortKey::Type,
                Some("modified") => SortKey::Modified,
                Some("created") => SortKey::Created,
                Some("accessed") => SortKey::Accessed,
                Some("folders") => SortKey::Folders,
                Some("files") => SortKey::Files,
                Some("total_items") => SortKey::TotalItems,
                Some("size") => SortKey::Size,
                Some("volume_usage") => SortKey::VolumeUsage,
                Some("percent_full") => SortKey::PercentFull,
                Some("folder_usage") => SortKey::FolderUsage,
                Some("free_space") => SortKey::FreeSpace,
                Some("filesystem") => SortKey::FileSystem,
                Some("date_deleted") => SortKey::DateDeleted,
                Some("original_location") => SortKey::OriginalLocation,
                _ => SortKey::Name,
            };
            panel.view_options.sort_asc = snapshot.sort_ascending.unwrap_or(true);
            panel.view_options.folder_order = match snapshot.folder_order.as_deref() {
                Some("files_first") => FolderOrder::FilesFirst,
                Some("mixed") => FolderOrder::Mixed,
                _ => FolderOrder::FoldersFirst,
            };
            panel.listing.filter = match snapshot.filter.as_deref() {
                Some("folders") => FilterMode::FoldersOnly,
                Some("files") => FilterMode::FilesOnly,
                Some("large") => FilterMode::LargeOnly,
                _ => FilterMode::All,
            };
            panel.listing.show_files = snapshot.show_files.unwrap_or(true);
            panel.listing.show_folders = snapshot.show_folders.unwrap_or(true);
            panel.listing.file_query = snapshot.file_query.clone().unwrap_or_default();
            let input = panel.listing.file_filter.clone();
            input.update(cx, |state, cx| {
                state.set_value(&panel.listing.file_query, window, cx)
            });
            panel.listing.show_filter = snapshot.show_filter.unwrap_or(false);
            panel.column_selection_parent = column_selection_parent;
            panel.expanded_tree_dirs = expanded_tree_dirs.iter().cloned().collect();
            panel.collapsed_groups = snapshot.collapsed_groups.iter().cloned().collect();
            panel.view_options.details_column_order =
                normalize_details_column_order(Some(&snapshot.details_column_order));
            panel.view_options.details_column_widths =
                normalize_details_column_widths(Some(&snapshot.details_column_widths));
            panel.view_options.hidden_details_columns =
                normalize_hidden_details_columns(Some(&snapshot.hidden_details_columns));
            panel.preview_fit = snapshot.preview_fit.unwrap_or(true);
            panel.preview_expanded = snapshot.preview_expanded.unwrap_or(false);
            if snapshot.history.is_empty() {
                panel.history.entries = vec![snapshot.path.clone()];
                panel.history.index = 0;
            } else {
                panel.history.entries = snapshot.history.clone();
                panel.history.index = snapshot
                    .history_idx
                    .unwrap_or(snapshot.history.len().saturating_sub(1))
                    .min(snapshot.history.len() - 1);
                if panel.history.entries.get(panel.history.index) != Some(&snapshot.path) {
                    panel.history.entries.truncate(panel.history.index + 1);
                    panel.history.entries.push(snapshot.path.clone());
                    panel.history.index = panel.history.entries.len() - 1;
                }
            }
        }

        let rows = self.panel_visible(id);
        let selected: Vec<usize> = rows
            .iter()
            .filter(|(_, entry)| {
                snapshot
                    .selected_names
                    .iter()
                    .any(|name| name == entry.view.name.as_ref())
            })
            .map(|(index, _)| *index)
            .collect();
        let selection_anchor = snapshot
            .selection_anchor_name
            .as_deref()
            .and_then(|name| {
                rows.iter()
                    .find(|(_, entry)| entry.view.name.as_ref() == name)
                    .map(|(index, _)| *index)
            })
            .or_else(|| selected.last().copied());
        self.set_panel_selection(id, &selected, selection_anchor);
        let preview = snapshot.preview_name.as_deref().and_then(|name| {
            rows.iter()
                .find(|(_, entry)| entry.view.name.as_ref() == name)
                .map(|(index, _)| *index)
        });
        if let Some(panel) = self.panels.get_mut(&id) {
            panel.preview = preview;

            panel.listing.include_subfolders = snapshot.include_subfolders.unwrap_or(false);
            panel.listing.filter_pinned = snapshot.filter_pinned.unwrap_or(false);
            panel.content_zoom = snapshot.content_zoom.unwrap_or(0).clamp(-50, 200);
            panel.inspector_layout = snapshot
                .inspector_layout
                .as_deref()
                .filter(|s| ["auto", "right", "bottom"].contains(s))
                .unwrap_or("auto")
                .into();
            panel.listing.descendants = None;
            panel.listing.pending_scope_selection =
                panel
                    .listing
                    .include_subfolders
                    .then(|| crate::panels::ScopedSelection {
                        names: snapshot.selected_names.clone(),
                        anchor: snapshot.selection_anchor_name.clone(),
                        preview: snapshot.preview_name.clone(),
                    });
            if panel.listing.include_subfolders {
                panel.selection.clear();
                panel.preview = None;
            }

            if let Some(ratio) = snapshot.preview_ratio {
                panel.preview_ratio = config::restore_preview_ratio(ratio);
            }
            match panel.view_options.view {
                ViewMode::Tree => panel
                    .selection
                    .replace_paths(tree_selected_paths, tree_selection_anchor),
                ViewMode::Columns => panel
                    .selection
                    .replace_paths(column_selected_paths, column_selection_anchor),
                _ => {}
            }
            if let Some(state) = panel.tabs.state_mut(panel.active_tab) {
                *state = Some(snapshot.clone());
            }
        }
        if self
            .panels
            .get(&id)
            .is_some_and(|panel| panel.view_options.view == ViewMode::Columns)
        {
            if let Some(panel) = self.panels.get_mut(&id) {
                panel.columns_scroll_pending = true;
            }
            self.cache_column_ancestors(id);
        }
        true
    }

    pub(super) fn apply_pending_tab_restores(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ready: Vec<(PanelId, tab_ui::PendingTabRestore)> = self
            .session
            .pending_tab_restores
            .iter()
            .filter_map(|(id, snapshot)| {
                let panel = self.panels.get(id)?;
                if panel.current != snapshot.path
                    || panel.tabs.id(panel.active_tab) != Some(snapshot.tab)
                    || panel
                        .tabs
                        .record(panel.active_tab)
                        .is_none_or(|r| r.generation != snapshot.generation)
                {
                    return Some((*id, snapshot.clone()));
                }
                let path = panel.current_path.as_deref();
                let pending = path.is_some_and(|path| self.directory_read_pending(path));
                (!pending).then(|| (*id, snapshot.clone()))
            })
            .collect();
        for (id, snapshot) in ready {
            self.session.pending_tab_restores.remove(&id);
            if self.panels.get(&id).is_some_and(|panel| {
                panel.current == snapshot.path
                    && panel.tabs.id(panel.active_tab) == Some(snapshot.tab)
                    && panel
                        .tabs
                        .record(panel.active_tab)
                        .is_some_and(|r| r.generation == snapshot.generation)
            }) {
                self.restore_tab_snapshot(id, &snapshot, window, cx);
            }
        }
    }

    /// Capture the current split tree, paths, tabs and per-tab view state.
    pub(super) fn serialize_layout(&self) -> config::SerNode {
        fn ser(
            node: &PanelNode,
            panels: &std::collections::HashMap<PanelId, PanelView>,
            tab_states: &HashMap<PanelId, Vec<Option<config::ClosedTab>>>,
        ) -> config::SerNode {
            match node {
                PanelNode::Leaf(id) => {
                    let (path, tabs, active_tab, preview_ratio) = panels.get(id).map_or(
                        (None, Vec::new(), 0, config::DEFAULT_PREVIEW_RATIO),
                        |panel| {
                            (
                                Some(panel.current.clone()),
                                panel.tabs.paths(),
                                panel.active_tab,
                                panel.preview_ratio,
                            )
                        },
                    );
                    config::SerNode::Leaf {
                        path,
                        tabs,
                        active_tab,
                        preview_ratio,
                        tab_states: tab_states.get(id).cloned().unwrap_or_default(),
                    }
                }
                PanelNode::Split {
                    dir,
                    ratio,
                    first,
                    second,
                } => config::SerNode::Split {
                    dir: (if *dir == SplitDir::Stacked {
                        "stacked"
                    } else {
                        "side"
                    })
                    .to_string(),
                    ratio: *ratio,
                    first: Box::new(ser(first, panels, tab_states)),
                    second: Box::new(ser(second, panels, tab_states)),
                },
            }
        }
        let mut tab_states = HashMap::new();
        for (id, panel) in &self.panels {
            let mut states = panel.tabs.states();
            states.resize_with(panel.tabs.len(), || None);
            states.truncate(panel.tabs.len());
            if let Some(snapshot) = self.capture_tab_snapshot(*id, panel.active_tab) {
                if let Some(state) = states.get_mut(panel.active_tab) {
                    *state = Some(snapshot);
                }
            }
            tab_states.insert(*id, states);
        }
        ser(&self.tree, &self.panels, &tab_states)
    }

    /// Persist the current layout tree for the next start.
    pub(super) fn save_layout(&self) {
        if !self.session.persist_session_layout {
            return;
        }
        config::save_layout_to(&self.config_store.layouts_path(), &self.serialize_layout());
    }

    pub(super) fn panel_leaf_ids(&self) -> Vec<PanelId> {
        let mut leaves = Vec::new();
        self.tree.leaf_ids(&mut leaves);
        leaves
    }

    /// Save the panels, window placement and sidebar under `name`.
    /// `window_state` is `None` only where no real window exists.
    pub(super) fn save_named_layout(
        &mut self,
        name: String,
        overwrite: bool,
        window_state: Option<config::LayoutWindow>,
    ) {
        let tree = self.serialize_layout();
        let active_panel = active_panel_ordinal(&self.panel_leaf_ids(), self.active);
        let sidebar = Some(self.capture_layout_sidebar());
        if let Some(saved) = overwrite
            .then(|| {
                self.settings
                    .saved_layouts
                    .iter_mut()
                    .find(|layout| layout.name.eq_ignore_ascii_case(&name))
            })
            .flatten()
        {
            saved.name = name.clone();
            saved.tree = tree;
            saved.active_panel = active_panel;
            saved.window = window_state;
            saved.sidebar = sidebar;
        } else {
            self.settings.saved_layouts.push(config::SavedLayout {
                name: name.clone(),
                tree,
                active_panel,
                window: window_state,
                sidebar,
            });
        }
        self.session.active_saved_layout = Some(name.clone());
        self.settings.active_saved_layout = self.session.active_saved_layout.clone();
        self.save_settings();
        self.chrome.status_message = Some(format!("Saved layout: {name}"));
    }

    pub(super) fn sync_active_saved_layout_ratios(&mut self) {
        fn copy_ratios(saved: &mut config::SerNode, current: &config::SerNode) -> bool {
            match (saved, current) {
                (
                    config::SerNode::Leaf { preview_ratio, .. },
                    config::SerNode::Leaf {
                        preview_ratio: current_preview_ratio,
                        ..
                    },
                ) => {
                    *preview_ratio = current_preview_ratio.clamp(0.15, 0.85);
                    true
                }
                (
                    config::SerNode::Split {
                        dir: saved_dir,
                        ratio: saved_ratio,
                        first: saved_first,
                        second: saved_second,
                    },
                    config::SerNode::Split {
                        dir: current_dir,
                        ratio: current_ratio,
                        first: current_first,
                        second: current_second,
                    },
                ) if saved_dir == current_dir => {
                    *saved_ratio = current_ratio.clamp(0.15, 0.85);
                    copy_ratios(saved_first, current_first);
                    copy_ratios(saved_second, current_second);
                    true
                }
                _ => false,
            }
        }

        let Some(name) = self.session.active_saved_layout.as_deref() else {
            return;
        };
        let current = self.serialize_layout();
        let Some(saved) = self
            .settings
            .saved_layouts
            .iter_mut()
            .find(|layout| layout.name.eq_ignore_ascii_case(name))
        else {
            return;
        };
        if copy_ratios(&mut saved.tree, &current) {
            self.save_settings();
        }
    }

    pub(super) fn switch_saved_layout(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(saved) = self.settings.saved_layouts.get(index).cloned() else {
            return;
        };
        let mut panels = std::collections::HashMap::new();
        let tree = {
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
            Self::build_layout(
                window,
                cx,
                &mut store,
                &mut panels,
                &mut self.panel_ids,
                &mut self.tab_ids,
                &saved.tree,
            )
        };
        self.panels = panels;
        self.tree = tree;
        self.overlays
            .close_if_matches(|o| matches!(o, Overlay::ClosedTabHistory(_)));
        self.session.active_saved_layout = Some(saved.name.clone());
        self.settings.active_saved_layout = self.session.active_saved_layout.clone();
        let mut leaves = Vec::new();
        self.tree.leaf_ids(&mut leaves);
        self.active = panel_from_ordinal(&leaves, saved.active_panel)
            .or_else(|| leaves.first().copied())
            .unwrap_or_default();
        let ids = leaves;
        for id in ids {
            self.apply_folder_preferences(id);
            self.cache_column_ancestors(id);
            let active_snapshot = self.panels.get(&id).and_then(|panel| {
                panel
                    .tabs
                    .state(panel.active_tab)
                    .and_then(Clone::clone)
                    .filter(|snapshot| snapshot.path == panel.current)
            });
            if let Some(snapshot) = active_snapshot {
                self.restore_tab_snapshot(id, &snapshot, window, cx);
            }
        }
        self.gestures.split_drag = None;
        self.gestures.column_resize_drag = None;
        self.gestures.selection_sweep = None;
        self.gestures.tree_selection_sweep = None;
        self.gestures.rectangle_selection = None;
        self.gestures.selection_row_pressed = None;
        self.gestures.selection_bounds.borrow_mut().clear();
        self.details_horizontal_scroll.borrow_mut().clear();
        if let Some(sidebar) = &saved.sidebar {
            self.apply_layout_sidebar(sidebar);
        }
        if let Some(layout_window) = &saved.window {
            Self::apply_layout_window(layout_window, window, cx);
        }
        self.save_layout();
        self.save_settings();
        self.chrome.status_message = Some(format!("Switched to layout: {}", saved.name));
        cx.notify();
    }
}

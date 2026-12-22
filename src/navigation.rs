//! Navigation, history, and deferred listing coordination for Drift.

use super::{
    fs, panels, portable_devices, tabs, DirectoryRetryComplete, Drift, GoToReadComplete, PanelId,
    ViewMode,
};
use crate::model::Location;
use crate::overlay::Overlay;
use crate::worker::Worker;
use gpui_kit::Context;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::thread;

pub(super) struct NavigationState {
    next_history_generation: u64,
    pending_history: HashMap<PanelId, u64>,
}

impl NavigationState {
    pub(super) fn new() -> Self {
        Self {
            next_history_generation: 1,
            pending_history: HashMap::new(),
        }
    }
}

#[derive(Clone)]
struct PendingHistoryNavigation {
    panel_id: PanelId,
    tab_id: tabs::TabId,
    tab_generation: u64,
    tab_path: String,
    location: String,
    history: Vec<String>,
    history_idx: usize,
    target_idx: usize,
    target: String,
    generation: u64,
}

impl Drift {
    pub(super) fn panel_navigate(&mut self, id: PanelId, key: &str, cx: &mut Context<Self>) {
        if self
            .panels
            .get(&id)
            .is_some_and(|p| self.tab_locked(id, p.active_tab))
        {
            return;
        }
        let view_fallback = self.panels.get(&id).map(|panel| panel.view_options.view);
        self.navigate_panel_with_view_fallback(id, key, view_fallback);
        if let Some(panel) = self.panels.get_mut(&id) {
            panel.columns_scroll_pending = panel.view_options.view == ViewMode::Columns;
        }
        self.save_layout();
        cx.notify();
    }

    /// Navigate a panel without persisting it yet. Tab activation restores its
    /// saved state after an uncached destination listing is ready.
    pub(super) fn navigate_panel(&mut self, id: PanelId, key: &str) {
        self.navigate_panel_with_view_fallback(id, key, None);
    }

    fn navigate_panel_with_view_fallback(
        &mut self,
        id: PanelId,
        key: &str,
        view_fallback: Option<ViewMode>,
    ) {
        self.rename.session.leave_panel(id);
        self.session.pending_tab_restores.remove(&id);
        self.session.pending_listing_refresh_states.remove(&id);
        self.overlays
            .close_if_matches(|o| matches!(o, Overlay::FolderViewMenu(_)));
        self.overlays
            .close_if_matches(|o| matches!(o, Overlay::ClosedTabHistory(_)));
        self.overlays
            .close_if_matches(|o| matches!(o, Overlay::TabSwitcher(_)));
        self.overlays
            .close_if_matches(|o| matches!(o, Overlay::TabOptions(_)));
        self.set_details_columns_menu(None);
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
            if let Some(p) = self.panels.get_mut(&id) {
                p.navigate(&mut store, key);
            }
        }
        self.apply_folder_preferences_with_view_fallback(id, view_fallback);
        self.cache_column_ancestors(id);
        if let Some(path) = self.panels.get(&id).and_then(|p| p.current_path.clone()) {
            self.record_recent(&path);
        }
    }

    pub(super) fn panel_navigate_path(
        &mut self,
        id: PanelId,
        path: &std::path::Path,
        cx: &mut Context<Self>,
    ) {
        if self
            .panels
            .get(&id)
            .is_some_and(|p| self.tab_locked(id, p.active_tab))
        {
            return;
        }
        self.rename.session.leave_panel(id);
        let view_fallback = self.panels.get(&id).map(|panel| panel.view_options.view);
        self.session.pending_tab_restores.remove(&id);
        self.session.pending_listing_refresh_states.remove(&id);
        self.overlays
            .close_if_matches(|o| matches!(o, Overlay::FolderViewMenu(_)));
        self.overlays
            .close_if_matches(|o| matches!(o, Overlay::ClosedTabHistory(_)));
        self.overlays
            .close_if_matches(|o| matches!(o, Overlay::TabSwitcher(_)));
        self.set_details_columns_menu(None);
        // Expand 8.3 short components so the breadcrumb, title and recents
        // keep full folder names.
        let long = fs::long_path_for(path);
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
            if let Some(p) = self.panels.get_mut(&id) {
                p.navigate_path(&mut store, &long);
                p.columns_scroll_pending = p.view_options.view == ViewMode::Columns;
            }
        }
        self.apply_folder_preferences_with_view_fallback(id, view_fallback);
        self.cache_column_ancestors(id);
        self.record_recent(&long);
        self.save_layout();
        cx.notify();
    }

    pub(super) fn panel_retry_directory(
        &mut self,
        _id: PanelId,
        path: PathBuf,
        cx: &mut Context<Self>,
    ) {
        self.invalidate_goto_directory_read(Some(&path));
        self.backend
            .invalidate(&crate::operation_impact::MutationImpact::subtree(
                path.clone(),
            ));
        let show_hidden = self.settings.show_hidden;
        let show_system_files = self.settings.show_system_files;
        self.directory_watch.retry_generation =
            self.directory_watch.retry_generation.wrapping_add(1).max(1);
        let generation = self.directory_watch.retry_generation;
        self.directory_watch
            .retry_pending
            .insert(path.clone(), generation);
        let tx = self.directory_watch.retry_tx.clone();
        self.chrome.status_message = Some("Retrying folder…".into());
        thread::spawn(move || {
            let result = fs::read_directory_snapshot(&path, show_hidden, show_system_files);
            let _ = tx.send(DirectoryRetryComplete {
                path,
                generation,
                show_hidden,
                show_system_files,
                result,
            });
        });
        cx.notify();
    }

    pub(super) fn spawn_goto_directory_read(
        &mut self,
        path: PathBuf,
        generation: u64,
        show_hidden: bool,
        show_system_files: bool,
    ) {
        self.goto_state.read.request(
            (),
            GoToReadRequest {
                path,
                generation,
                show_hidden,
                show_system_files,
            },
        );
    }

    pub(super) fn invalidate_goto_directory_read(&mut self, path: Option<&Path>) {
        let invalidates_pending = self
            .goto_state
            .read_pending
            .as_ref()
            .is_some_and(|(pending_path, ..)| path.is_none_or(|path| pending_path == path));
        if invalidates_pending {
            self.goto_state.read_generation =
                self.goto_state.read_generation.wrapping_add(1).max(1);
            self.goto_state.read_pending = None;
        }
    }

    pub(super) fn schedule_tree_directory_read(&mut self, path: PathBuf) {
        if self
            .backend
            .cached_directory(&path, self.listing_options())
            .is_none()
            && !self.backend.directory_read_pending(&path)
        {
            self.backend
                .request_background_directory_read(&path, self.listing_options());
        }
    }

    pub(super) fn panel_reveal_path(&mut self, id: PanelId, path: &Path, cx: &mut Context<Self>) {
        self.panel_reveal_known_path(id, path, path.is_dir(), cx);
    }

    /// Opens a search or Go-To result, which may be a local path or a
    /// portable/server item identified by its location key.
    pub(super) fn panel_reveal_search_result(
        &mut self,
        id: PanelId,
        path: &Path,
        is_folder: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(item) = portable_devices::parse_location_key(&path.to_string_lossy()) {
            self.panel_reveal_portable_item(id, &item, is_folder, cx);
            return;
        }
        self.panel_reveal_known_path(id, path, is_folder, cx);
    }

    pub(super) fn panel_reveal_portable_item(
        &mut self,
        id: PanelId,
        item: &portable_devices::PortableItemRef,
        is_folder: bool,
        cx: &mut Context<Self>,
    ) {
        if is_folder {
            self.panel_navigate(id, &item.key(), cx);
            return;
        }
        let Some(parent) = item.parent() else {
            return;
        };
        self.panel_navigate(id, &parent.key(), cx);
        if let Some((index, location)) = self.panel_named_row(id, &item.name) {
            if let Some(panel) = self.panels.get_mut(&id) {
                panel.selection.select_only(location);
                panel.show_menu = false;
                panel.pending_selection = None;
                panel.pending_selection_reveal = true;
                panel.preview = Some(index);
            }
        } else if let Some(panel) = self.panels.get_mut(&id) {
            panel.pending_selection = Some((item.name.clone(), true));
        }
        cx.notify();
    }

    pub(super) fn apply_pending_portable_selection(&mut self, key: &str) -> bool {
        let ids: Vec<PanelId> = self
            .panels
            .iter()
            .filter(|(_, panel)| panel.current == key && panel.pending_selection.is_some())
            .map(|(id, _)| *id)
            .collect();
        let mut selected_any = false;
        for id in ids {
            let Some((name, preview)) = self
                .panels
                .get(&id)
                .and_then(|panel| panel.pending_selection.clone())
            else {
                continue;
            };
            if let Some((index, location)) = self.panel_named_row(id, &name) {
                if let Some(panel) = self.panels.get_mut(&id) {
                    panel.selection.select_only(location);
                    panel.show_menu = false;
                    panel.pending_selection = None;
                    panel.pending_selection_reveal = true;
                    if preview {
                        panel.preview = Some(index);
                    }
                }
                selected_any = true;
            }
        }
        if selected_any {
            self.save_layout();
        }
        selected_any
    }

    pub(super) fn panel_reveal_known_path(
        &mut self,
        id: PanelId,
        path: &Path,
        is_directory: bool,
        cx: &mut Context<Self>,
    ) {
        if is_directory {
            self.panel_navigate_path(id, path, cx);
            return;
        }
        let Some(parent) = path.parent() else { return };
        self.panel_navigate_path(id, parent, cx);
        if let Some(name) = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
        {
            self.select_panel_child(id, parent, &name, true);
        }
        cx.notify();
    }

    pub(super) fn select_panel_child(
        &mut self,
        id: PanelId,
        parent: &Path,
        name: &str,
        preview: bool,
    ) {
        if let Some(panel) = self.panels.get_mut(&id) {
            panel.column_pending_first_item = None;
        }
        let selected = self.panel_named_row(id, name);
        if let Some((index, location)) = selected {
            if let Some(panel) = self.panels.get_mut(&id) {
                panel.selection.select_only(location);
                panel.show_menu = false;
                panel.pending_selection = None;
                panel.pending_selection_reveal = true;
                panel.column_selection_parent = Some(parent.to_path_buf());
                if preview {
                    panel.preview = Some(index);
                }
            }
        } else if self.directory_read_pending(parent) {
            if let Some(panel) = self.panels.get_mut(&id) {
                if panel.current_path.as_deref() == Some(parent) {
                    panel.pending_selection = Some((name.to_string(), preview));
                }
            }
        }
    }

    /// The listing index and selection key of the visible row called `name`.
    fn panel_named_row(&self, id: PanelId, name: &str) -> Option<(usize, Location)> {
        let panel = self.panels.get(&id)?;
        panel
            .shown_rows(&self.datasets)
            .into_iter()
            .find(|(_, entry)| entry.view.name.as_ref() == name)
            .map(|(index, entry)| (index, panel.location_of(entry)))
    }

    pub(super) fn panel_enter_column_folder(
        &mut self,
        id: PanelId,
        path: &Path,
        cx: &mut Context<Self>,
    ) {
        if self
            .panels
            .get(&id)
            .is_some_and(|panel| self.tab_locked(id, panel.active_tab))
        {
            return;
        }
        self.panel_navigate_path(id, path, cx);
        let Some(destination) = self
            .panels
            .get(&id)
            .and_then(|panel| panel.current_path.clone())
        else {
            return;
        };

        if let Some(name) = self
            .panel_column_rows(id, &destination)
            .into_iter()
            .next()
            .map(|entry| entry.view.name.to_string())
        {
            self.select_panel_child(id, &destination, &name, false);
            self.save_folder_preferences(id);
            self.save_layout();
        } else if self.directory_read_pending(&destination) {
            if let Some(panel) = self.panels.get_mut(&id) {
                panel.column_pending_first_item = Some(destination);
            }
        }
        self.reveal_panel_selection(id);
        cx.notify();
    }

    pub(super) fn apply_pending_panel_selection(&mut self, path: &Path) -> bool {
        let panel_ids: Vec<PanelId> = self
            .panels
            .iter()
            .filter(|(_, panel)| {
                panel.current_path.as_deref() == Some(path) && panel.pending_selection.is_some()
            })
            .map(|(id, _)| *id)
            .collect();
        let mut selected_any = false;
        for id in panel_ids {
            let pending = self
                .panels
                .get_mut(&id)
                .and_then(|panel| panel.pending_selection.take());
            let Some((name, preview)) = pending else {
                continue;
            };
            let selected = self.panel_named_row(id, &name);
            if let Some((index, location)) = selected {
                if let Some(panel) = self.panels.get_mut(&id) {
                    panel.selection.select_only(location);
                    panel.show_menu = false;
                    panel.pending_selection_reveal = true;
                    panel.column_selection_parent = Some(path.to_path_buf());
                    if preview {
                        panel.preview = Some(index);
                    }
                }
                selected_any = true;
            }
        }
        if selected_any {
            self.save_layout();
        }
        selected_any
    }

    pub(super) fn apply_pending_column_first_item(&mut self, path: &Path) -> bool {
        let panel_ids: Vec<PanelId> = self
            .panels
            .iter()
            .filter(|(_, panel)| {
                panel.current_path.as_deref() == Some(path)
                    && panel.view_options.view == ViewMode::Columns
                    && panel.column_pending_first_item.as_deref() == Some(path)
            })
            .map(|(id, _)| *id)
            .collect();
        let mut selected_any = false;
        for id in panel_ids {
            if let Some(panel) = self.panels.get_mut(&id) {
                panel.column_pending_first_item = None;
            }
            let Some(name) = self
                .panel_column_rows(id, path)
                .into_iter()
                .next()
                .map(|entry| entry.view.name.to_string())
            else {
                continue;
            };
            self.select_panel_child(id, path, &name, false);
            self.save_folder_preferences(id);
            self.reveal_panel_selection(id);
            selected_any = true;
        }
        if selected_any {
            self.save_layout();
        }
        selected_any
    }

    pub(super) fn panel_go_history(&mut self, id: PanelId, idx: usize, cx: &mut Context<Self>) {
        let Some(request) = self.begin_history_navigation(id, idx) else {
            return;
        };
        let path = PathBuf::from(&request.target);
        if !path.is_absolute() && fs::unc_server_path(&path).is_none() {
            self.complete_history_navigation(request, Ok(()), cx);
            return;
        }
        let probe = path.clone();
        let completion = request.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    if fs::unc_server_path(&probe).is_some() {
                        return fs::read_directory_snapshot(&probe, false, false)
                            .error
                            .map_or(Ok(()), |error| Err(std::io::Error::other(error)));
                    }
                    std::fs::metadata(&probe).and_then(|metadata| {
                        if !metadata.is_dir() {
                            return Err(std::io::Error::new(
                                std::io::ErrorKind::NotADirectory,
                                "not a folder",
                            ));
                        }
                        std::fs::read_dir(&probe).map(|_| ())
                    })
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.complete_history_navigation(completion, result, cx)
            });
        })
        .detach();
    }

    fn begin_history_navigation(
        &mut self,
        id: PanelId,
        target_idx: usize,
    ) -> Option<PendingHistoryNavigation> {
        let (tab_id, tab_generation, tab_path, location, history, history_idx, target) = {
            let panel = self.panels.get(&id)?;
            if self.tab_locked(id, panel.active_tab) {
                return None;
            }
            let tab = panel.tabs.record(panel.active_tab)?;
            (
                tab.id,
                tab.generation,
                tab.path.clone(),
                panel.current.clone(),
                panel.history.entries.clone(),
                panel.history.index,
                panel.history.entries.get(target_idx)?.clone(),
            )
        };
        let generation = self.navigation.next_history_generation;
        self.navigation.next_history_generation = generation.wrapping_add(1).max(1);
        self.navigation.pending_history.insert(id, generation);
        Some(PendingHistoryNavigation {
            panel_id: id,
            tab_id,
            tab_generation,
            tab_path,
            location,
            history,
            history_idx,
            target_idx,
            target,
            generation,
        })
    }

    fn history_navigation_is_current(&self, request: &PendingHistoryNavigation) -> bool {
        self.navigation.pending_history.get(&request.panel_id) == Some(&request.generation)
            && self.panels.get(&request.panel_id).is_some_and(|panel| {
                panel.current == request.location
                    && panel.history.entries == request.history
                    && panel.history.index == request.history_idx
                    && panel.history.entries.get(request.target_idx) == Some(&request.target)
                    && panel.tabs.record(panel.active_tab).is_some_and(|tab| {
                        tab.id == request.tab_id
                            && tab.generation == request.tab_generation
                            && tab.path == request.tab_path
                    })
            })
    }

    fn clear_history_navigation_request(&mut self, request: &PendingHistoryNavigation) {
        if self.navigation.pending_history.get(&request.panel_id) == Some(&request.generation) {
            self.navigation.pending_history.remove(&request.panel_id);
        }
    }

    fn complete_history_navigation(
        &mut self,
        request: PendingHistoryNavigation,
        result: std::io::Result<()>,
        cx: &mut Context<Self>,
    ) {
        if !self.history_navigation_is_current(&request) {
            self.clear_history_navigation_request(&request);
            return;
        }
        match result {
            Ok(()) => self.panel_go_history_commit(request, cx),
            Err(error) => {
                self.clear_history_navigation_request(&request);
                self.chrome.status_message = Some(format!(
                    "Cannot open '{}': {error}",
                    Path::new(&request.target).display()
                ));
                cx.notify();
            }
        }
    }

    fn panel_go_history_commit(
        &mut self,
        request: PendingHistoryNavigation,
        cx: &mut Context<Self>,
    ) {
        if !self.history_navigation_is_current(&request)
            || self
                .panels
                .get(&request.panel_id)
                .is_some_and(|panel| self.tab_locked(request.panel_id, panel.active_tab))
        {
            self.clear_history_navigation_request(&request);
            return;
        }
        self.clear_history_navigation_request(&request);
        let id = request.panel_id;
        let view_fallback = self.panels.get(&id).map(|panel| panel.view_options.view);
        self.session.pending_tab_restores.remove(&id);
        self.session.pending_listing_refresh_states.remove(&id);
        self.overlays
            .close_if_matches(|o| matches!(o, Overlay::ClosedTabHistory(_)));
        self.overlays
            .close_if_matches(|o| matches!(o, Overlay::TabSwitcher(_)));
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
            if let Some(p) = self.panels.get_mut(&id) {
                p.go_history(&mut store, request.target_idx);
            }
        }
        self.apply_folder_preferences_with_view_fallback(id, view_fallback);
        self.cache_column_ancestors(id);
        if let Some(path) = self.panels.get(&id).and_then(|p| p.current_path.clone()) {
            self.record_recent(&path);
        }
        self.save_layout();
        cx.notify();
    }

    pub(super) fn panel_go_relative_history(
        &mut self,
        id: PanelId,
        forward: bool,
        cx: &mut Context<Self>,
    ) {
        let target = self.panels.get(&id).and_then(|panel| {
            if forward {
                (panel.history.index + 1 < panel.history.entries.len())
                    .then_some(panel.history.index + 1)
            } else {
                panel.history.index.checked_sub(1)
            }
        });
        if let Some(target) = target {
            self.panel_go_history(id, target, cx);
        }
    }

    pub(super) fn panel_go_parent(&mut self, id: PanelId, cx: &mut Context<Self>) {
        let Some((current, path)) = self
            .panels
            .get(&id)
            .map(|panel| (panel.current.clone(), panel.current_path.clone()))
        else {
            return;
        };
        if path.as_deref().is_some_and(fs::is_recycle_bin_path) {
            self.panel_navigate(id, "This PC", cx);
            self.save_layout();
            cx.notify();
            return;
        }
        if let Some(location) = portable_devices::parse_location_key(&current) {
            if let Some(parent) = location.parent() {
                self.panel_navigate(id, &parent.key(), cx);
            } else {
                self.panel_navigate(id, "This PC", cx);
            }
            self.save_layout();
            cx.notify();
            return;
        }
        if let Some(parent) = path
            .as_ref()
            .and_then(|path| fs::navigation_parent(path))
            .filter(|parent| path.as_ref().is_some_and(|path| parent != path))
        {
            self.panel_navigate_path(id, &parent, cx);
        } else if current != "This PC" {
            self.panel_navigate(id, "This PC", cx);
        }
    }

    pub(super) fn goto_reveal_path(
        &mut self,
        panel_id: PanelId,
        path: &Path,
        cx: &mut Context<Self>,
    ) {
        let Some(parent) = fs::navigation_parent(path) else {
            self.panel_navigate_path(panel_id, path, cx);
            return;
        };
        let Some(name) = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .or_else(|| {
                fs::network_share_target(&path.to_string_lossy()).and_then(|(root, _)| {
                    root.to_string_lossy()
                        .rsplit_once('\\')
                        .map(|(_, share)| share.to_string())
                })
            })
        else {
            self.panel_navigate_path(panel_id, path, cx);
            return;
        };
        self.panel_navigate_path(panel_id, &parent, cx);
        self.select_panel_child(panel_id, &parent, &name, false);
        cx.notify();
    }
}

/// Reads a go-to folder off the UI thread. Requests use one key, so only the
/// newest read's reply is delivered; the generation check in
/// `poll_goto_directory_results` still rejects a reply that was superseded
/// after it was taken.
pub(crate) type GoToReadWorker = Worker<(), GoToReadRequest, GoToReadComplete>;

pub(crate) struct GoToReadRequest {
    path: PathBuf,
    generation: u64,
    show_hidden: bool,
    show_system_files: bool,
}

pub(crate) fn new_goto_read_worker() -> GoToReadWorker {
    Worker::new("drift-goto-read", |req: GoToReadRequest| {
        let result = fs::read_directory_snapshot(&req.path, req.show_hidden, req.show_system_files);
        GoToReadComplete {
            path: req.path,
            generation: req.generation,
            show_hidden: req.show_hidden,
            show_system_files: req.show_system_files,
            result,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{isolated_config, tab_test_window};
    use gpui_kit::{AppContext, TestAppContext};
    #[gpui_kit::test]
    fn history_completion_ignores_superseded_and_changed_context(cx: &mut TestAppContext) {
        let _config = isolated_config("history-completion-guard");
        let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::default()));
        cx.update_window(window, |_, _, cx| {
            view.update(cx, |this, cx| {
                let previous = r"C:\history\previous".to_string();
                let current = r"C:\history\current".to_string();
                {
                    let panel = this.panels.get_mut(&PanelId::from(0)).unwrap();
                    panel.current = current.clone();
                    panel.current_path = Some(PathBuf::from(&current));
                    panel.tabs[0] = current.clone();
                    panel.history.entries = vec![previous, current.clone()];
                    panel.history.index = 1;
                }

                let superseded = this.begin_history_navigation(PanelId::from(0), 0).unwrap();
                let current_request = this.begin_history_navigation(PanelId::from(0), 0).unwrap();
                this.complete_history_navigation(superseded, Ok(()), cx);
                assert_eq!(this.panels[&PanelId::from(0)].current, current);
                assert_eq!(this.panels[&PanelId::from(0)].history.index, 1);
                this.complete_history_navigation(
                    current_request,
                    Err(std::io::Error::other("leave history unchanged")),
                    cx,
                );

                let request = this.begin_history_navigation(PanelId::from(0), 0).unwrap();
                this.panels.get_mut(&PanelId::from(0)).unwrap().current =
                    "C:\\history\\changed".into();
                this.complete_history_navigation(request, Ok(()), cx);
                assert_eq!(
                    this.panels[&PanelId::from(0)].current,
                    "C:\\history\\changed"
                );
                this.panels.get_mut(&PanelId::from(0)).unwrap().current = current.clone();

                let request = this.begin_history_navigation(PanelId::from(0), 0).unwrap();
                this.panels
                    .get_mut(&PanelId::from(0))
                    .unwrap()
                    .history
                    .entries
                    .push("C:\\history\\extra".into());
                this.complete_history_navigation(request, Ok(()), cx);
                assert_eq!(this.panels[&PanelId::from(0)].current, current);
                assert_eq!(this.panels[&PanelId::from(0)].history.index, 1);
                this.panels
                    .get_mut(&PanelId::from(0))
                    .unwrap()
                    .history
                    .entries
                    .pop();

                let request = this.begin_history_navigation(PanelId::from(0), 0).unwrap();
                this.panels
                    .get_mut(&PanelId::from(0))
                    .unwrap()
                    .history
                    .index = 0;
                this.complete_history_navigation(request, Ok(()), cx);
                assert_eq!(this.panels[&PanelId::from(0)].current, current);
                this.panels
                    .get_mut(&PanelId::from(0))
                    .unwrap()
                    .history
                    .index = 1;

                let request = this.begin_history_navigation(PanelId::from(0), 0).unwrap();
                let tab_path = this.panels[&PanelId::from(0)].tabs[0].clone();
                this.panels.get_mut(&PanelId::from(0)).unwrap().tabs[0] = tab_path;
                this.complete_history_navigation(request, Ok(()), cx);
                assert_eq!(this.panels[&PanelId::from(0)].current, current);
                assert_eq!(this.panels[&PanelId::from(0)].history.index, 1);

                let request = this.begin_history_navigation(PanelId::from(0), 0).unwrap();
                this.panel_add_tab(PanelId::from(0), current.clone(), true, cx);
                this.complete_history_navigation(request, Ok(()), cx);
                assert_eq!(this.panels[&PanelId::from(0)].active_tab, 1);
                assert_eq!(this.panels[&PanelId::from(0)].current, current);
                assert_eq!(this.panels[&PanelId::from(0)].history.index, 1);
            });
        })
        .unwrap();
    }
}

#[cfg(test)]
mod goto_read_tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn goto_read_worker_returns_the_listing_with_the_request_generation() {
        let dir = crate::test_support::TestPath::new(std::env::temp_dir().join(format!(
            "drift-goto-read-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        )));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("alpha.txt"), b"a").unwrap();

        let mut worker = new_goto_read_worker();
        worker.request(
            (),
            GoToReadRequest {
                path: dir.to_path_buf(),
                generation: 7,
                show_hidden: false,
                show_system_files: false,
            },
        );

        let deadline = Instant::now() + Duration::from_secs(10);
        let completion = loop {
            if let Some((_, completion)) = worker.drain().into_iter().next() {
                break completion;
            }
            assert!(Instant::now() < deadline, "the go-to read did not finish");
            std::thread::sleep(Duration::from_millis(5));
        };

        assert_eq!(completion.path, dir.to_path_buf());
        assert_eq!(completion.generation, 7);
        assert!(completion.result.error.is_none());
        assert!(completion
            .result
            .rows
            .iter()
            .any(|row| row.view.name == "alpha.txt"));
    }
}

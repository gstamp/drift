use super::*;

impl Drift {
    pub(super) fn panel_new_tab_for_launch(&mut self, id: PanelId, cx: &mut Context<Self>) {
        let target = self.new_tab_target(id);
        self.panel_add_tab(id, target, true, cx);
    }

    pub(super) fn panel_duplicate_tab(
        &mut self,
        id: PanelId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = self
            .panels
            .get(&id)
            .map_or_else(|| "This PC".to_string(), |panel| panel.current.clone());
        if let Some(index) = self.panel_add_tab(id, target, false, cx) {
            self.panel_activate_tab(id, index, window, cx);
        }
    }

    pub(super) fn panel_move_active_tab(
        &mut self,
        id: PanelId,
        left: bool,
        cx: &mut Context<Self>,
    ) {
        self.store_active_tab_snapshot(id);
        let Some(panel) = self.panels.get_mut(&id) else {
            return;
        };
        let from = panel.active_tab;
        let len = panel.tabs.len();
        let to = if left {
            from.saturating_sub(1)
        } else {
            from.saturating_add(1).min(len.saturating_sub(1))
        };
        if from >= len || to == from {
            return;
        }
        let tab = panel.tabs.remove(from);
        panel.tabs.insert_record(to, tab);
        panel.active_tab = to;
        self.save_layout();
        cx.notify();
    }

    pub(super) fn duplicate_tab_in_new_window(&mut self, id: PanelId, cx: &mut Context<Self>) {
        let tab_index = self.panels.get(&id).map_or(0, |panel| panel.active_tab);
        let Some(snapshot) = self.capture_tab_snapshot(id, tab_index) else {
            self.chrome.status_message = Some("Could not capture the active tab".to_string());
            cx.notify();
            return;
        };
        self.open_tab_snapshot_in_new_window(snapshot, cx);
    }

    pub(super) fn open_tab_snapshot_in_new_window(
        &mut self,
        snapshot: config::ClosedTab,
        cx: &mut Context<Self>,
    ) {
        let executable = match std::env::current_exe() {
            Ok(path) => path,
            Err(error) => {
                self.chrome.status_message = Some(format!("Could not locate Drift: {error}"));
                cx.notify();
                return;
            }
        };
        let state_path = match launch::write_tab_state(&snapshot) {
            Ok(path) => path,
            Err(error) => {
                self.chrome.status_message = Some(format!("Could not prepare new window: {error}"));
                cx.notify();
                return;
            }
        };

        match Command::new(executable)
            .arg("--new-window")
            .arg("--new-window-state")
            .arg(&state_path)
            .spawn()
        {
            Ok(_) => self.chrome.status_message = Some("Opened tab in a new window".to_string()),
            Err(error) => {
                let _ = std::fs::remove_file(&state_path);
                self.chrome.status_message = Some(format!("Could not open a new window: {error}"));
            }
        }
        cx.notify();
    }

    pub(super) fn new_tab_target(&self, id: PanelId) -> String {
        let current = self
            .panels
            .get(&id)
            .map_or_else(|| "This PC".to_string(), |panel| panel.current.clone());
        match self.settings.new_tab_show {
            crate::config::NewTabShow::Root => "This PC".to_string(),
            crate::config::NewTabShow::Home => fs::resolve_place("Home")
                .map_or(current, |path| path.to_string_lossy().into_owned()),
            crate::config::NewTabShow::Current => current,
        }
    }

    pub(super) fn panel_add_tab(
        &mut self,
        id: PanelId,
        target: String,
        activate_immediately: bool,
        cx: &mut Context<Self>,
    ) -> Option<usize> {
        self.store_active_tab_snapshot(id);
        self.session.pending_tab_restores.remove(&id);
        let index = if let Some(p) = self.panels.get_mut(&id) {
            let state = (target == p.current)
                .then(|| p.tabs.state(p.active_tab).and_then(Clone::clone))
                .flatten()
                .filter(|snapshot| snapshot.path == target);
            p.tabs.push(target, &mut self.tab_ids);
            if let Some(slot) = p.tabs.state_mut(p.tabs.len() - 1) {
                *slot = state;
            }
            let index = p.tabs.len() - 1;
            if activate_immediately {
                p.active_tab = index;
            }
            Some(index)
        } else {
            None
        };
        self.save_layout();
        cx.notify();
        index
    }

    pub(super) fn load_panel_tab(
        &mut self,
        id: PanelId,
        idx: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = match self.panels.get(&id).and_then(|p| p.tabs.get(idx).cloned()) {
            Some(k) => k,
            None => return false,
        };
        let snapshot = self
            .panels
            .get(&id)
            .and_then(|panel| panel.tabs.state(idx))
            .and_then(Clone::clone)
            .filter(|snapshot| snapshot.path == key);
        if let Some(p) = self.panels.get_mut(&id) {
            p.active_tab = idx;
        }
        self.navigate_panel(id, &key);
        if let Some(snapshot) = snapshot {
            let directory_pending = self
                .panels
                .get(&id)
                .and_then(|panel| panel.current_path.as_deref())
                .is_some_and(|path| self.directory_read_pending(path));
            let pending_tab = if directory_pending {
                self.panels
                    .get(&id)
                    .and_then(|p| Some((p.tabs.id(idx)?, p.tabs.record(idx)?.generation)))
            } else {
                None
            };
            match pending_tab {
                Some((tab, generation)) => {
                    self.session.pending_tab_restores.insert(
                        id,
                        tab_ui::PendingTabRestore {
                            tab,
                            generation,
                            snapshot,
                        },
                    );
                }
                None => {
                    self.restore_tab_snapshot(id, &snapshot, window, cx);
                }
            }
        } else {
            if let Some(panel) = self.panels.get_mut(&id) {
                panel.listing.file_query.clear();
                panel.listing.filter = FilterMode::All;
                panel.preview_fit = true;
                panel.preview_expanded = false;
                panel.history.entries = vec![key];
                panel.history.index = 0;
                let input = panel.listing.file_filter.clone();
                input.update(cx, |state, cx| state.set_value("", window, cx));
            }
        }
        true
    }

    pub(super) fn panel_activate_tab(
        &mut self,
        id: PanelId,
        idx: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .panels
            .get(&id)
            .is_some_and(|p| self.tab_locked(id, p.active_tab))
        {
            return;
        }
        self.overlays
            .close_if_matches(|o| matches!(o, Overlay::TabSwitcher(_)));
        if self
            .panels
            .get(&id)
            .is_some_and(|panel| panel.active_tab == idx)
        {
            cx.notify();
            return;
        }
        self.store_active_tab_snapshot(id);
        if self.load_panel_tab(id, idx, window, cx) {
            self.save_layout();
            cx.notify();
        }
    }

    pub(super) fn panel_close_tab(
        &mut self,
        id: PanelId,
        idx: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tabs_busy() {
            return;
        }
        self.overlays
            .close_if_matches(|o| matches!(o, Overlay::TabOptions(_)));
        self.overlays
            .close_if_matches(|o| matches!(o, Overlay::TabSwitcher(_)));
        self.store_active_tab_snapshot(id);
        let Some(closed_state) = self.capture_tab_snapshot(id, idx) else {
            return;
        };
        let (close_panel, was_active, next_active) = {
            let Some(panel) = self.panels.get_mut(&id) else {
                return;
            };
            if idx >= panel.tabs.len() {
                return;
            }
            let was_active = panel.active_tab == idx;
            panel.tabs.remove(idx);
            let close_panel = panel.tabs.is_empty();
            let next_active = if close_panel {
                None
            } else if was_active {
                panel.active_tab = panel.active_tab.min(panel.tabs.len() - 1);
                Some(panel.active_tab)
            } else {
                if panel.active_tab > idx {
                    panel.active_tab -= 1;
                }
                None
            };
            (close_panel, was_active, next_active)
        };
        self.session.closed_tabs.insert(0, closed_state);
        self.session.closed_tabs.truncate(20);
        self.settings.closed_tabs = self.session.closed_tabs.clone();
        self.save_settings();
        if close_panel {
            self.close_panel(id, window, cx);
        } else {
            if was_active {
                if let Some(next_active) = next_active {
                    self.load_panel_tab(id, next_active, window, cx);
                }
            }
            self.save_layout();
            cx.notify();
        }
    }

    pub(super) fn panel_close_left_tabs(&mut self, id: PanelId, cx: &mut Context<Self>) {
        let indices = self
            .panels
            .get(&id)
            .map(|panel| (0..panel.active_tab).collect())
            .unwrap_or_default();
        self.panel_close_tabs(id, indices, cx);
    }

    pub(super) fn panel_close_right_tabs(&mut self, id: PanelId, cx: &mut Context<Self>) {
        let indices = self
            .panels
            .get(&id)
            .map(|panel| ((panel.active_tab + 1)..panel.tabs.len()).collect())
            .unwrap_or_default();
        self.panel_close_tabs(id, indices, cx);
    }

    pub(super) fn panel_close_other_tabs(&mut self, id: PanelId, cx: &mut Context<Self>) {
        let indices = self
            .panels
            .get(&id)
            .map(|panel| {
                (0..panel.tabs.len())
                    .filter(|index| *index != panel.active_tab)
                    .collect()
            })
            .unwrap_or_default();
        self.panel_close_tabs(id, indices, cx);
    }

    pub(super) fn panel_close_all_tabs(
        &mut self,
        id: PanelId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tabs_busy() {
            return;
        }
        let Some((active_tab, tab_count)) = self
            .panels
            .get(&id)
            .map(|panel| (panel.active_tab, panel.tabs.len()))
        else {
            return;
        };
        self.overlays
            .close_if_matches(|o| matches!(o, Overlay::TabOptions(_)));
        self.store_active_tab_snapshot(id);
        let mut snapshots: Vec<_> = (0..tab_count)
            .filter_map(|index| {
                self.capture_tab_snapshot(id, index)
                    .map(|snapshot| (index, snapshot))
            })
            .collect();
        snapshots.sort_by_key(|(index, _)| (*index != active_tab, *index));
        self.session
            .closed_tabs
            .splice(0..0, snapshots.into_iter().map(|(_, snapshot)| snapshot));
        self.session.closed_tabs.truncate(20);
        self.settings.closed_tabs = self.session.closed_tabs.clone();
        self.save_settings();

        if let Some(panel) = self.panels.get_mut(&id) {
            panel.tabs.clear();
            panel.active_tab = 0;
        }
        self.close_panel(id, window, cx);
    }

    pub(super) fn panel_close_tabs(
        &mut self,
        id: PanelId,
        mut indices: Vec<usize>,
        cx: &mut Context<Self>,
    ) {
        if self.tabs_busy() {
            return;
        }
        let Some(active_tab) = self.panels.get(&id).map(|panel| panel.active_tab) else {
            return;
        };
        self.overlays
            .close_if_matches(|o| matches!(o, Overlay::TabOptions(_)));
        self.store_active_tab_snapshot(id);
        let tab_count = self.panels.get(&id).map_or(0, |panel| panel.tabs.len());
        indices.sort_unstable();
        indices.dedup();
        indices.retain(|index| *index < tab_count && *index != active_tab);
        indices.reverse();
        if indices.is_empty() {
            cx.notify();
            return;
        }

        let closed: Vec<config::ClosedTab> = indices
            .iter()
            .filter_map(|index| self.capture_tab_snapshot(id, *index))
            .collect();
        if let Some(panel) = self.panels.get_mut(&id) {
            for index in indices {
                panel.tabs.remove(index);
                if index < panel.active_tab {
                    panel.active_tab -= 1;
                }
            }
        }
        for snapshot in closed {
            self.session.closed_tabs.insert(0, snapshot);
        }
        self.session.closed_tabs.truncate(20);
        self.settings.closed_tabs = self.session.closed_tabs.clone();
        self.save_settings();
        self.save_layout();
        cx.notify();
    }

    pub(super) fn reopen_closed_tab(
        &mut self,
        idx: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if idx >= self.session.closed_tabs.len() {
            if self.session.closed_tabs.is_empty() {
                self.chrome.status_message = Some("No recently closed tabs".into());
                cx.notify();
            }
            return;
        }
        let mut snapshot = self.session.closed_tabs.remove(idx);
        let key = tabs::resume_snapshot(&mut snapshot);
        self.settings.closed_tabs = self.session.closed_tabs.clone();
        self.save_settings();
        let active = self.active;
        self.store_active_tab_snapshot(active);
        if let Some(panel) = self.panels.get_mut(&active) {
            panel.tabs.push(key.clone(), &mut self.tab_ids);
            if let Some(slot) = panel.tabs.state_mut(panel.tabs.len() - 1) {
                *slot = Some(snapshot);
            }
            panel.active_tab = panel.tabs.len() - 1;
        }
        self.load_panel_tab(
            active,
            self.panels.get(&active).map_or(0, |panel| panel.active_tab),
            window,
            cx,
        );
        self.save_layout();
        cx.notify();
    }

    #[cfg(test)]
    pub(super) fn move_tab(
        &mut self,
        from: PanelId,
        idx: usize,
        to: PanelId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target_idx = self.panels.get(&to).map_or(0, |p| p.tabs.len());
        self.move_tab_to(from, idx, to, target_idx, window, cx);
    }
    #[cfg(test)]
    pub(super) fn move_tab_to(
        &mut self,
        from: PanelId,
        idx: usize,
        to: PanelId,
        target_idx: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.panels.get(&from).and_then(|p| p.tabs.id(idx)) else {
            return;
        };
        let before = self.panels.get(&to).and_then(|p| p.tabs.id(target_idx));
        if let Err(e) = self.apply_tab_placement(
            Some((from, tab)),
            None,
            TabPlacement::Insert { panel: to, before },
            window.modifiers().control,
            window,
            cx,
        ) {
            self.chrome.status_message = Some(e.to_string());
            cx.notify();
        }
    }
    #[cfg(test)]
    pub(super) fn split_tab_to_edge(
        &mut self,
        from: PanelId,
        idx: usize,
        to: PanelId,
        edge: TabSplitEdge,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.panels.get(&from).and_then(|p| p.tabs.id(idx)) else {
            return;
        };
        if let Err(e) = self.apply_tab_placement(
            Some((from, tab)),
            None,
            TabPlacement::Split { panel: to, edge },
            window.modifiers().control,
            window,
            cx,
        ) {
            self.chrome.status_message = Some(e.to_string());
            cx.notify();
        }
    }
    pub(super) fn split_active(
        &mut self,
        id: PanelId,
        dir: SplitDir,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.panels.get(&id).map(|p| p.active_tab) else {
            return;
        };
        let Some(tab) = self.panels[&id].tabs.id(index) else {
            return;
        };
        let edge = if dir == SplitDir::SideBySide {
            TabSplitEdge::Right
        } else {
            TabSplitEdge::Bottom
        };
        if let Err(e) = self.apply_tab_placement(
            Some((id, tab)),
            None,
            TabPlacement::Split { panel: id, edge },
            true,
            window,
            cx,
        ) {
            self.chrome.status_message = Some(e.to_string());
            cx.notify();
        }
    }

    pub(super) fn close_panel(&mut self, id: PanelId, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs_busy() {
            return;
        }
        let mut leaves = Vec::new();
        self.tree.leaf_ids(&mut leaves);
        if leaves.as_slice() == [id] {
            if self.session.persist_session_layout {
                self.save_layout();
                self.settings.window_bounds = Some(config::SavedWindowBounds::from_window_bounds(
                    window.window_bounds(),
                ));
                self.save_settings();
            }
            window.remove_window();
            return;
        }
        if !self.tree.remove_leaf(id) {
            return;
        }
        self.overlays
            .close_if_matches(|o| matches!(o, Overlay::ClosedTabHistory(_)));
        self.panels.remove(&id);
        self.layout_cache.remove(id);
        let mut leaves = Vec::new();
        self.tree.leaf_ids(&mut leaves);
        if !leaves.contains(&self.active) {
            self.active = leaves.into_iter().next().unwrap_or(id);
        }
        self.save_layout();
        cx.notify();
    }

    pub(super) fn panel_new_tab(
        &mut self,
        id: PanelId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = self.new_tab_target(id);
        if let Some(index) = self.panel_add_tab(id, target, false, cx) {
            self.panel_activate_tab(id, index, window, cx);
        }
    }
}

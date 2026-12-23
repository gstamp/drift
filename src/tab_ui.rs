//! GPUI adapter for the tab workspace and native window handoff.
use super::*;
use crate::panels::PanelId;
use crate::tab_transfer::{
    Command as TransferCommand, Reply as TransferReply, Request as TransferRequest,
};
use crate::tab_workspace::{DropPlan, Geometry, Rect, Workspace};

#[derive(Clone)]
pub(super) struct PendingTabRestore {
    pub tab: TabId,
    pub generation: u64,
    pub snapshot: config::ClosedTab,
}

#[cfg(test)]
mod tests {
    use super::{
        Completion, DragState, Drift, TabDrag, TabPlacement, TransferCommand, TransferReply,
        TransferRequest,
    };
    use crate::fs;
    use crate::panels::PanelId;
    use gpui_kit::{AppContext, TestAppContext};
    #[gpui_kit::test]
    fn cross_window_docking_preserves_state_and_waits_for_acknowledgement(cx: &mut TestAppContext) {
        use crate::tab_workspace::SplitEdge;
        use gpui_kit::test::TestWindowExt as _;
        let config_dir = crate::tests::isolated_config("cross-window-docking");
        for copy in [false, true] {
            for target in 0..6 {
                // Each case starts with one tab, independent of the previous
                // case's intentionally persisted handoff layout.
                let _ = std::fs::remove_file(config_dir.join("settings.json"));
                let _ = std::fs::remove_file(config_dir.join("layouts.json"));
                let (source_window, source) =
                    crate::tests::tab_test_window(cx, Box::new(fs::MockBackend::default()));
                let (destination_window, destination) =
                    crate::tests::tab_test_window(cx, Box::new(fs::MockBackend::default()));
                let (drag, snapshot) = cx
                    .update_window(source_window, |_, window, cx| {
                        source.update(cx, |this, cx| {
                            this.panel_navigate(PanelId::from(0), "This PC", cx);
                            let panel = this.panels.get_mut(&PanelId::from(0)).unwrap();
                            panel.view_options.view = crate::ViewMode::Grid;
                            panel.view_options.grid_size = "large".into();
                            panel.content_zoom = 125;
                            panel.listing.file_query = "preserved query".into();
                            panel.tabs.push("This PC".to_string(), &mut this.tab_ids);
                            let drag = TabDrag {
                                from: PanelId::from(0),
                                tab: panel.tabs.id(0).unwrap(),
                                label: "This PC".into(),
                            };
                            let snapshot = this.capture_tab_snapshot(PanelId::from(0), 0).unwrap();
                            this.tab_ui.state = DragState::Transferring {
                                source: drag.clone(),
                                session: "dock".into(),
                                copy,
                            };
                            let _ = window;
                            (drag, snapshot)
                        })
                    })
                    .unwrap();
                cx.update_window(destination_window, |_, window, cx| {
                    window.render_frame(cx);
                    destination.update(cx, |this, cx| {
                        let geometry = this.tab_ui.geometry.borrow();
                        let panel = geometry.panels[&PanelId::from(0)];
                        let strip = geometry.strips[&PanelId::from(0)];
                        let (x, y) = match target {
                            0 => (strip.x + 1.0, strip.y + strip.height * 0.5),
                            1 => (panel.x + panel.width * 0.5, panel.y + panel.height * 0.5),
                            2 => (panel.x + 2.0, panel.y + panel.height * 0.5),
                            3 => (panel.x + panel.width - 2.0, panel.y + panel.height * 0.5),
                            4 => (panel.x + panel.width * 0.5, panel.y + 2.0),
                            _ => (panel.x + panel.width * 0.5, panel.y + panel.height - 2.0),
                        };
                        drop(geometry);
                        let reply = this.handle_tab_request(
                            TransferRequest::new(
                                "dock".into(),
                                TransferCommand::Hover {
                                    x: (x * window.scale_factor()) as i32,
                                    y: (y * window.scale_factor()) as i32,
                                    copy,
                                    label: "This PC".into(),
                                    sequence: 1,
                                },
                            ),
                            window,
                            cx,
                        );
                        let TransferReply::Target {
                            placement: Some(placement),
                            ..
                        } = reply
                        else {
                            panic!("missing docking target: {reply:?}");
                        };
                        if target >= 2 {
                            let expected = [
                                SplitEdge::Left,
                                SplitEdge::Right,
                                SplitEdge::Top,
                                SplitEdge::Bottom,
                            ][target - 2];
                            assert_eq!(
                                placement,
                                TabPlacement::Split {
                                    panel: PanelId::from(0),
                                    edge: expected
                                }
                            );
                        } else {
                            assert!(matches!(placement, TabPlacement::Insert { .. }));
                        }
                        assert!(matches!(
                            this.handle_tab_request(
                                TransferRequest::new(
                                    "dock".into(),
                                    TransferCommand::Prepare {
                                        snapshot: Box::new(snapshot.clone()),
                                        placement: Some(placement),
                                        replace_initial: false
                                    }
                                ),
                                window,
                                cx
                            ),
                            TransferReply::Prepared
                        ));
                        assert_eq!(this.panels.len(), 1);
                    });
                })
                .unwrap();
                cx.update(|cx| {
                    assert_eq!(source.read(cx).panels[&PanelId::from(0)].tabs.len(), 2);
                    assert_eq!(
                        source.read(cx).panels[&PanelId::from(0)].tabs.id(0),
                        Some(drag.tab)
                    );
                });
                cx.update_window(destination_window, |_, window, cx| {
                    destination.update(cx, |this, cx| {
                        assert!(matches!(
                            this.handle_tab_request(
                                TransferRequest::new("dock".into(), TransferCommand::Commit),
                                window,
                                cx
                            ),
                            TransferReply::Committed
                        ));
                        assert!(matches!(
                            this.handle_tab_request(
                                TransferRequest::new("dock".into(), TransferCommand::Commit),
                                window,
                                cx
                            ),
                            TransferReply::Committed
                        ));
                        assert!(matches!(
                            this.handle_tab_request(
                                TransferRequest::new("dock".into(), TransferCommand::Status),
                                window,
                                cx
                            ),
                            TransferReply::Committed
                        ));
                        assert_eq!(
                            this.panels
                                .values()
                                .map(|panel| panel.tabs.len())
                                .sum::<usize>(),
                            2
                        );
                        assert_eq!(this.panels.len(), if target >= 2 { 2 } else { 1 });
                    });
                    window.render_frame(cx);
                    window.render_frame(cx);
                    let app = destination.read(cx);
                    let active = &app.panels[&app.active];
                    assert!(active.view_options.view == crate::ViewMode::Grid);
                    assert_eq!(active.view_options.grid_size, "large");
                    assert_eq!(active.content_zoom, 125);
                    assert_eq!(active.listing.file_query, "preserved query");
                })
                .unwrap();
                cx.update_window(source_window, |_, window, cx| {
                    source.update(cx, |this, cx| {
                        this.tab_ui
                            .tx
                            .send(Completion::Transfer {
                                session: "dock".into(),
                                result: Ok(()),
                            })
                            .unwrap();
                        this.poll_tab_ui(window, cx);
                        assert_eq!(
                            this.panels[&PanelId::from(0)].tabs.len(),
                            if copy { 2 } else { 1 }
                        );
                        assert_eq!(
                            this.panels[&PanelId::from(0)]
                                .tabs
                                .index_of(drag.tab)
                                .is_some(),
                            copy
                        );
                        assert!(!this.tabs_busy());
                    });
                })
                .unwrap();
                cx.update_window(source_window, |_, window, _| window.remove_window())
                    .unwrap();
                cx.update_window(destination_window, |_, window, _| window.remove_window())
                    .unwrap();
            }
        }
    }
    #[gpui_kit::test]
    fn destination_commits_only_once_and_rejects_stale_preparations(cx: &mut TestAppContext) {
        let _config = crate::tests::isolated_config("tab-protocol");
        let (window, view) =
            crate::tests::tab_test_window(cx, Box::new(fs::MockBackend::default()));
        cx.update_window(window, |_, window, cx| {
            view.update(cx, |this, cx| {
                let snapshot = Drift::empty_tab_snapshot("This PC".into());
                let request =
                    |session: &str, command| TransferRequest::new(session.into(), command);
                let prepare = |snapshot| TransferCommand::Prepare {
                    snapshot: Box::new(snapshot),
                    placement: Some(TabPlacement::Insert {
                        panel: PanelId::from(0),
                        before: None,
                    }),
                    replace_initial: false,
                };
                assert!(matches!(
                    this.handle_tab_request(request("one", prepare(snapshot.clone())), window, cx),
                    TransferReply::Prepared
                ));
                assert_eq!(
                    this.panels[&PanelId::from(0)].tabs.len(),
                    1,
                    "prepare must not insert a tab"
                );
                assert!(matches!(
                    this.handle_tab_request(request("one", TransferCommand::Commit), window, cx),
                    TransferReply::Committed
                ));
                assert_eq!(this.panels[&PanelId::from(0)].tabs.len(), 2);
                assert!(matches!(
                    this.handle_tab_request(request("one", TransferCommand::Commit), window, cx),
                    TransferReply::Committed
                ));
                assert!(matches!(
                    this.handle_tab_request(request("one", TransferCommand::Status), window, cx),
                    TransferReply::Committed
                ));
                assert_eq!(
                    this.panels[&PanelId::from(0)].tabs.len(),
                    2,
                    "retry must not duplicate the tab"
                );
                assert!(matches!(
                    this.handle_tab_request(request("two", prepare(snapshot)), window, cx),
                    TransferReply::Prepared
                ));
                this.panels
                    .get_mut(&PanelId::from(0))
                    .unwrap()
                    .tabs
                    .push("This PC".to_string(), &mut this.tab_ids);
                assert!(matches!(
                    this.handle_tab_request(request("two", TransferCommand::Commit), window, cx),
                    TransferReply::Rejected(_)
                ));
                assert_eq!(this.panels[&PanelId::from(0)].tabs.len(), 3);
            });
        })
        .unwrap();
    }
    #[gpui_kit::test]
    fn escape_and_failed_transfer_keep_the_source(cx: &mut TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        let _config = crate::tests::isolated_config("tab-cancel");
        let (window, view) =
            crate::tests::tab_test_window(cx, Box::new(fs::MockBackend::default()));
        cx.update_window(window, |_, window, cx| {
            let source = view.update(cx, |this, cx| {
                let source = TabDrag {
                    from: PanelId::from(0),
                    tab: this.panels[&PanelId::from(0)].tabs.id(0).unwrap(),
                    label: "Source".into(),
                };
                this.begin_tab_drag(source.clone(), window, cx);
                source
            });
            window.press("escape", cx);
            assert!(!view.read(cx).tabs_busy());
            view.update(cx, |this, cx| {
                this.tab_ui.state = DragState::Transferring {
                    source: source.clone(),
                    session: "failed".into(),
                    copy: false,
                };
                this.tab_ui
                    .tx
                    .send(Completion::Transfer {
                        session: "failed".into(),
                        result: Err("Destination closed".into()),
                    })
                    .unwrap();
                this.poll_tab_ui(window, cx);
                assert_eq!(this.panels[&PanelId::from(0)].tabs.id(0), Some(source.tab));
                assert_eq!(this.panels[&PanelId::from(0)].tabs.len(), 1);
                assert!(!this.tabs_busy());
            });
        })
        .unwrap();
    }
}
impl std::ops::Deref for PendingTabRestore {
    type Target = config::ClosedTab;
    fn deref(&self) -> &Self::Target {
        &self.snapshot
    }
}

#[derive(Clone, Default)]
enum Destination {
    Local(TabPlacement),
    Remote {
        pid: u32,
        placement: Option<TabPlacement>,
    },
    NewWindow,
    #[default]
    Unavailable,
}
struct Dragging {
    source: TabDrag,
    session: String,
    copy: bool,
    destination: Destination,
    sequence: u64,
    inflight: bool,
    sent: Instant,
    remote_pid: Option<u32>,
}
#[derive(Default)]
enum DragState {
    #[default]
    Idle,
    Dragging(Dragging),
    Transferring {
        source: TabDrag,
        session: String,
        copy: bool,
    },
}
struct RemoteHover {
    session: String,
    placement: Option<TabPlacement>,
    plan: Option<DropPlan>,
    seen: Instant,
}
struct Prepared {
    plan: DropPlan,
    snapshot: config::ClosedTab,
    replace_initial: bool,
    created: Instant,
}
struct TabScroll {
    path: String,
    handle: ScrollHandle,
}
enum Completion {
    Hover {
        session: String,
        pid: u32,
        sequence: u64,
        result: Result<TransferReply, tab_transfer::TabTransferError>,
    },
    Transfer {
        session: String,
        result: Result<(), tab_transfer::TabTransferError>,
    },
}
pub(super) struct TabUi {
    state: DragState,
    pub geometry: Rc<RefCell<Geometry>>,
    pub strips: RefCell<HashMap<PanelId, ScrollHandle>>,
    scrolls: RefCell<HashMap<(TabId, String), TabScroll>>,
    remote_hover: Option<RemoteHover>,
    prepared: HashMap<String, Prepared>,
    committed: HashMap<String, Instant>,
    server: Option<tab_transfer::Server>,
    hwnd: usize,
    task: Option<Task<()>>,
    ghost: windows_tab_drag::Ghost,
    tx: Sender<Completion>,
    rx: Receiver<Completion>,
    awaiting_transfer: Option<Instant>,
}
pub(super) struct TabDragPreview {
    pub label: String,
    pub view: WeakEntity<Drift>,
    pub palette: config::Resolved,
}
impl Render for TabDragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let action = self
            .view
            .upgrade()
            .map(|view| view.read(cx).tab_drag_caption())
            .unwrap_or_default();
        div()
            .px_3()
            .py_2()
            .rounded_md()
            .bg(bg_tabbar(self.palette))
            .border_1()
            .border_color(accent(self.palette))
            .text_sm()
            .text_color(text_main(self.palette))
            .child(format!("{} · {action}", self.label))
            .with_animation(
                "tab-drag-preview-enter",
                motion::entrance_animation_at(motion::DURATION_FAST),
                |preview, progress| preview.opacity(0.7 + 0.3 * progress),
            )
    }
}
impl Default for TabUi {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            state: DragState::Idle,
            geometry: Rc::new(RefCell::new(Geometry::default())),
            strips: RefCell::new(HashMap::new()),
            scrolls: RefCell::new(HashMap::new()),
            remote_hover: None,
            prepared: HashMap::new(),
            committed: HashMap::new(),
            server: None,
            hwnd: 0,
            task: None,
            ghost: Default::default(),
            tx,
            rx,
            awaiting_transfer: None,
        }
    }
}
impl Drop for TabUi {
    fn drop(&mut self) {
        windows_tab_drag::unregister(self.hwnd);
    }
}

fn rect(bounds: Bounds<Pixels>) -> Rect {
    Rect {
        x: f32::from(bounds.origin.x),
        y: f32::from(bounds.origin.y),
        width: f32::from(bounds.size.width),
        height: f32::from(bounds.size.height),
    }
}
fn gpui_bounds(r: Rect) -> Bounds<Pixels> {
    Bounds::new(point(px(r.x), px(r.y)), size(px(r.width), px(r.height)))
}

impl Drift {
    fn tab_drag_caption(&self) -> String {
        let DragState::Dragging(d) = &self.tab_ui.state else {
            return "Transferring".into();
        };
        let mut copy = d.copy;
        if let Destination::Local(p) = d.destination {
            if let Ok(plan) = tab_workspace::plan_drop(
                &self.tab_workspace(),
                Some((d.source.from, d.source.tab)),
                p,
                copy,
                self.tab_ui.geometry.borrow().workspace,
            ) {
                copy = plan.copy;
            }
        }
        let verb = if copy { "Copy" } else { "Move" };
        match d.destination {
            Destination::Local(TabPlacement::Split { edge, .. }) => {
                format!("{verb} into {} split", edge.label())
            }
            Destination::Local(_) => format!("{verb} tab"),
            Destination::Remote {
                placement: Some(_), ..
            } => format!("{verb} to Drift window"),
            Destination::NewWindow => format!("{verb} to new window"),
            _ => "Cannot drop here".into(),
        }
    }
    pub(super) fn tab_workspace(&self) -> Workspace {
        Workspace {
            tree: self.tree.clone(),
            tabs: self
                .panels
                .iter()
                .map(|(id, p)| {
                    (
                        *id,
                        (0..p.tabs.len()).filter_map(|i| p.tabs.id(i)).collect(),
                    )
                })
                .collect(),
            next_panel: self.panel_ids.peek(),
        }
    }
    fn tab_workspace_bounds(&self, window: &Window) -> Rect {
        let size = window.bounds().size;
        Rect {
            x: self.sidebar_width(),
            y: f32::from(TITLE_BAR_HEIGHT),
            width: (f32::from(size.width) - self.sidebar_width()).max(0.0),
            height: (f32::from(size.height) - f32::from(TITLE_BAR_HEIGHT)).max(0.0),
        }
    }
    pub(super) fn tab_locked(&self, panel: PanelId, index: usize) -> bool {
        let source = match &self.tab_ui.state {
            DragState::Dragging(d) => Some(&d.source),
            DragState::Transferring { source, .. } => Some(source),
            _ => None,
        };
        source.is_some_and(|s| {
            s.from == panel && self.panels.get(&panel).and_then(|p| p.tabs.id(index)) == Some(s.tab)
        })
    }
    pub(super) fn tabs_busy(&self) -> bool {
        !matches!(self.tab_ui.state, DragState::Idle)
    }
    pub(super) fn apply_tab_placement(
        &mut self,
        source: Option<(PanelId, TabId)>,
        snapshot: Option<config::ClosedTab>,
        placement: TabPlacement,
        copy: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), tab_transfer::TabTransferError> {
        let plan = tab_workspace::plan_drop(
            &self.tab_workspace(),
            source,
            placement,
            copy,
            self.tab_workspace_bounds(window),
        )
        .map_err(str::to_string)?;
        self.commit_tab_plan(plan, snapshot, window, cx)
    }
    fn commit_tab_plan(
        &mut self,
        plan: DropPlan,
        snapshot: Option<config::ClosedTab>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), tab_transfer::TabTransferError> {
        if !plan.is_current(&self.tab_workspace()) {
            return Err("The tab layout changed; try the drop again".into());
        }
        if let Some((from, index)) = plan.source {
            if !plan.copy
                && !plan.new_panel
                && from == plan.target_panel
                && index == plan.target_index
            {
                return Ok(());
            }
        }
        let captured = match plan.source {
            Some((from, index)) => self.capture_tab_snapshot(from, index),
            None => snapshot,
        };
        let snapshot = captured.ok_or("Could not capture the tab")?;
        let mut record = match plan.source {
            Some((from, index)) if !plan.copy => self
                .panels
                .get(&from)
                .and_then(|panel| panel.tabs.record(index))
                .cloned()
                .ok_or("Source tab is gone")?,
            _ => tabs::TabRecord::new(self.tab_ids.issue(), snapshot.path.clone()),
        };
        record.snapshot = Some(snapshot);
        self.store_active_tab_snapshot(plan.target_panel);
        if let Some((from, _)) = plan.source {
            self.store_active_tab_snapshot(from);
        }
        let original_active = plan.source.and_then(|(from, _)| {
            self.panels
                .get(&from)
                .and_then(|panel| panel.tabs.id(panel.active_tab))
        });
        let mut fresh = if plan.new_panel {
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
            let mut p = PanelView::build(
                window,
                cx,
                plan.target_panel,
                &record.path,
                &mut store,
                &mut self.tab_ids,
            );
            p.tabs.clear();
            Some(p)
        } else {
            None
        };
        let source_reload = if let Some((from, index)) = plan.source.filter(|_| !plan.copy) {
            let p = self.panels.get_mut(&from).ok_or("Source panel is gone")?;
            let was_active = p.active_tab == index;
            p.tabs.remove(index);
            if p.tabs.is_empty() {
                None
            } else {
                p.active_tab = original_active
                    .and_then(|id| p.tabs.index_of(id))
                    .unwrap_or(index.min(p.tabs.len() - 1));
                was_active.then_some((from, p.active_tab))
            }
        } else {
            None
        };
        let inserted = record.id;
        if let Some(mut p) = fresh.take() {
            p.tabs.push_record(record);
            self.panels.insert(plan.target_panel, p);
            // The planner chose this panel from the snapshot. Keep the
            // generator past it, so no later panel reuses the number.
            self.panel_ids.skip_past(plan.target_panel.get());
        } else {
            self.panels
                .get_mut(&plan.target_panel)
                .ok_or("Target panel is gone")?
                .tabs
                .insert_record(plan.target_index, record);
        }
        self.tree = plan.tree;
        if let Some(removed) = plan.remove_panel {
            self.remove_tab_panel_runtime(removed);
        }
        if let Some((from, index)) = source_reload.filter(|(from, _)| *from != plan.target_panel) {
            self.load_panel_tab(from, index, window, cx);
        }
        let same_strip = plan
            .source
            .is_some_and(|(from, _)| from == plan.target_panel)
            && !plan.copy
            && !plan.new_panel;
        let active_id = if same_strip {
            original_active.unwrap_or(inserted)
        } else {
            inserted
        };
        let index = self
            .panels
            .get(&plan.target_panel)
            .and_then(|panel| panel.tabs.index_of(active_id))
            .ok_or("Target tab is gone")?;
        self.panels
            .get_mut(&plan.target_panel)
            .ok_or("Target panel is gone")?
            .active_tab = index;
        self.active = plan.target_panel;
        if !same_strip {
            self.load_panel_tab(plan.target_panel, index, window, cx);
        }
        self.close_overlays();
        self.save_layout();
        cx.notify();
        Ok(())
    }
    fn remove_tab_panel_runtime(&mut self, id: PanelId) {
        self.panels.remove(&id);
        self.layout_cache.remove(id);
        self.photo_layouts.remove(id);
        self.session.pending_tab_restores.remove(&id);
        self.session.pending_listing_refresh_states.remove(&id);
        self.details_horizontal_scroll.borrow_mut().remove(&id);
        self.tab_ui.strips.borrow_mut().remove(&id);
    }
    fn finish_tab_handoff(
        &mut self,
        source: &TabDrag,
        copy: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if copy {
            return;
        }
        let Some(index) = self
            .panels
            .get(&source.from)
            .and_then(|p| p.tabs.index_of(source.tab))
        else {
            return;
        };
        let Some(p) = self.panels.get_mut(&source.from) else {
            return;
        };
        let was_active = p.active_tab == index;
        p.tabs.remove(index);
        if p.tabs.is_empty() {
            if self.panels.len() == 1 {
                if self.session.persist_session_layout {
                    let _ = std::fs::remove_file(self.config_store.layouts_path());
                    self.session.persist_session_layout = false;
                }
                window.remove_window();
                return;
            }
            self.tree.remove_leaf(source.from);
            self.remove_tab_panel_runtime(source.from);
            if self.active == source.from {
                let mut ids = Vec::new();
                self.tree.leaf_ids(&mut ids);
                self.active = ids[0];
            }
        } else {
            if p.active_tab > index {
                p.active_tab -= 1;
            }
            p.active_tab = p.active_tab.min(p.tabs.len() - 1);
            if was_active {
                let index = p.active_tab;
                self.load_panel_tab(source.from, index, window, cx);
            }
        }
        self.save_layout();
        cx.notify();
    }
    pub(super) fn begin_tab_drag(
        &mut self,
        source: TabDrag,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tabs_busy() {
            return;
        }
        self.store_active_tab_snapshot(source.from);
        self.close_overlays();
        self.chrome.focus_handle.focus(window, cx);
        let session = format!(
            "{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        );
        self.tab_ui.state = DragState::Dragging(Dragging {
            source,
            session,
            copy: window.modifiers().control,
            destination: Destination::Unavailable,
            sequence: 0,
            inflight: false,
            sent: self
                .clock
                .now()
                .checked_sub(Duration::from_secs(1))
                .unwrap_or_else(|| self.clock.now()),
            remote_pid: None,
        });
        cx.notify();
    }
    pub(super) fn cancel_tab_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let DragState::Dragging(d) = &self.tab_ui.state {
            if let Some(pid) = d.remote_pid {
                let request = TransferRequest::new(d.session.clone(), TransferCommand::Leave);
                thread::spawn(move || {
                    let _ = tab_transfer::call(pid, &request);
                });
            }
        }
        if matches!(self.tab_ui.state, DragState::Transferring { .. }) {
            return;
        }
        self.tab_ui.state = DragState::Idle;
        self.tab_ui.ghost.hide();
        cx.stop_active_drag(window);
        cx.notify();
    }
    pub(super) fn ensure_tab_ui(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tab_ui.task.is_some() {
            return;
        }
        self.tab_ui.hwnd = windows_tab_drag::handle(window);
        if self.tab_ui.hwnd != 0 {
            // Local targeting remains available if cross-process transport fails.
            windows_tab_drag::register(self.tab_ui.hwnd);
            match tab_transfer::start() {
                Ok(server) => {
                    self.tab_ui.server = Some(server);
                }
                Err(error) => {
                    self.chrome.status_message =
                        Some(format!("Tab window transfer unavailable: {error}"))
                }
            }
        }
        self.tab_ui.task = Some(cx.spawn_in(window, async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(16))
                .await;
            if cx
                .update(|window, cx| this.update(cx, |this, cx| this.poll_tab_ui(window, cx)))
                .is_err()
            {
                break;
            }
        }));
    }
    fn poll_tab_ui(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        while let Ok(completion) = self.tab_ui.rx.try_recv() {
            match completion {
                Completion::Hover {
                    session,
                    pid,
                    sequence,
                    result,
                } => {
                    if let DragState::Dragging(d) = &mut self.tab_ui.state {
                        if d.session == session {
                            d.inflight = false;
                            if d.remote_pid == Some(pid) && d.sequence == sequence {
                                d.destination = match result {
                                    Ok(TransferReply::Target { placement, .. }) => {
                                        Destination::Remote { pid, placement }
                                    }
                                    _ => Destination::Remote {
                                        pid,
                                        placement: None,
                                    },
                                };
                                cx.notify();
                            }
                        }
                    }
                }
                Completion::Transfer { session, result } => {
                    let state = std::mem::take(&mut self.tab_ui.state);
                    if let DragState::Transferring {
                        source,
                        session: expected,
                        copy,
                    } = state
                    {
                        if session == expected {
                            match result {
                                Ok(()) => self.finish_tab_handoff(&source, copy, window, cx),
                                Err(e) => {
                                    self.chrome.status_message = Some(e.to_string());
                                    cx.notify();
                                }
                            }
                        } else {
                            self.tab_ui.state = DragState::Transferring {
                                source,
                                session: expected,
                                copy,
                            };
                        }
                    } else {
                        self.tab_ui.state = state;
                    }
                }
            }
        }
        let mut incoming = Vec::new();
        if let Some(server) = &self.tab_ui.server {
            while let Ok(message) = server.incoming.try_recv() {
                incoming.push(message);
            }
        }
        for message in incoming {
            let reply = self.handle_tab_request(message.request, window, cx);
            let _ = message.reply.send(reply);
        }
        let now = self.clock.now();
        self.tab_ui
            .prepared
            .retain(|_, p| now.saturating_duration_since(p.created) < Duration::from_secs(10));
        self.tab_ui
            .committed
            .retain(|_, t| now.saturating_duration_since(*t) < Duration::from_secs(120));
        if self
            .tab_ui
            .remote_hover
            .as_ref()
            .is_some_and(|h| now.saturating_duration_since(h.seen) > Duration::from_millis(500))
        {
            self.tab_ui.remote_hover = None;
            cx.notify();
        }
        if self
            .tab_ui
            .awaiting_transfer
            .is_some_and(|t| now.saturating_duration_since(t) > Duration::from_secs(12))
        {
            window.remove_window();
            return;
        }
        if matches!(self.tab_ui.state, DragState::Dragging(_)) {
            if self.tab_ui.hwnd != 0
                && windows_tab_drag::left_down()
                && !windows_tab_drag::captured(self.tab_ui.hwnd)
            {
                self.cancel_tab_drag(window, cx);
                return;
            }
            if let Some((x, y)) = (self.tab_ui.hwnd != 0)
                .then(windows_tab_drag::cursor)
                .flatten()
            {
                self.update_tab_pointer(x, y, window, cx);
            }
        }
    }
    fn handle_tab_request(
        &mut self,
        request: TransferRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> TransferReply {
        let session = request.session;
        match request.command {
            TransferCommand::Hover {
                x,
                y,
                copy,
                label: _,
                sequence,
            } => {
                if self.tabs_busy()
                    || self.overlays.is(Overlay::Options)
                    || self.tab_ui.awaiting_transfer.is_some()
                {
                    return TransferReply::Target {
                        placement: None,
                        sequence,
                    };
                }
                let (x, y) =
                    windows_tab_drag::client_point(self.tab_ui.hwnd, x, y, window.scale_factor());
                let previous = self
                    .tab_ui
                    .remote_hover
                    .as_ref()
                    .filter(|h| h.session == session)
                    .and_then(|h| h.placement);
                let placement = self.tab_ui.geometry.borrow().target(x, y, previous);
                let plan = placement.and_then(|p| {
                    tab_workspace::plan_drop(
                        &self.tab_workspace(),
                        None,
                        p,
                        copy,
                        self.tab_workspace_bounds(window),
                    )
                    .ok()
                });
                let placement = plan.as_ref().and(placement);
                self.autoscroll_tab_strip(x, y);
                self.tab_ui.remote_hover = Some(RemoteHover {
                    session,
                    placement,
                    plan,
                    seen: self.clock.now(),
                });
                cx.notify();
                TransferReply::Target {
                    placement,
                    sequence,
                }
            }
            TransferCommand::Leave => {
                if self
                    .tab_ui
                    .remote_hover
                    .as_ref()
                    .is_some_and(|h| h.session == session)
                {
                    self.tab_ui.remote_hover = None;
                    cx.notify();
                }
                TransferReply::Unknown
            }
            TransferCommand::Prepare {
                snapshot,
                placement,
                replace_initial,
            } => {
                if self.tab_ui.committed.contains_key(&session) {
                    return TransferReply::Committed;
                }
                if let Some(p) = self.tab_ui.prepared.get(&session) {
                    return if p.plan.is_current(&self.tab_workspace()) {
                        TransferReply::Prepared
                    } else {
                        TransferReply::Rejected("Destination changed".into())
                    };
                }
                if self.tabs_busy() || self.overlays.is(Overlay::Options) {
                    return TransferReply::Rejected("Destination is busy".into());
                }
                if replace_initial != self.tab_ui.awaiting_transfer.is_some() {
                    return TransferReply::Rejected("Invalid window handoff".into());
                }
                let placement = placement.unwrap_or(TabPlacement::Insert {
                    panel: self.active,
                    before: None,
                });
                match tab_workspace::plan_drop(
                    &self.tab_workspace(),
                    None,
                    placement,
                    false,
                    self.tab_workspace_bounds(window),
                ) {
                    Ok(plan) => {
                        self.tab_ui.prepared.insert(
                            session,
                            Prepared {
                                plan,
                                snapshot: *snapshot,
                                replace_initial,
                                created: self.clock.now(),
                            },
                        );
                        TransferReply::Prepared
                    }
                    Err(e) => TransferReply::Rejected(e.into()),
                }
            }
            TransferCommand::Commit => {
                if self.tab_ui.committed.contains_key(&session) {
                    return TransferReply::Committed;
                }
                let Some(prepared) = self.tab_ui.prepared.remove(&session) else {
                    return TransferReply::Unknown;
                };
                match self.commit_tab_plan(prepared.plan, Some(prepared.snapshot), window, cx) {
                    Ok(()) => {
                        if prepared.replace_initial {
                            if let Some(p) = self.panels.get_mut(&self.active) {
                                if p.tabs.len() > 1 {
                                    p.tabs.remove(0);
                                    p.active_tab = p.active_tab.saturating_sub(1);
                                }
                            }
                            self.tab_ui.awaiting_transfer = None;
                        }
                        self.tab_ui.committed.insert(session, self.clock.now());
                        self.tab_ui.remote_hover = None;
                        window.activate_window();
                        cx.notify();
                        TransferReply::Committed
                    }
                    Err(e) => TransferReply::Rejected(e.to_string()),
                }
            }
            TransferCommand::Status => {
                if self.tab_ui.committed.contains_key(&session) {
                    TransferReply::Committed
                } else if self.tab_ui.prepared.contains_key(&session) {
                    TransferReply::Prepared
                } else {
                    TransferReply::Unknown
                }
            }
            TransferCommand::Abort => {
                self.tab_ui.prepared.remove(&session);
                if self.tab_ui.awaiting_transfer.is_some() {
                    window.remove_window();
                }
                TransferReply::Unknown
            }
        }
    }
    pub(super) fn mark_tab_transfer_window(&mut self, window: &mut Window, bounds: Option<Rect>) {
        self.tab_ui.awaiting_transfer = Some(self.clock.now());
        if let Some(bounds) = bounds {
            windows_tab_drag::position(windows_tab_drag::handle(window), bounds);
        }
    }
    fn update_tab_pointer(
        &mut self,
        screen_x: i32,
        screen_y: i32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state = std::mem::take(&mut self.tab_ui.state);
        let DragState::Dragging(mut d) = state else {
            self.tab_ui.state = state;
            return;
        };
        d.copy = windows_tab_drag::control();
        let destination =
            windows_tab_drag::destination(screen_x, screen_y, self.tab_ui.ghost.handle());
        let previous = match d.destination {
            Destination::Local(p) => Some(p),
            _ => None,
        };
        if destination == Some(std::process::id()) || self.tab_ui.hwnd == 0 {
            let (x, y) = windows_tab_drag::client_point(
                self.tab_ui.hwnd,
                screen_x,
                screen_y,
                window.scale_factor(),
            );
            let target = self.tab_ui.geometry.borrow().local_target(
                x,
                y,
                previous,
                (d.source.from, d.source.tab),
                d.copy,
            );
            d.destination = target
                .filter(|p| {
                    tab_workspace::plan_drop(
                        &self.tab_workspace(),
                        Some((d.source.from, d.source.tab)),
                        *p,
                        d.copy,
                        self.tab_workspace_bounds(window),
                    )
                    .is_ok()
                })
                .map(Destination::Local)
                .unwrap_or_default();
            self.autoscroll_tab_strip(x, y);
            self.tab_ui.ghost.hide();
        } else if let Some(pid) = destination {
            if d.remote_pid != Some(pid) {
                d.destination = Destination::Remote {
                    pid,
                    placement: None,
                };
            }
            if !d.inflight
                && self.clock.now().saturating_duration_since(d.sent) >= Duration::from_millis(32)
            {
                d.sequence += 1;
                d.inflight = true;
                d.sent = self.clock.now();
                let sequence = d.sequence;
                let session = d.session.clone();
                let tx = self.tab_ui.tx.clone();
                let request = TransferRequest::new(
                    session.clone(),
                    TransferCommand::Hover {
                        x: screen_x,
                        y: screen_y,
                        copy: d.copy,
                        label: d.source.label.clone(),
                        sequence,
                    },
                );
                thread::spawn(move || {
                    let result = tab_transfer::call(pid, &request);
                    let _ = tx.send(Completion::Hover {
                        session,
                        pid,
                        sequence,
                        result,
                    });
                });
            }
            self.tab_ui.ghost.update(
                screen_x,
                screen_y,
                &format!(
                    "{} · {} to Drift window",
                    d.source.label,
                    if d.copy { "Copy" } else { "Move" }
                ),
            );
        } else {
            d.destination = Destination::NewWindow;
            self.tab_ui.ghost.update(
                screen_x,
                screen_y,
                &format!(
                    "{} · {} to new window",
                    d.source.label,
                    if d.copy { "Copy" } else { "Move" }
                ),
            );
        }
        if d.remote_pid != destination.filter(|p| *p != std::process::id()) {
            if let Some(pid) = d.remote_pid {
                let request = TransferRequest::new(d.session.clone(), TransferCommand::Leave);
                thread::spawn(move || {
                    let _ = tab_transfer::call(pid, &request);
                });
            }
            d.remote_pid = destination.filter(|p| *p != std::process::id());
        }
        self.tab_ui.state = DragState::Dragging(d);
        cx.notify();
    }
    pub(super) fn release_tab_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Refresh native location and modifiers at mouse-up, not the last hover frame.
        if let Some((x, y)) = (self.tab_ui.hwnd != 0)
            .then(windows_tab_drag::cursor)
            .flatten()
        {
            self.update_tab_pointer(x, y, window, cx);
        }
        let state = std::mem::take(&mut self.tab_ui.state);
        let DragState::Dragging(d) = state else {
            self.tab_ui.state = state;
            return;
        };
        self.tab_ui.ghost.hide();
        cx.stop_active_drag(window);
        let Some(index) = self
            .panels
            .get(&d.source.from)
            .and_then(|p| p.tabs.index_of(d.source.tab))
        else {
            return;
        };
        let Some(snapshot) = self.capture_tab_snapshot(d.source.from, index) else {
            return;
        };
        match d.destination {
            Destination::Local(placement) => {
                if let Err(e) = self.apply_tab_placement(
                    Some((d.source.from, d.source.tab)),
                    None,
                    placement,
                    d.copy,
                    window,
                    cx,
                ) {
                    self.chrome.status_message = Some(e.to_string());
                }
                cx.notify();
            }
            Destination::Remote { pid, placement } => {
                let session = d.session.clone();
                let tx = self.tab_ui.tx.clone();
                let pointer = windows_tab_drag::cursor();
                let copy = d.copy;
                self.tab_ui.state = DragState::Transferring {
                    source: d.source,
                    session: d.session,
                    copy,
                };
                thread::spawn(move || {
                    let result = (|| {
                        let (x, y) = pointer.ok_or("Could not locate drop")?;
                        let request = TransferRequest::new(
                            session.clone(),
                            TransferCommand::Hover {
                                x,
                                y,
                                copy,
                                label: String::new(),
                                sequence: u64::MAX,
                            },
                        );
                        let target = match tab_transfer::call(pid, &request)? {
                            TransferReply::Target {
                                placement: Some(p), ..
                            } => p,
                            TransferReply::Target {
                                placement: None, ..
                            } => return Err("No valid tab target in that window".into()),
                            _ => return Err("Destination window is unavailable".into()),
                        };
                        let _ = placement;
                        tab_transfer::transfer(pid, session.clone(), snapshot, Some(target), false)
                    })();
                    let _ = tx.send(Completion::Transfer { session, result });
                });
                cx.notify();
            }
            Destination::NewWindow => {
                let Some((x, y)) = windows_tab_drag::cursor() else {
                    return;
                };
                let size = match window.window_bounds() {
                    WindowBounds::Windowed(bounds)
                    | WindowBounds::Maximized(bounds)
                    | WindowBounds::Fullscreen(bounds) => bounds.size,
                };
                let scale = window.scale_factor();
                let bounds = windows_tab_drag::window_bounds_at(
                    x,
                    y,
                    f32::from(size.width) * scale,
                    f32::from(size.height) * scale,
                );
                let session = d.session.clone();
                let tx = self.tab_ui.tx.clone();
                self.tab_ui.state = DragState::Transferring {
                    source: d.source,
                    session: d.session,
                    copy: d.copy,
                };
                let clock = self.clock.clone();
                thread::spawn(move || {
                    let result = (|| -> Result<(), tab_transfer::TabTransferError> {
                        let exe = std::env::current_exe()
                            .map_err(|e| tab_transfer::TabTransferError::failed(e.to_string()))?;
                        let bounds_arg = serde_json::to_string(&bounds)
                            .map_err(|e| tab_transfer::TabTransferError::failed(e.to_string()))?;
                        let mut child = Command::new(exe)
                            .arg("--new-window")
                            .arg("--tab-transfer-window")
                            .arg("--tab-window-bounds")
                            .arg(bounds_arg)
                            .spawn()
                            .map_err(|e| tab_transfer::TabTransferError::failed(e.to_string()))?;
                        let pid = child.id();
                        let started = clock.now();
                        loop {
                            match tab_transfer::call(
                                pid,
                                &TransferRequest::new(session.clone(), TransferCommand::Status),
                            ) {
                                Ok(_) => break,
                                Err(_) if started.elapsed() < Duration::from_secs(8) => {
                                    if child.try_wait().map_err(|e| e.to_string())?.is_some() {
                                        return Err(
                                            "New Drift window exited before receiving its tab"
                                                .into(),
                                        );
                                    }
                                    thread::sleep(Duration::from_millis(50));
                                }
                                Err(e) => {
                                    return Err(tab_transfer::TabTransferError::failed(format!(
                                        "New window was not ready: {e}"
                                    )))
                                }
                            }
                        }
                        tab_transfer::transfer(pid, session.clone(), snapshot, None, true)
                    })();
                    let _ = tx.send(Completion::Transfer { session, result });
                });
                cx.notify();
            }
            Destination::Unavailable => {
                cx.notify();
            }
        }
    }
    fn autoscroll_tab_strip(&self, x: f32, y: f32) {
        let geometry = self.tab_ui.geometry.borrow();
        for (id, r) in &geometry.strips {
            if r.contains(x, y) {
                if let Some(handle) = self.tab_ui.strips.borrow().get(id) {
                    let mut offset = handle.offset();
                    let max = handle.max_offset();
                    if x < r.x + 24.0 {
                        offset.x = (offset.x + px(8.0)).min(px(0.0));
                    } else if x > r.x + r.width - 24.0 {
                        offset.x = (offset.x - px(8.0)).max(-max.x);
                    }
                    handle.set_offset(offset);
                }
            }
        }
    }
    pub(super) fn tab_scroll(&self, panel: PanelId, name: impl Into<String>) -> ScrollHandle {
        let name = name.into();
        let tab = self
            .panels
            .get(&panel)
            .and_then(|p| p.tabs.id(p.active_tab))
            .unwrap_or(tabs::TabId::from(0));
        let key = (tab, name.clone());
        let path = self
            .panels
            .get(&panel)
            .map(|p| p.current.clone())
            .unwrap_or_default();
        let mut scrolls = self.tab_ui.scrolls.borrow_mut();
        if scrolls.get(&key).is_some_and(|s| s.path != path) {
            scrolls.remove(&key);
        }
        scrolls
            .entry(key)
            .or_insert_with(|| {
                let handle = ScrollHandle::new();
                if let Some(Some(snapshot)) = self
                    .panels
                    .get(&panel)
                    .and_then(|p| p.tabs.state(p.active_tab))
                    .filter(|snapshot| snapshot.as_ref().is_some_and(|s| s.path == path))
                {
                    if let Some(offset) = snapshot.scroll_offsets.get(&name) {
                        handle.set_offset(point(px(offset[0]), px(offset[1])));
                    }
                }
                TabScroll { path, handle }
            })
            .handle
            .clone()
    }
    pub(super) fn capture_tab_scroll(&self, tab: TabId) -> HashMap<String, [f32; 2]> {
        let path = self
            .panels
            .values()
            .find_map(|p| p.tabs.index_of(tab).and_then(|i| p.tabs.get(i)));
        self.tab_ui
            .scrolls
            .borrow()
            .iter()
            .filter(|((id, _), s)| *id == tab && path == Some(&s.path))
            .map(|((_, name), h)| {
                let p = h.handle.offset();
                (name.clone(), [f32::from(p.x), f32::from(p.y)])
            })
            .collect()
    }
    pub(super) fn tab_geometry_tracker(
        &self,
        panel: PanelId,
        kind: &'static str,
        tab: Option<TabId>,
    ) -> AnyElement {
        let geometry = self.tab_ui.geometry.clone();
        canvas(
            |_, _, _| (),
            move |bounds, _, _, _| {
                let mut g = geometry.borrow_mut();
                let r = rect(bounds);
                match kind {
                    "panel" => {
                        g.panels.insert(panel, r);
                    }
                    "strip" => {
                        g.strips.insert(panel, r);
                    }
                    "tab" => {
                        if let Some(tab) = tab {
                            g.tabs.insert((panel, tab), r);
                        }
                    }
                    _ => {}
                }
            },
        )
        .absolute()
        .size_full()
        .into_any_element()
    }
    pub(super) fn tab_drag_layer(&self, cx: &mut Context<Self>) -> AnyElement {
        let palette = self.palette;
        let geometry = self.tab_ui.geometry.clone();
        let view = cx.entity();
        let preview = match &self.tab_ui.state {
            DragState::Dragging(d) => match d.destination {
                Destination::Local(p) => tab_workspace::plan_drop(
                    &self.tab_workspace(),
                    Some((d.source.from, d.source.tab)),
                    p,
                    d.copy,
                    geometry.borrow().workspace,
                )
                .ok()
                .map(|plan| (plan.preview, p)),
                _ => None,
            },
            _ => self.tab_ui.remote_hover.as_ref().and_then(|h| {
                h.plan
                    .as_ref()
                    .zip(h.placement)
                    .map(|(plan, placement)| (plan.preview, placement))
            }),
        };
        canvas(
            |_, _, _| (),
            move |_, _, window, cx| {
                // The target highlight eases in rather than appearing abruptly,
                // and the insertion caret glides between drop zones. Both snap
                // when motion is disabled because the springs zero out.
                let alpha_policy = gpui_kit::base::Spring::new(motion::DURATION_FAST);
                let caret_policy = gpui_kit::base::Spring::new(motion::DURATION_FAST)
                    .with_damping(0.9)
                    .with_epsilon(0.5);
                let highlight = gpui_kit::base::motion::spring(
                    "tab-drop-highlight",
                    if preview.is_some() { 1.0 } else { 0.0 },
                    alpha_policy,
                    window,
                    cx,
                );
                let caret_state = window
                    .use_keyed_state("tab-drop-caret", cx, |_, _| None::<tab_workspace::Rect>);
                let current_caret =
                    preview.and_then(|(_, placement)| geometry.borrow().caret(placement));
                if let Some(rect) = current_caret {
                    caret_state.update(cx, |state, _| *state = Some(rect));
                }
                let last_caret = *caret_state.read(cx);

                if let Some((preview, _)) = preview {
                    let r = gpui_bounds(preview);
                    window.paint_quad(fill(
                        r,
                        accent(palette)
                            .alpha((if current_caret.is_some() { 0.04 } else { 0.13 }) * highlight),
                    ));
                    for edge in [
                        Rect {
                            height: 2.0,
                            ..preview
                        },
                        Rect {
                            y: preview.y + preview.height - 2.0,
                            height: 2.0,
                            ..preview
                        },
                        Rect {
                            width: 2.0,
                            ..preview
                        },
                        Rect {
                            x: preview.x + preview.width - 2.0,
                            width: 2.0,
                            ..preview
                        },
                    ] {
                        window
                            .paint_quad(fill(gpui_bounds(edge), accent(palette).alpha(highlight)));
                    }
                }
                let caret_visibility = gpui_kit::base::motion::spring(
                    "tab-drop-caret-visibility",
                    if current_caret.is_some() { 1.0 } else { 0.0 },
                    alpha_policy,
                    window,
                    cx,
                );
                if let Some(caret) = last_caret {
                    if highlight * caret_visibility > 0.01 {
                        let x = gpui_kit::base::motion::spring(
                            "tab-drop-caret-x",
                            caret.x,
                            caret_policy,
                            window,
                            cx,
                        );
                        let y = gpui_kit::base::motion::spring(
                            "tab-drop-caret-y",
                            caret.y,
                            caret_policy,
                            window,
                            cx,
                        );
                        window.paint_quad(fill(
                            gpui_bounds(Rect { x, y, ..caret }),
                            accent(palette).alpha(highlight * caret_visibility),
                        ));
                    }
                }
                let move_view = view.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    move_view.update(cx, |this, cx| {
                        if matches!(this.tab_ui.state, DragState::Dragging(_)) {
                            if let Some((x, y)) = (this.tab_ui.hwnd != 0)
                                .then(windows_tab_drag::cursor)
                                .flatten()
                            {
                                this.update_tab_pointer(x, y, window, cx);
                            } else {
                                let (x, y) =
                                    (f32::from(event.position.x), f32::from(event.position.y));
                                if let DragState::Dragging(d) = &mut this.tab_ui.state {
                                    d.copy = event.modifiers.control;
                                    let previous = match d.destination {
                                        Destination::Local(p) => Some(p),
                                        _ => None,
                                    };
                                    d.destination = this
                                        .tab_ui
                                        .geometry
                                        .borrow()
                                        .local_target(
                                            x,
                                            y,
                                            previous,
                                            (d.source.from, d.source.tab),
                                            d.copy,
                                        )
                                        .map(Destination::Local)
                                        .unwrap_or_default();
                                }
                                cx.notify();
                            }
                            cx.stop_propagation();
                        }
                    });
                });
                let up_view = view.clone();
                window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture && event.button == MouseButton::Left {
                        up_view.update(cx, |this, cx| {
                            if matches!(this.tab_ui.state, DragState::Dragging(_)) {
                                this.release_tab_drag(window, cx);
                                cx.stop_propagation();
                            }
                        });
                    }
                });
            },
        )
        .absolute()
        .size_full()
        .into_any_element()
    }
    pub(super) fn tab_strip_contents(
        &self,
        id: PanelId,
        fill: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let scroll = self
            .tab_ui
            .strips
            .borrow_mut()
            .entry(id)
            .or_default()
            .clone();
        div()
            .relative()
            .when(fill, |element| element.flex_1())
            .min_w(px(0.0))
            .h_full()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .h_full()
                    .children(self.tab_els(id, cx))
                    .drift_overflow_x(false)
                    .with_scroll_handle(scroll)
                    .id(SharedString::from(format!("p{id}-tabs-scroll"))),
            )
            .child(self.tab_geometry_tracker(id, "strip", None))
            .into_any_element()
    }
    pub(super) fn panel_tab_strip(&mut self, id: PanelId, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id(SharedString::from(format!("p{id}-tab-strip")))
            .relative()
            .flex()
            .flex_row()
            .h(px(32.0))
            .flex_shrink_0()
            .min_w(px(0.0))
            .bg(bg_ground(self.palette))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.stop_propagation()),
            )
            .child(self.tab_strip_contents(id, true, cx))
            .child(
                div()
                    .id(SharedString::from(format!("p{id}-new-tab")))
                    .w(px(28.0))
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .child("+")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if !this.tabs_busy() {
                            this.active = id;
                            this.panel_new_tab(id, window, cx);
                        }
                    })),
            )
            .test_support()
            .into_any_element()
    }

    /// A stacked split adds a local strip only below its first child. A split
    /// to the right keeps both children's topmost tabs in the title bar.
    pub(super) fn panel_tabs_in_titlebar(&self, id: PanelId) -> bool {
        fn contains_top(node: &PanelNode, id: PanelId) -> bool {
            match node {
                PanelNode::Leaf(panel) => *panel == id,
                PanelNode::Split {
                    dir: SplitDir::Stacked,
                    first,
                    ..
                } => contains_top(first, id),
                PanelNode::Split { first, second, .. } => {
                    contains_top(first, id) || contains_top(second, id)
                }
            }
        }
        contains_top(&self.tree, id)
    }

    pub(super) fn titlebar_tabs_for_node(
        &mut self,
        node: &PanelNode,
        width: f32,
        controls_width: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match node {
            PanelNode::Leaf(id) => div()
                .w(px((width - controls_width).max(0.0)))
                .flex_shrink_0()
                .min_w(px(0.0))
                .h_full()
                .flex()
                .child(self.title_bar_tabs_el(*id, cx))
                .into_any_element(),
            PanelNode::Split {
                dir: SplitDir::Stacked,
                first,
                ..
            } => self.titlebar_tabs_for_node(first, width, controls_width, cx),
            PanelNode::Split {
                ratio,
                first,
                second,
                ..
            } => {
                let available = (width - SPLIT_DIVIDER_SIZE).max(0.0);
                let first_width = available * ratio;
                div()
                    .flex()
                    .flex_row()
                    .h_full()
                    .min_w(px(0.0))
                    .child(self.titlebar_tabs_for_node(first, first_width, 0.0, cx))
                    .child(div().w(px(SPLIT_DIVIDER_SIZE)).h_full().flex_shrink_0())
                    .child(self.titlebar_tabs_for_node(
                        second,
                        available - first_width,
                        controls_width,
                        cx,
                    ))
                    .into_any_element()
            }
        }
    }
}

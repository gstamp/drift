use super::*;
use crate::fs::NetworkScan;
use crate::state::locations::NetworkShareScanResult;

/// What asked for a network browse. The choice of scan lives in
/// [`network_scan_plan`], so it can be unit-tested without a window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum NetworkScanTrigger {
    /// Launch, a share just remembered, or the re-run after a result missed one.
    Automatic,
    /// The user pressed Refresh.
    Refresh,
    /// A panel is showing This PC. Polled every tick, so it starts the full
    /// browse once the fast one (if any) has finished.
    ThisPcShown,
}

/// What a trigger asks the network share state to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct NetworkScanPlan {
    /// Clear `network_full_scan_started`, so the full walk runs again.
    pub(super) forget_full_scan: bool,
    /// The browse to start now, or `None` when nothing should start.
    pub(super) start: Option<NetworkScan>,
}

/// Decide what a trigger does, given the browse in flight (if any). Only This
/// PC (and Refresh on it) reaches `RESOURCE_GLOBALNET`. While a browse is in
/// flight nothing starts, so a tick that polls this every 150 ms does no work.
pub(super) fn network_scan_plan(
    trigger: NetworkScanTrigger,
    this_pc_visible: bool,
    full_scan_started: bool,
    in_flight: Option<NetworkScan>,
) -> NetworkScanPlan {
    // Refresh on This PC asks for the full walk again, unless that walk is the
    // one in flight. A fast walk in flight is left to finish first. The next
    // This PC poll then starts the full walk.
    let forget_full_scan = trigger == NetworkScanTrigger::Refresh
        && this_pc_visible
        && in_flight != Some(NetworkScan::Full);
    if in_flight.is_some() {
        return NetworkScanPlan {
            forget_full_scan,
            start: None,
        };
    }
    let full_scan_started = full_scan_started && !forget_full_scan;
    let start = match trigger {
        NetworkScanTrigger::Automatic => Some(NetworkScan::Fast),
        NetworkScanTrigger::Refresh => Some(if this_pc_visible {
            NetworkScan::Full
        } else {
            NetworkScan::Fast
        }),
        NetworkScanTrigger::ThisPcShown => {
            (this_pc_visible && !full_scan_started).then_some(NetworkScan::Full)
        }
    };
    NetworkScanPlan {
        forget_full_scan,
        start,
    }
}

impl Drift {
    pub(super) fn start_network_share_discovery(&mut self) {
        self.request_network_shares(NetworkScanTrigger::Automatic);
    }

    pub(super) fn request_network_shares(&mut self, trigger: NetworkScanTrigger) {
        let this_pc_visible = self.this_pc_visible();
        let in_flight = self
            .locations
            .network_share_rx
            .as_ref()
            .map(|(scan, _)| *scan);
        let plan = network_scan_plan(
            trigger,
            this_pc_visible,
            self.locations.network_full_scan_started,
            in_flight,
        );
        if plan.forget_full_scan {
            self.locations.network_full_scan_started = false;
        }
        if let Some(scan) = plan.start {
            self.start_network_share_scan(scan, false);
        }
    }

    fn this_pc_visible(&self) -> bool {
        self.panels.values().any(|panel| panel.current == "This PC")
    }

    pub(super) fn start_network_share_scan(&mut self, scan: NetworkScan, retried: bool) {
        // Test windows skip the network browse. `NetServerEnum` can block in
        // the kernel for minutes, and a process cannot finish exiting while that
        // I/O is pending, so the test binary stayed alive long after its result
        // (one stuck browse thread per test window).
        if cfg!(test) {
            return;
        }
        // Check for a browse in flight before spawning anything, so a poll that
        // starts nothing spawns no thread.
        if self.locations.network_share_rx.is_some() {
            return;
        }
        if self.locations.mapped_drive_rx.is_none() {
            let (tx, rx) = mpsc::channel();
            let started = thread::Builder::new()
                .name("drift-mapped-drives".into())
                .spawn(move || {
                    let _ = tx.send(fs::mapped_drive_inventory());
                });
            if started.is_ok() {
                self.locations.mapped_drive_rx = Some(rx);
            }
        }
        let (tx, rx) = mpsc::channel();
        let remembered = self.settings.known_network_shares.clone();
        let started = thread::Builder::new()
            .name("drift-network-shares".into())
            .spawn(move || {
                let inventory = fs::network_inventory(&remembered, scan);
                let _ = tx.send(NetworkShareScanResult {
                    scan,
                    retried,
                    inventory,
                });
            });
        if started.is_ok() {
            self.locations.network_share_rx = Some((scan, rx));
            if scan == NetworkScan::Full {
                self.locations.network_full_scan_started = true;
            }
        }
    }

    pub(super) fn this_pc_entries(&self) -> Vec<FileEntry> {
        let mut entries = self.drive_entries();
        entries.extend(
            self.locations
                .portable_device_worker
                .devices()
                .iter()
                .map(portable_devices::PortableDevice::file_entry),
        );
        entries.extend(self.locations.network_shares.iter().cloned());
        entries
    }

    pub(super) fn apply_launch_request(
        &mut self,
        request: &launch::LaunchRequest,
        cx: &mut Context<Self>,
    ) {
        if request.paths.is_empty() {
            if request.shell_open {
                self.panel_navigate(self.active, "This PC", cx);
            }
            return;
        }

        for (index, requested_path) in request.paths.iter().enumerate() {
            // Launchers and `%TEMP%`-style variables can hand us 8.3 short
            // paths; expand them so breadcrumbs and titles show full names.
            let requested = fs::long_path_for(requested_path);
            let is_file = requested.is_file();
            let path = if is_file {
                requested.parent().unwrap_or(&requested).to_path_buf()
            } else {
                requested.clone()
            };
            let open_in_new_tab = match request.target {
                launch::LaunchTarget::NewTab => true,
                launch::LaunchTarget::Current | launch::LaunchTarget::NewWindow => index > 0,
            };
            if open_in_new_tab {
                self.panel_new_tab_for_launch(self.active, cx);
            }
            self.panel_navigate_path(self.active, &path, cx);
            if is_file {
                self.select_path_in_panel(self.active, &requested, cx);
            }
        }
    }

    pub(super) fn apply_new_window_request(
        &mut self,
        request: &launch::LaunchRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.prepare_new_window(request.initial_tab.clone(), window, cx);
        if request.tab_transfer_window {
            self.mark_tab_transfer_window(window, request.tab_window_bounds);
            return;
        }
        if request.initial_tab.is_some() && request.paths.is_empty() && !request.shell_open {
            return;
        }
        self.apply_launch_request(request, cx);
    }

    pub(super) fn prepare_new_window(
        &mut self,
        initial_tab: Option<config::ClosedTab>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = self.active;
        self.tree = PanelNode::Leaf(id);
        self.panels.retain(|panel_id, _| *panel_id == id);
        self.session.active_saved_layout = None;
        self.session.persist_session_layout = false;
        self.session.pending_tab_restores.clear();
        self.session.pending_listing_refresh_states.clear();
        self.overlays
            .close_if_matches(|o| matches!(o, Overlay::FolderViewMenu(_)));
        self.overlays
            .close_if_matches(|o| matches!(o, Overlay::ClosedTabHistory(_)));
        self.set_details_columns_menu(None);

        let start = initial_tab
            .as_ref()
            .map_or_else(|| "This PC".to_string(), |snapshot| snapshot.path.clone());
        if let Some(panel) = self.panels.get_mut(&id) {
            panel.tabs = Tabs::restore(vec![start], vec![initial_tab], &mut self.tab_ids);
            panel.active_tab = 0;
        }
        self.load_panel_tab(id, 0, window, cx);
    }

    pub(super) fn apply_persisted_shell_integrations(&mut self) {
        // Applying writes this exe's path into the user's Win+E, folder and
        // Run registrations. A development build would point them at
        // target\debug\drift.exe, which is killed and rebuilt often, so
        // Win+E then opens nothing. Development builds change these only
        // when toggled in Settings.
        if cfg!(debug_assertions) {
            return;
        }
        self.chrome.status_message = shell_integration::apply_all(&self.settings.windows_shell)
            .err()
            .map(|error| error.to_string());
    }

    pub(super) fn recover_startup_targets(&mut self) -> bool {
        let targets: Vec<_> = self
            .session
            .startup_recovery_targets
            .iter()
            .map(|(panel_id, path)| (*panel_id, path.clone()))
            .collect();
        let mut changed = false;
        for (panel_id, path) in targets {
            let still_open = self
                .panels
                .get(&panel_id)
                .and_then(|panel| panel.current_path.as_ref())
                .is_some_and(|current| current == &path);
            if !still_open {
                self.session.startup_recovery_targets.remove(&panel_id);
                continue;
            }
            if let Some(error) = self.backend.read_dir_error(&path) {
                self.session.startup_recovery_targets.remove(&panel_id);
                self.navigate_panel(panel_id, "Primary Disk (C:)");
                self.settings.startup_mode = crate::config::StartupMode::LastSession;
                self.settings.active_saved_layout = None;
                self.session.active_saved_layout = None;
                self.save_settings();
                self.save_layout();
                self.chrome.status_message = Some(format!(
                    "Startup folder could not be opened: {error}. Opened Primary Disk (C:) instead."
                ));
                changed = true;
            } else if self
                .backend
                .cached_directory(&path, self.listing_options())
                .is_some()
            {
                self.session.startup_recovery_targets.remove(&panel_id);
            }
        }
        changed
    }

    pub(super) fn process_launch_requests(&mut self, cx: &mut Context<Self>) -> bool {
        let mut requests = Vec::new();
        if let Some(receiver) = &self.launch_rx {
            while let Ok(request) = receiver.try_recv() {
                requests.push(request);
            }
        }
        let received = !requests.is_empty();
        for request in requests {
            self.apply_launch_request(&request, cx);
        }
        received
    }
}

#[cfg(test)]
mod network_scan_tests {
    use super::{network_scan_plan, NetworkScanPlan, NetworkScanTrigger};
    use crate::fs::NetworkScan;

    fn plan(
        trigger: NetworkScanTrigger,
        this_pc_visible: bool,
        full_scan_started: bool,
        in_flight: Option<NetworkScan>,
    ) -> NetworkScanPlan {
        network_scan_plan(trigger, this_pc_visible, full_scan_started, in_flight)
    }

    #[test]
    fn startup_and_automatic_triggers_request_the_fast_scan() {
        // Launch can restore This PC, and the fast scan must still run first.
        for this_pc_visible in [false, true] {
            assert_eq!(
                plan(NetworkScanTrigger::Automatic, this_pc_visible, false, None),
                NetworkScanPlan {
                    forget_full_scan: false,
                    start: Some(NetworkScan::Fast),
                }
            );
        }
    }

    #[test]
    fn opening_this_pc_requests_the_full_scan_once_per_session() {
        assert_eq!(
            plan(NetworkScanTrigger::ThisPcShown, true, false, None).start,
            Some(NetworkScan::Full)
        );
        assert_eq!(
            plan(NetworkScanTrigger::ThisPcShown, true, true, None).start,
            None
        );
        assert_eq!(
            plan(NetworkScanTrigger::ThisPcShown, false, false, None).start,
            None
        );
    }

    #[test]
    fn refresh_requests_the_full_scan_only_on_this_pc() {
        assert_eq!(
            plan(NetworkScanTrigger::Refresh, true, true, None),
            NetworkScanPlan {
                forget_full_scan: true,
                start: Some(NetworkScan::Full),
            }
        );
        assert_eq!(
            plan(NetworkScanTrigger::Refresh, false, true, None),
            NetworkScanPlan {
                forget_full_scan: false,
                start: Some(NetworkScan::Fast),
            }
        );
    }

    #[test]
    fn nothing_starts_while_a_browse_is_in_flight() {
        // This is what the 150 ms tick sees during a slow browse with This PC
        // open. Starting nothing here is what keeps that tick free.
        for in_flight in [NetworkScan::Fast, NetworkScan::Full] {
            for trigger in [
                NetworkScanTrigger::Automatic,
                NetworkScanTrigger::Refresh,
                NetworkScanTrigger::ThisPcShown,
            ] {
                for full_scan_started in [false, true] {
                    assert_eq!(
                        plan(trigger, true, full_scan_started, Some(in_flight)).start,
                        None,
                        "{trigger:?} while {in_flight:?} is in flight"
                    );
                }
            }
        }
    }

    #[test]
    fn refresh_during_a_full_walk_does_not_queue_another() {
        // The full walk is in flight, so Refresh forgets nothing and the walk
        // that finishes is the only one this session.
        let during = plan(
            NetworkScanTrigger::Refresh,
            true,
            true,
            Some(NetworkScan::Full),
        );
        assert_eq!(
            during,
            NetworkScanPlan {
                forget_full_scan: false,
                start: None,
            }
        );
        // After it finishes, This PC polls find the full scan already started.
        assert_eq!(
            plan(NetworkScanTrigger::ThisPcShown, true, true, None).start,
            None
        );
    }

    #[test]
    fn refresh_during_a_fast_walk_leaves_the_full_walk_for_the_next_poll() {
        // Refresh forgets the old full walk, starts nothing, and the This PC
        // poll after the fast walk finishes starts the full walk.
        let during = plan(
            NetworkScanTrigger::Refresh,
            true,
            true,
            Some(NetworkScan::Fast),
        );
        assert_eq!(
            during,
            NetworkScanPlan {
                forget_full_scan: true,
                start: None,
            }
        );
        assert_eq!(
            plan(NetworkScanTrigger::ThisPcShown, true, false, None).start,
            Some(NetworkScan::Full)
        );
    }
}

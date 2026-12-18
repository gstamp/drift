use super::operation_lifecycle::{
    self as lifecycle, first_parent, Placement, PreparedJob, TransferRequest, TransferTarget,
};
use super::{
    adjacent_panel, confirm_destructive_action, confirm_permanent_delete, drag_cue, file_history,
    file_operations, fs, operation_jobs, operation_recovery, ClipboardEntry, ClipboardItem, Drift,
    ExternalPaths, PanelId,
};
use crate::overlay::Overlay;
use gpui_kit::Context;
use std::path::{Path, PathBuf};
use std::thread;

impl Drift {
    pub(super) fn begin_file_operation(&mut self) {
        self.operations_hub.pending = true;
        self.operations_hub.details = None;
        self.close_overlay_if(Overlay::OperationDetails);
    }

    /// Mark exclusive work finished and start whatever was waiting for it.
    /// Every completion path ends here, so the queue never stalls.
    pub(super) fn end_file_operation(&mut self) {
        self.operations_hub.pending = false;
        self.start_next_job();
    }

    /// Submit a job whose card belongs with `folder`, described as
    /// "{preposition} {folder}" (for example "to Backup").
    pub(super) fn submit_job_at(
        &mut self,
        title: String,
        preposition: &str,
        folder: Option<&Path>,
        key: u64,
        sources: (&[PathBuf], bool),
        work: impl FnOnce() -> file_operations::Completion + Send + 'static,
    ) -> bool {
        let detail = folder
            .map(|folder| {
                format!(
                    "{preposition} {}",
                    self.path_short_label(&folder.to_string_lossy())
                )
            })
            .unwrap_or_default();
        let panel = self.job_panel(folder);
        self.submit_job(title, detail, panel, Some(key), sources, work)
    }

    /// Run `work` as a background job, or queue it behind the operation that
    /// is already running. `panel` is where its progress card appears.
    /// Returns false when the same work is already waiting or running.
    pub(super) fn submit_job(
        &mut self,
        title: String,
        detail: String,
        panel: Option<PanelId>,
        key: Option<u64>,
        (sources, takes_sources): (&[PathBuf], bool),
        work: impl FnOnce() -> file_operations::Completion + Send + 'static,
    ) -> bool {
        let now = self.clock.now();
        let busy = self.operations_hub.pending;
        let queued_title = title.clone();
        let owner = if self.operations_hub.own_shell_prompts {
            self.chrome.window_handle
        } else {
            0
        };
        let submitted = self.operations_hub.jobs.submit(
            operation_jobs::JobSpec {
                title,
                detail,
                panel,
                key,
                sources: sources.to_vec(),
                takes_sources,
            },
            owner,
            Box::new(work),
            busy,
            now,
        );
        let (id, run) = match submitted {
            Ok(accepted) => accepted,
            Err(operation_jobs::Refusal::Repeat) => {
                self.chrome.status_message = Some(format!("{queued_title} is already under way"));
                return false;
            }
            Err(operation_jobs::Refusal::SourcesInUse) => {
                self.chrome.status_message = Some(
                    "Some of these items are being moved or deleted. Try again when that finishes"
                        .into(),
                );
                return false;
            }
        };
        match run {
            Some(work) => {
                // Earlier results stay until the user moves on.
                self.chrome.status_message = Some(format!("{queued_title}…"));
                self.spawn_job(id, work);
            }
            None => {
                let waiting = self.operations_hub.jobs.queued_count();
                self.chrome.status_message = Some(format!(
                    "{queued_title} will start when {}",
                    if waiting > 1 {
                        "the earlier operations finish"
                    } else {
                        "the current operation finishes"
                    }
                ));
            }
        }
        true
    }

    /// Run a job's work on a worker thread. The caller marks the app busy.
    fn spawn_job(&mut self, id: u64, work: operation_jobs::Work) {
        let Some(job) = self.operations_hub.jobs.job(id) else {
            return;
        };
        let progress = job.progress.clone();
        let title = job.spec.title.clone();
        self.operations_hub.pending = true;
        let tx = self.operations_hub.tx.clone();
        let clock = self.clock.clone();
        thread::spawn(move || {
            // A panic must still produce a completion, or the job never
            // finishes and every queued job waits behind it forever.
            let completion = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                operation_jobs::run_with(progress.clone(), work)
            }))
            .unwrap_or_else(|_| {
                file_operations::Completion::error(format!("{title} stopped unexpectedly"))
            });
            progress.clear_cancellable();
            progress.mark_finished(clock.now());
            let _ = tx.send(completion);
        });
    }

    /// Start the next queued job once nothing else is running. The previous
    /// job's status message and results stay until the user moves on.
    pub(super) fn start_next_job(&mut self) {
        if self.operations_hub.pending {
            return;
        }
        if let Some((id, work)) = self.operations_hub.jobs.start_next(self.clock.now()) {
            self.spawn_job(id, work);
        }
    }

    /// The panel that should show a job's card: one already showing the
    /// destination folder, otherwise the active panel.
    pub(super) fn job_panel(&self, folder: Option<&Path>) -> Option<PanelId> {
        let mut leaves = Vec::new();
        self.tree.leaf_ids(&mut leaves);
        let showing = folder.and_then(|folder| {
            leaves.iter().copied().find(|id| {
                self.panels
                    .get(id)
                    .and_then(|panel| panel.current_path.as_deref())
                    .is_some_and(|path| crate::cloud_sync::path_equal(path, folder))
            })
        });
        showing.or_else(|| leaves.contains(&self.active).then_some(self.active))
    }

    /// Answer a paused Move's name-clash question from its card. The move
    /// waits in the queue again once every clash has an answer.
    pub(super) fn answer_conflict(&mut self, id: u64, choice: fs::ConflictChoice) {
        if self
            .operations_hub
            .jobs
            .answer(id, choice, self.clock.now())
        {
            if let Some(job) = self.operations_hub.jobs.job(id) {
                self.chrome.status_message = Some(format!("{}…", job.spec.title));
            }
            self.start_next_job();
        }
    }

    pub(super) fn cancel_job(&mut self, id: u64) {
        if self.operations_hub.jobs.cancel(id, self.clock.now()) {
            if let Some(job) = self.operations_hub.jobs.job(id) {
                self.chrome.status_message = Some(match job.state {
                    operation_jobs::JobState::Running => format!("Canceling {}…", job.spec.title),
                    _ => format!("Canceled {}", job.spec.title),
                });
            }
        }
    }

    /// Open the results report for a finished job.
    pub(super) fn show_job_results(&mut self, id: u64) {
        if let Some(details) = self
            .operations_hub
            .jobs
            .job(id)
            .and_then(|job| job.details.clone())
        {
            self.operations_hub.jobs.acknowledge(id);
            self.close_overlay_if(Overlay::OperationList);
            self.operations_hub.details = Some(details);
            self.operations_hub.details_job = Some(id);
            self.open_overlay(Overlay::OperationDetails);
        }
    }

    /// Queue the unfinished part of a job again. The retry is used up only
    /// once it is queued, so it is offered once and never lost.
    pub(super) fn retry_job(&mut self, id: u64) {
        let retry = self
            .operations_hub
            .jobs
            .job(id)
            .and_then(|job| job.details.as_ref()?.retry.clone());
        if retry.is_some_and(|retry| self.retry_transfer(retry)) {
            self.operations_hub.jobs.take_retry(id);
            if self.operations_hub.details_job == Some(id) {
                if let Some(details) = self.operations_hub.details.as_mut() {
                    details.retry = None;
                }
            }
        }
    }

    /// Retry from the results dialog, which then closes. The dialog's own
    /// copy is the fallback once its job has left the Operations list.
    pub(super) fn retry_file_operation(&mut self, cx: &mut Context<Self>) {
        self.close_overlay_if(Overlay::OperationDetails);
        match self
            .operations_hub
            .details_job
            .filter(|id| self.operations_hub.jobs.job(*id).is_some())
        {
            Some(id) => self.retry_job(id),
            None => {
                let retry = self
                    .operations_hub
                    .details
                    .as_ref()
                    .and_then(|details| details.retry.clone());
                if retry.is_some_and(|retry| self.retry_transfer(retry)) {
                    if let Some(details) = self.operations_hub.details.as_mut() {
                        details.retry = None;
                    }
                }
            }
        }
        cx.notify();
    }

    fn retry_transfer(&mut self, retry: operation_recovery::TransferRetry) -> bool {
        if self.retry_portable_transfer(&retry) {
            return true;
        }
        self.queue_transfer_to(
            retry.paths,
            retry.destination,
            retry.mode,
            retry.pending_generation,
        )
    }

    pub(super) fn queue_transfer(
        &mut self,
        paths: Vec<PathBuf>,
        destination: PathBuf,
        mode: fs::TransferMode,
        pending_transfer_generation: Option<u64>,
    ) {
        self.queue_transfer_to(
            paths,
            operation_recovery::TransferDestination::Folder(destination),
            mode,
            pending_transfer_generation,
        );
    }

    /// Returns false when nothing was queued.
    pub(super) fn queue_transfer_to(
        &mut self,
        paths: Vec<PathBuf>,
        destination: operation_recovery::TransferDestination,
        mode: fs::TransferMode,
        pending_transfer_generation: Option<u64>,
    ) -> bool {
        if paths.is_empty() {
            return false;
        }
        let target = match destination {
            operation_recovery::TransferDestination::Folder(folder) => {
                TransferTarget::Folder(folder)
            }
            operation_recovery::TransferDestination::SourceParents => TransferTarget::SourceParents,
            operation_recovery::TransferDestination::Portable(folder) => {
                self.queue_pc_to_device(paths, folder, mode);
                return true;
            }
        };
        let completed_move_clipboard = (mode == fs::TransferMode::Move)
            .then(|| {
                self.operations_hub
                    .pending_transfer
                    .as_ref()
                    .and_then(|pending| {
                        (Some(pending.generation) == pending_transfer_generation)
                            .then(|| (pending.clipboard_paths.clone(), pending.clipboard_sequence))
                    })
            })
            .flatten();
        self.submit_transfer(TransferRequest {
            paths,
            target,
            mode,
            pending_generation: pending_transfer_generation,
            completed_move_clipboard,
            validate_drop: false,
        })
    }

    /// Queue a transfer request, with its card placed by the request's target.
    fn submit_transfer(&mut self, request: TransferRequest) -> bool {
        self.submit_prepared(request.prepare())
    }

    /// Queue a prepared job. Its placement chooses the card's panel and wording.
    pub(super) fn submit_prepared(&mut self, job: PreparedJob) -> bool {
        let PreparedJob {
            title,
            key,
            sources,
            takes_sources,
            placement,
            work,
        } = job;
        let (detail, panel) = match &placement {
            Placement::To(folder) => self.placed_at("to", folder),
            Placement::In(folder) => self.placed_at("in", folder),
            Placement::From(folder) => self.placed_at("from", folder),
            Placement::BesideSources => (
                "beside the originals".into(),
                self.job_panel(first_parent(&sources)),
            ),
            Placement::Detail(text) => (text.clone(), self.job_panel(None)),
        };
        self.submit_job(title, detail, panel, key, (&sources, takes_sources), work)
    }

    /// The card's detail and panel for work done in or with one folder.
    fn placed_at(&self, preposition: &str, folder: &Path) -> (String, Option<PanelId>) {
        (
            format!(
                "{preposition} {}",
                self.path_short_label(&folder.to_string_lossy())
            ),
            self.job_panel(Some(folder)),
        )
    }

    /// Extract the selected zip files beside themselves.
    pub(super) fn extract_selected_archives(&mut self, into_folder: bool, cx: &mut Context<Self>) {
        let archives: Vec<PathBuf> = self
            .panel_selected_rows(self.active)
            .into_iter()
            .filter(|(path, is_folder)| {
                !is_folder
                    && path.file_name().is_some_and(|name| {
                        crate::archives::is_archive_name(&name.to_string_lossy())
                    })
            })
            .map(|(path, _)| path)
            .collect();
        match lifecycle::prepare_extract(archives, into_folder) {
            Ok(job) => {
                self.submit_prepared(job);
            }
            Err(message) => self.chrome.status_message = Some(message.into()),
        }
        cx.notify();
    }

    /// Compress the selection into a new zip beside it.
    pub(super) fn compress_selected(&mut self, cx: &mut Context<Self>) {
        let paths: Vec<PathBuf> = self
            .panel_selected_rows(self.active)
            .into_iter()
            .map(|(path, _)| path)
            .collect();
        match lifecycle::prepare_compress(paths) {
            Ok(job) => {
                self.submit_prepared(job);
            }
            Err(message) => self.chrome.status_message = Some(message.into()),
        }
        cx.notify();
    }

    pub(super) fn queue_drag_transfer(
        &mut self,
        paths: Vec<PathBuf>,
        destination: PathBuf,
        mode: fs::TransferMode,
    ) {
        if paths.is_empty() {
            return;
        }
        self.submit_transfer(TransferRequest {
            paths,
            target: TransferTarget::Folder(destination),
            mode,
            pending_generation: None,
            completed_move_clipboard: None,
            validate_drop: true,
        });
    }

    /// Record (or clear) the file drag over panel `id`, for its drop hint.
    pub(super) fn track_drag_cue(
        &mut self,
        id: PanelId,
        inside: bool,
        items: usize,
        default: fs::TransferMode,
        cx: &mut Context<Self>,
    ) {
        if inside {
            let cue = drag_cue::DragCue {
                panel: id,
                items,
                default,
            };
            if self.gestures.drag_cue.as_ref() != Some(&cue) {
                self.gestures.drag_cue = Some(cue);
                cx.notify();
            }
        } else if self
            .gestures
            .drag_cue
            .as_ref()
            .is_some_and(|cue| cue.panel == id)
        {
            self.gestures.drag_cue = None;
            cx.notify();
        }
    }

    /// The status-bar drop hint for panel `id` while a file drag is over it.
    pub(super) fn panel_drag_hint(
        &self,
        id: PanelId,
        modifiers: gpui_kit::Modifiers,
    ) -> Option<String> {
        if let Some(hint) = self.right_drag_hint(id) {
            return Some(hint);
        }
        self.gestures
            .drag_cue
            .as_ref()
            .filter(|cue| cue.panel == id)
            .map(|cue| {
                let effect = if cue.default == fs::TransferMode::Copy {
                    // Applies the right-button rule for drags from other apps.
                    crate::drag_cue::drag_effect(modifiers, cue.default)
                } else {
                    cue.effect(modifiers)
                };
                effect.status_hint(cue.items)
            })
    }

    /// A file drop on a folder: copy, move or create shortcuts, as the drop's
    /// modifiers chose (see `drag_cue`).
    pub(super) fn queue_drag_drop(
        &mut self,
        paths: Vec<PathBuf>,
        destination: PathBuf,
        effect: drag_cue::DropEffect,
    ) {
        let portable = crate::portable_ui::take_dropped();
        if self.drop_portable_items(portable, &destination, effect) {
            return;
        }
        match effect {
            drag_cue::DropEffect::Choose => self.ask_drop_effect(paths, destination),
            drag_cue::DropEffect::Shortcut => self.queue_drag_shortcuts(paths, destination),
            drag_cue::DropEffect::Copy => {
                self.queue_drag_transfer(paths, destination, fs::TransferMode::Copy)
            }
            drag_cue::DropEffect::Move => {
                self.queue_drag_transfer(paths, destination, fs::TransferMode::Move)
            }
        }
    }

    fn queue_drag_shortcuts(&mut self, paths: Vec<PathBuf>, destination: PathBuf) {
        if let Some(job) = lifecycle::prepare_shortcuts(paths, destination) {
            self.submit_prepared(job);
        }
    }

    pub(super) fn transfer_selected_to_neighbor_panel(
        &mut self,
        direction: isize,
        mode: fs::TransferMode,
    ) {
        if self
            .panels
            .get(&self.active)
            .and_then(|panel| panel.current_path.as_deref())
            .is_some_and(fs::is_recycle_bin_path)
        {
            self.chrome.status_message =
                Some("Recycle Bin items must be restored, not transferred".into());
            return;
        }
        if self
            .panels
            .get(&self.active)
            .is_none_or(|panel| panel.current_path.is_none())
        {
            self.chrome.status_message =
                Some("Open a folder before transferring selected items".into());
            return;
        }
        let Some(destination_panel) =
            adjacent_panel(&self.panel_leaf_ids(), self.active, direction)
        else {
            self.chrome.status_message =
                Some("There is no neighboring panel in that direction".into());
            return;
        };
        let Some(destination) = self
            .panels
            .get(&destination_panel)
            .and_then(|panel| panel.current_path.clone())
        else {
            self.chrome.status_message =
                Some("The neighboring panel is not open to a folder".into());
            return;
        };
        let paths = self
            .panel_selected_rows(self.active)
            .into_iter()
            .map(|(path, _)| path)
            .collect::<Vec<_>>();
        if paths.is_empty() {
            self.chrome.status_message = Some("Select one or more items to transfer".into());
            return;
        }
        self.queue_drag_transfer(paths, destination, mode);
    }

    pub(super) fn drop_paths_on_item(
        &mut self,
        paths: Vec<PathBuf>,
        target: Option<PathBuf>,
        target_is_folder: bool,
        effect: drag_cue::DropEffect,
        cx: &mut Context<Self>,
    ) {
        // Device items carried by this drop are used here or not at all, so
        // they never leak into a later drop.
        let portable = crate::portable_ui::take_dropped();
        let Some(target) = target else {
            return;
        };
        if target_is_folder && self.drop_portable_items(portable, &target, effect) {
            cx.notify();
            return;
        }
        if paths.is_empty() {
            return;
        }
        if target_is_folder {
            self.queue_drag_drop(paths, target, effect);
            cx.notify();
            return;
        }

        let paths: Vec<PathBuf> = paths.into_iter().filter(|path| path != &target).collect();
        if paths.is_empty() {
            return;
        }
        match fs::open_drop_target(&target, &paths) {
            Ok(()) => {
                self.chrome.status_message = Some(format!(
                    "Started {} with {} item(s)",
                    target.file_name().unwrap_or_default().to_string_lossy(),
                    paths.len()
                ));
            }
            Err(error) if fs::supports_drop_target(&target) => {
                self.chrome.status_message = Some(error.to_string());
            }
            Err(_) => {}
        }
        cx.notify();
    }

    pub(super) fn queue_delete(&mut self, paths: Vec<PathBuf>) {
        if let Some(job) = lifecycle::prepare_delete(paths) {
            self.submit_prepared(job);
        }
    }

    /// Undo or redo the newest history entry. History stays refused while
    /// busy: a running job may still record an entry, and undo must apply to
    /// the history the user can see.
    pub(super) fn queue_file_history(&mut self, direction: file_history::HistoryDirection) {
        if self.operations_hub.pending {
            self.chrome.status_message =
                Some("Wait for the current file operation to finish".into());
            return;
        }
        let Some(entry) = self.operations_hub.history.next(direction) else {
            self.chrome.status_message = Some(match direction {
                file_history::HistoryDirection::Undo => "Nothing to undo".into(),
                file_history::HistoryDirection::Redo => "Nothing to redo".into(),
            });
            return;
        };

        self.submit_prepared(lifecycle::prepare_history(
            entry,
            direction,
            self.locations.devices.clone(),
        ));
    }

    pub(super) fn queue_permanent_delete(&mut self, paths: Vec<PathBuf>, owner: usize) {
        if paths.is_empty() {
            return;
        }
        if self.operations_hub.pending {
            self.chrome.status_message =
                Some("Wait for the current file operation to finish".into());
            return;
        }
        self.begin_file_operation();
        self.chrome.status_message = Some("Waiting for permanent-delete confirmation…".into());
        let tx = self.operations_hub.tx.clone();
        thread::spawn(move || {
            // MessageBox pumps messages. Run it outside a borrowed GPUI callback
            // so foreground tasks can continue without re-entering AppCell.
            let complete = if confirm_permanent_delete(
                &operation_recovery::permanent_delete_title(&paths),
                &operation_recovery::permanent_delete_detail(&paths),
                owner,
            ) {
                let report = fs::permanently_delete(&paths);
                let impact = file_operations::impact_for_completed_paths(&report, false);
                file_operations::Completion::from_report(report, "Permanently deleted", impact)
            } else {
                file_operations::Completion::message("Permanent deletion canceled")
            };
            let _ = tx.send(complete);
        });
    }

    pub(super) fn queue_empty_recycle_bin(&mut self, count: u32, owner: usize) {
        if self.operations_hub.pending {
            self.chrome.status_message =
                Some("Wait for the current file operation to finish".into());
            return;
        }
        self.begin_file_operation();
        self.chrome.status_message = Some("Waiting for Empty Recycle Bin confirmation…".into());
        let tx = self.operations_hub.tx.clone();
        thread::spawn(move || {
            let complete = if confirm_destructive_action(
                "Empty the Recycle Bin?",
                &format!("This permanently deletes all {count} item(s) in the Recycle Bin on all drives. This cannot be undone."),
                owner,
            ) {
                file_operations::empty_recycle_bin()
            } else {
                file_operations::Completion::message("Empty Recycle Bin canceled")
            };
            let _ = tx.send(complete);
        });
    }

    pub(super) fn queue_restore(&mut self, ids: Option<Vec<PathBuf>>, cx: &mut Context<Self>) {
        self.submit_prepared(lifecycle::prepare_restore(ids));
        cx.notify();
    }

    pub(super) fn refresh_after_operation(
        &mut self,
        impact: crate::operation_impact::MutationImpact,
    ) {
        match &impact {
            crate::operation_impact::MutationImpact::NoChange => return,
            crate::operation_impact::MutationImpact::Unknown => self.refresh_panel_data(),
            crate::operation_impact::MutationImpact::Known { .. } => {
                self.refresh_affected_panel_data(&impact)
            }
        }
        self.request_git_statuses(true);
        self.save_layout();
    }

    pub(super) fn apply_operation_completion(
        &mut self,
        mut completion: file_operations::Completion,
    ) {
        self.operations_hub.pending = false;
        // A Move that found name clashes changed nothing and waits in its
        // card for an answer, while the next queued job starts.
        if let Some(question) = completion.conflict.take() {
            if self.operations_hub.jobs.ask_running(*question).is_some() {
                self.chrome.status_message = Some(completion.message);
                if !crate::taskbar_progress::is_foreground(self.chrome.window_handle) {
                    crate::taskbar_progress::flash_until_focused(self.chrome.window_handle);
                }
                self.end_file_operation();
                return;
            }
        }
        let server_moves = match completion.history.as_ref() {
            Some(file_operations::HistoryMutation::Record(entry)) => {
                crate::path_remapping::server_path_moves(&entry.items, &entry.applied)
            }
            Some(file_operations::HistoryMutation::Apply(update)) => {
                crate::path_remapping::server_path_moves(&update.entry.items, &update.entry.applied)
            }
            None => Vec::new(),
        };
        self.remap_server_locations(&server_moves);
        // The history issues the entry's ID, so the job row gets it after
        // the entry is recorded.
        let history_id = match completion.history.take() {
            Some(file_operations::HistoryMutation::Record(entry)) => {
                Some(self.operations_hub.history.record(entry))
            }
            Some(file_operations::HistoryMutation::Apply(update)) => {
                self.operations_hub.history.complete(*update);
                None
            }
            None => None,
        };
        let job =
            self.operations_hub
                .jobs
                .finish_running(&completion, history_id, self.clock.now());
        self.chrome.status_message = Some(completion.message);
        // A job's results open from its row or the status bar, not on their
        // own: a background failure must not interrupt the user. Work outside
        // the job list (permanent delete, Empty Recycle Bin) has no row, so
        // its results still open at once. An open dialog keeps its content.
        if job.is_none() {
            self.overlays
                .set(Overlay::OperationDetails, completion.details.is_some());
        }
        if job.is_none() || !self.overlays.is(Overlay::OperationDetails) {
            self.operations_hub.details = completion.details;
            self.operations_hub.details_job = job;
        }
        if let Some(update) = completion.pending_transfer_update {
            if let Some(next) = file_operations::pending_transfer_after_operation(
                self.operations_hub.pending_transfer.as_ref(),
                &update,
            ) {
                self.operations_hub.pending_transfer = next;
            }
        }
        self.refresh_after_operation(completion.mutation_impact);
        if let Some(path) = completion.reveal {
            self.select_new_item(&path);
        }
        self.end_file_operation();
    }

    /// Select a just-created item in the active panel when that panel shows
    /// its folder. A reload still in flight selects it on arrival.
    fn select_new_item(&mut self, path: &Path) {
        let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
            return;
        };
        let active = self.active;
        if self
            .panels
            .get(&active)
            .is_some_and(|panel| panel.current_path.as_deref() == Some(parent))
        {
            self.select_panel_child(active, parent, &name.to_string_lossy(), false);
        }
    }
}

impl Drift {
    pub(super) fn set_file_clipboard(&mut self, mode: fs::TransferMode, cx: &mut Context<Self>) {
        let paths: Vec<PathBuf> = self
            .panel_selected_rows(self.active)
            .into_iter()
            .map(|(path, _)| path)
            .collect();
        if paths.is_empty() {
            self.chrome.status_message = Some("Select one or more files first".to_string());
            cx.notify();
            return;
        }
        if paths.iter().any(|path| crate::archives::is_member(path)) {
            if mode == fs::TransferMode::Move {
                self.chrome.status_message = Some(crate::archives::READ_ONLY_MESSAGE.into());
                cx.notify();
                return;
            }
            // Other apps cannot read inside an archive, so the clipboard gets
            // extracted copies. Extraction runs off the UI thread.
            self.chrome.status_message = Some(format!(
                "Preparing {} item(s) from the archive…",
                paths.len()
            ));
            cx.notify();
            cx.spawn(async move |this, cx| {
                let staged = cx
                    .background_executor()
                    .spawn(async move { crate::archives::stage(&paths) })
                    .await;
                let _ = this.update(cx, |this, cx| match staged {
                    Ok((_, staged)) => {
                        let paths = staged.into_iter().map(|(_, staged)| staged).collect();
                        this.set_file_clipboard_paths(fs::TransferMode::Copy, paths, cx);
                    }
                    Err(error) => {
                        this.chrome.status_message =
                            Some(format!("Could not copy from the archive: {error}"));
                        cx.notify();
                    }
                });
            })
            .detach();
            return;
        }
        self.set_file_clipboard_paths(mode, paths, cx);
    }

    pub(super) fn set_file_clipboard_paths(
        &mut self,
        mode: fs::TransferMode,
        paths: Vec<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        let external = ExternalPaths(paths.iter().cloned().collect());
        cx.write_to_clipboard(ClipboardItem {
            entries: vec![ClipboardEntry::ExternalPaths(external)],
        });
        let clipboard_sequence = match fs::set_file_clipboard_mode(mode, &paths) {
            Ok(sequence) => sequence,
            Err(error) => {
                self.operations_hub.pending_transfer = None;
                self.chrome.status_message =
                    Some(format!("Could not set the file clipboard: {error}"));
                cx.notify();
                return;
            }
        };
        let generation = self.operations_hub.transfer_generation;
        self.operations_hub.transfer_generation =
            self.operations_hub.transfer_generation.wrapping_add(1);
        self.operations_hub.pending_transfer = Some(file_operations::PendingTransfer {
            paths: paths.clone(),
            clipboard_paths: paths.clone(),
            mode,
            generation,
            clipboard_sequence,
        });
        self.chrome.status_message = Some(match mode {
            fs::TransferMode::Copy => format!("Copied {} item(s)", paths.len()),
            fs::TransferMode::Move => format!("Cut {} item(s)", paths.len()),
        });
        cx.notify();
    }

    pub(super) fn is_pending_cut_path(&self, path: &Path) -> bool {
        self.operations_hub
            .pending_transfer
            .as_ref()
            .is_some_and(|pending| {
                pending.mode == fs::TransferMode::Move
                    && pending.paths.iter().any(|pending_path| {
                        pending_path
                            .to_string_lossy()
                            .eq_ignore_ascii_case(&path.to_string_lossy())
                    })
            })
    }

    pub(super) fn cancel_pending_cut(&mut self, cx: &mut Context<Self>) -> bool {
        if self.operations_hub.pending {
            return false;
        }
        let Some(pending) = self
            .operations_hub
            .pending_transfer
            .as_ref()
            .filter(|pending| pending.mode == fs::TransferMode::Move)
            .cloned()
        else {
            return false;
        };

        match fs::set_file_clipboard_mode_if_sequence(
            fs::TransferMode::Copy,
            &pending.clipboard_paths,
            Some(pending.clipboard_sequence),
        ) {
            Ok(_) => {
                self.operations_hub.pending_transfer = None;
                self.chrome.status_message =
                    Some("Cut canceled; paste will copy these items".into());
            }
            Err(error)
                if error.message()
                    == "The file clipboard changed before its transfer mode was set" =>
            {
                self.operations_hub.pending_transfer = None;
                self.chrome.status_message = Some("Cut canceled".into());
            }
            Err(error) => {
                self.chrome.status_message = Some(format!("Could not cancel cut: {error}"));
            }
        }
        cx.notify();
        true
    }

    pub(super) fn duplicate_files(&mut self, cx: &mut Context<Self>) {
        let paths = self
            .panel_selected_rows(self.active)
            .into_iter()
            .map(|(path, _)| path)
            .collect::<Vec<_>>();
        if paths.is_empty() {
            self.chrome.status_message = Some("Select one or more files first".into());
        } else {
            self.queue_transfer_to(
                paths,
                operation_recovery::TransferDestination::SourceParents,
                fs::TransferMode::Copy,
                None,
            );
        }
        cx.notify();
    }

    pub(super) fn paste_files(&mut self, cx: &mut Context<Self>) {
        let Some(destination) = self.panel_directory(self.active) else {
            self.chrome.status_message = Some("Open a folder before pasting files".to_string());
            cx.notify();
            return;
        };
        if self.paste_portable_clipboard_into(destination.clone()) {
            cx.notify();
            return;
        }
        let paths = cx
            .read_from_clipboard()
            .and_then(|item| {
                item.entries.into_iter().find_map(|entry| match entry {
                    ClipboardEntry::ExternalPaths(paths) => Some(paths.paths().to_vec()),
                    _ => None,
                })
            })
            .unwrap_or_default();
        let pending = self.operations_hub.pending_transfer.clone();
        if paths.is_empty() {
            self.operations_hub.pending_transfer = None;
            self.chrome.status_message = Some("The clipboard does not contain files".to_string());
            cx.notify();
            return;
        }
        let (clipboard_mode, clipboard_owned, clipboard_sequence) =
            match fs::file_clipboard_state(&paths) {
                Ok(state) => state,
                Err(error) => {
                    self.operations_hub.pending_transfer = None;
                    self.chrome.status_message = Some(format!(
                        "Could not read the current file clipboard: {error}"
                    ));
                    cx.notify();
                    return;
                }
            };
        let retry_paths = pending.as_ref().and_then(|pending| {
            file_operations::pending_transfer_paths_for_paste(
                pending,
                &paths,
                clipboard_mode,
                clipboard_owned,
                clipboard_sequence,
            )
        });
        let pending_generation = retry_paths
            .as_ref()
            .and_then(|_| pending.as_ref().map(|pending| pending.generation));
        let transfer_paths = if let Some(retry_paths) = retry_paths {
            retry_paths
        } else {
            self.operations_hub.pending_transfer = None;
            paths
        };
        self.queue_transfer(
            transfer_paths,
            destination,
            clipboard_mode,
            pending_generation,
        );
        cx.notify();
    }

    pub(super) fn paste_shortcuts(&mut self, cx: &mut Context<Self>) {
        let Some(destination) = self.panel_directory(self.active) else {
            self.chrome.status_message = Some("Open a folder before pasting shortcuts".into());
            cx.notify();
            return;
        };
        let paths = cx
            .read_from_clipboard()
            .and_then(|item| {
                item.entries.into_iter().find_map(|entry| match entry {
                    ClipboardEntry::ExternalPaths(paths) => Some(paths.paths().to_vec()),
                    _ => None,
                })
            })
            .unwrap_or_default();
        if paths.is_empty() {
            self.chrome.status_message = Some("The clipboard does not contain files".into());
            cx.notify();
            return;
        }
        if let Err(error) = fs::file_clipboard_state(&paths) {
            self.chrome.status_message = Some(format!(
                "Could not read the current file clipboard: {error}"
            ));
            cx.notify();
            return;
        }
        let title = format!(
            "Creating shortcuts to {}",
            operation_jobs::describe_items(&paths, "item")
        );
        let folder = destination.clone();
        let key = operation_jobs::job_key(("shortcuts", &paths, &folder));
        let sources = paths.clone();
        self.submit_job_at(
            title,
            "in",
            Some(&folder),
            key,
            (&sources, false),
            move || file_operations::create_shortcuts(paths, destination),
        );
        cx.notify();
    }
}

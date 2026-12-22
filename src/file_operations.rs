//! File-operation outcomes, retry state, and their user-visible completion policy.
use crate::{file_history, fs, operation_impact::MutationImpact, operation_recovery};
use std::path::{Path, PathBuf};

#[derive(Clone)]
pub(super) struct PendingTransfer {
    /// Paths still waiting to complete, reduced after a partial operation.
    pub(super) paths: Vec<PathBuf>,
    /// The full path list currently owned by the system clipboard.
    pub(super) clipboard_paths: Vec<PathBuf>,
    pub(super) mode: fs::TransferMode,
    pub(super) generation: u64,
    /// Windows clipboard identity captured after Drift stamped its transfer effect.
    pub(super) clipboard_sequence: u32,
}

pub(super) struct PendingTransferUpdate {
    pub(super) generation: u64,
    pub(super) mode: fs::TransferMode,
    pub(super) retry_paths: Vec<PathBuf>,
}

pub(super) enum HistoryMutation {
    Record(file_history::FileHistoryEntry),
    Apply(Box<file_history::FileHistoryUpdate>),
}

/// The counts behind a report's message, so job rows can word a result
/// without parsing the message text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ReportCounts {
    /// Past tense, for example "Copied" or "Moved to Recycle Bin".
    pub(super) verb: String,
    pub(super) completed: usize,
    pub(super) failed: usize,
    /// Items cancelled before they were done.
    pub(super) not_done: usize,
    /// Items left alone on purpose, such as a name clash answered with Skip.
    pub(super) skipped: usize,
    /// Files and folders one by one, contents included, when the work
    /// counted them.
    pub(super) items: Option<fs::ItemTally>,
}

impl ReportCounts {
    fn from_report(report: &fs::OperationReport, verb: &str) -> Self {
        Self {
            verb: verb.to_string(),
            completed: report.completed,
            // A batch-level error counts only when no item failure covers it.
            failed: report
                .failures
                .len()
                .max(usize::from(report.operation_error.is_some())),
            not_done: report.cancelled_items,
            skipped: report.skipped,
            items: report.items,
        }
    }

    pub(super) fn total(&self) -> usize {
        self.completed + self.failed + self.not_done + self.skipped
    }
}

pub(super) struct Completion {
    pub(super) message: String,
    /// Present for completions built from an operation report.
    pub(super) counts: Option<ReportCounts>,
    pub(super) pending_transfer_update: Option<PendingTransferUpdate>,
    pub(super) details: Option<operation_recovery::OperationDetails>,
    pub(super) history: Option<HistoryMutation>,
    pub(super) mutation_impact: MutationImpact,
    /// The work stopped before changing anything to ask about name clashes.
    pub(super) conflict: Option<Box<ConflictQuestion>>,
    /// A single new item to select once its folder reloads.
    pub(super) reveal: Option<PathBuf>,
}

/// A Move that stopped before it began because names already exist in its
/// destination. It resumes once every clash has an answer.
#[derive(Clone)]
pub(super) struct ConflictQuestion {
    /// Clashes still to answer, in source order.
    pub(super) clashes: Vec<fs::NameClash>,
    pub(super) destination: PathBuf,
    /// Answers from earlier rounds, kept when a resumed move finds new clashes.
    resolution: fs::ConflictResolution,
    paths: Vec<PathBuf>,
    completed_move_clipboard: Option<(Vec<PathBuf>, u32)>,
    pending_transfer_generation: Option<u64>,
    /// Work that is not a filesystem move, such as a portable-device copy,
    /// resumes through this instead.
    custom: Option<CustomResume>,
}

/// Re-runs paused work with every answer given so far.
pub(super) type CustomResume =
    std::sync::Arc<dyn Fn(fs::ConflictResolution) -> Completion + Send + Sync>;

impl ConflictQuestion {
    /// A question for work that resumes by calling `resume` with the answers.
    /// `destination` names the folder in the question's wording.
    pub(super) fn custom(
        clashes: Vec<fs::NameClash>,
        destination: PathBuf,
        resume: CustomResume,
    ) -> Self {
        Self {
            paths: clashes.iter().map(|clash| clash.source.clone()).collect(),
            clashes,
            destination,
            resolution: fs::ConflictResolution::new(),
            completed_move_clipboard: None,
            pending_transfer_generation: None,
            custom: Some(resume),
        }
    }

    #[cfg(test)]
    pub(super) fn for_test(clashes: Vec<fs::NameClash>, destination: PathBuf) -> Self {
        Self {
            paths: clashes.iter().map(|clash| clash.source.clone()).collect(),
            clashes,
            destination,
            resolution: fs::ConflictResolution::new(),
            completed_move_clipboard: None,
            pending_transfer_generation: None,
            custom: None,
        }
    }

    /// The work that finishes the move with `answers` added to earlier ones.
    pub(super) fn resume(
        self,
        answers: fs::ConflictResolution,
    ) -> impl FnOnce() -> Completion + Send + 'static {
        let mut resolution = self.resolution;
        resolution.extend(answers);
        let custom = self.custom;
        move || {
            if let Some(resume) = custom {
                return resume(resolution);
            }
            run_transfer_resolved(
                self.paths,
                operation_recovery::TransferDestination::Folder(self.destination),
                fs::TransferMode::Move,
                self.completed_move_clipboard,
                self.pending_transfer_generation,
                Some(resolution),
            )
        }
    }
}

impl Completion {
    pub(super) fn message(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            counts: None,
            pending_transfer_update: None,
            details: None,
            history: None,
            mutation_impact: MutationImpact::NoChange,
            conflict: None,
            reveal: None,
        }
    }

    pub(super) fn error(message: impl Into<String>) -> Self {
        let message = message.into();
        Self {
            details: Some(operation_recovery::OperationDetails {
                summary: message.clone(),
                lines: Vec::new(),
                retry: None,
            }),
            message,
            counts: None,
            pending_transfer_update: None,
            history: None,
            mutation_impact: MutationImpact::Unknown,
            conflict: None,
            reveal: None,
        }
    }

    /// The transfer would not fit, so nothing ran. The card shows the
    /// shortfall, and Retry runs the same transfer once space is freed.
    pub(super) fn space_shortfall(
        message: String,
        retry: operation_recovery::TransferRetry,
    ) -> Self {
        let mut completion = Self::error(message);
        completion.mutation_impact = MutationImpact::NoChange;
        if let Some(details) = completion.details.as_mut() {
            details.retry = Some(retry);
        }
        completion
    }

    pub(super) fn from_report(
        report: fs::OperationReport,
        verb: &str,
        mutation_impact: MutationImpact,
    ) -> Self {
        Self::from_report_with_retry(report, verb, None, mutation_impact)
    }

    fn from_report_with_retry(
        report: fs::OperationReport,
        verb: &str,
        retry: Option<operation_recovery::TransferRetry>,
        mutation_impact: MutationImpact,
    ) -> Self {
        Self {
            message: report.message(verb),
            counts: Some(ReportCounts::from_report(&report, verb)),
            details: operation_recovery::OperationDetails::from_report(&report, verb, retry),
            pending_transfer_update: None,
            history: None,
            mutation_impact,
            conflict: None,
            reveal: None,
        }
    }

    fn append_untracked_history(&mut self, completed: usize, tracked: usize) {
        let untracked = completed.saturating_sub(tracked);
        if untracked > 0 {
            self.message.push_str(&format!(
                "; undo history unavailable for {untracked} item(s)"
            ));
        }
    }
}

/// Run a transfer and turn its report into the complete UI-facing outcome.
/// The filesystem adapter remains in `fs`; this function owns retry, history,
/// and clipboard completion policy for transfer results.
pub(super) fn run_transfer(
    paths: Vec<PathBuf>,
    destination: operation_recovery::TransferDestination,
    mode: fs::TransferMode,
    completed_move_clipboard: Option<(Vec<PathBuf>, u32)>,
    pending_transfer_generation: Option<u64>,
) -> Completion {
    run_transfer_resolved(
        paths,
        destination,
        mode,
        completed_move_clipboard,
        pending_transfer_generation,
        None,
    )
}

/// A Move into a folder first looks for names already taken there. Clashes
/// without an answer in `resolution` stop the work before anything changes
/// and come back as a [`ConflictQuestion`].
fn run_transfer_resolved(
    paths: Vec<PathBuf>,
    destination: operation_recovery::TransferDestination,
    mode: fs::TransferMode,
    completed_move_clipboard: Option<(Vec<PathBuf>, u32)>,
    pending_transfer_generation: Option<u64>,
    resolution: Option<fs::ConflictResolution>,
) -> Completion {
    // Leaving an archive is a copy with free names, so it never clashes.
    let checked_move = match &destination {
        operation_recovery::TransferDestination::Folder(folder)
            if mode == fs::TransferMode::Move
                && !paths.iter().any(|path| crate::archives::is_member(path))
                && !crate::archives::is_location(folder) =>
        {
            Some(folder.clone())
        }
        _ => None,
    };
    let resolution = resolution.unwrap_or_default();
    if let Some(folder) = checked_move.as_ref() {
        let unanswered: Vec<fs::NameClash> = fs::move_name_clashes(&paths, folder)
            .into_iter()
            .filter(|clash| !resolution.contains_key(&clash.source))
            .collect();
        if !unanswered.is_empty() {
            let mut completion = Completion::message(clash_message(&unanswered, folder));
            completion.conflict = Some(Box::new(ConflictQuestion {
                clashes: unanswered,
                destination: folder.clone(),
                resolution,
                paths,
                completed_move_clipboard,
                pending_transfer_generation,
                custom: None,
            }));
            return completion;
        }
    }
    let history_label = match &destination {
        operation_recovery::TransferDestination::Folder(_) => match mode {
            fs::TransferMode::Copy => "Copy",
            fs::TransferMode::Move => "Move",
        },
        operation_recovery::TransferDestination::SourceParents => "Duplicate",
        operation_recovery::TransferDestination::Portable(_) => {
            return Completion::error("Copies to a device run as device jobs");
        }
    };
    if let operation_recovery::TransferDestination::Folder(folder) = &destination {
        if !crate::archives::is_location(folder) {
            if let Some(shortfall) = fs::space_shortfall(&paths, folder, mode) {
                return Completion::space_shortfall(
                    shortfall,
                    operation_recovery::TransferRetry {
                        paths,
                        portable_sources: Vec::new(),
                        destination: destination.clone(),
                        mode,
                        conflict_resolution: None,
                        pending_generation: pending_transfer_generation,
                    },
                );
            }
        }
    }
    let report = match &destination {
        operation_recovery::TransferDestination::Folder(folder) if checked_move.is_some() => {
            fs::move_paths_resolved(&paths, folder, &resolution)
        }
        operation_recovery::TransferDestination::Folder(folder) => {
            fs::transfer_paths(&paths, folder, mode)
        }
        operation_recovery::TransferDestination::SourceParents => fs::duplicate_paths(&paths),
        operation_recovery::TransferDestination::Portable(_) => {
            let mut report = fs::OperationReport::default();
            report
                .failures
                .push("Portable destinations are handled before this transfer.".into());
            report
        }
    };

    let completed = transfer_succeeded(&report);
    if completed {
        if matches!(
            destination,
            operation_recovery::TransferDestination::Folder(_)
        ) {
            fs::cleanup_virtual_drop_sources(&paths);
        }
        if let Some((clipboard_paths, clipboard_sequence)) = completed_move_clipboard.as_ref() {
            fs::clear_owned_file_clipboard(clipboard_paths, *clipboard_sequence);
        }
    }

    let history = file_history::FileHistoryEntry::new(
        history_label,
        file_history::transfer_history_items(&report.completed_items, mode),
        true,
    )
    .map(HistoryMutation::Record);
    let tracked = history.as_ref().map_or(0, |history| match history {
        HistoryMutation::Record(entry) => entry.items.len(),
        HistoryMutation::Apply(_) => 0,
    });
    let pending_transfer_update =
        pending_transfer_generation.map(|generation| PendingTransferUpdate {
            generation,
            mode,
            retry_paths: report.retry_paths.clone(),
        });
    let verb = if mode == fs::TransferMode::Copy {
        "Copied"
    } else {
        "Moved"
    };
    let retry = Some(operation_recovery::TransferRetry {
        paths: report.retry_paths.clone(),
        portable_sources: Vec::new(),
        destination,
        mode,
        conflict_resolution: None,
        pending_generation: pending_transfer_generation,
    });
    let completed_count = report.completed;
    let mutation_impact = transfer_mutation_impact(&report, mode);
    let mut completion = Completion::from_report_with_retry(report, verb, retry, mutation_impact);
    completion.pending_transfer_update = pending_transfer_update;
    completion.append_untracked_history(completed_count, tracked);
    completion.history = history;
    completion
}

/// "3 items already exist in Backup" / "report.pdf already exists in Backup".
pub(super) fn clash_message(clashes: &[fs::NameClash], folder: &Path) -> String {
    let folder = folder
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| folder.display().to_string());
    match clashes {
        [single] => format!(
            "{} already exists in {folder}",
            single
                .source
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default()
        ),
        _ => format!("{} items already exist in {folder}", clashes.len()),
    }
}

fn transfer_succeeded(report: &fs::OperationReport) -> bool {
    report.failures.is_empty()
        && report.operation_error.is_none()
        && report.skipped == 0
        && report.cancelled_items == 0
        && !report.cancelled
        && report.retry_paths.is_empty()
}

pub(super) fn delete_to_recycle_bin(paths: Vec<PathBuf>) -> Completion {
    // The Shell says which Recycle Bin item each path became, so undo needs
    // no listing of the whole bin (two PowerShell runs) around the delete.
    let report = fs::delete_to_recycle_bin(&paths);
    let mutation_impact = impact_for_completed_paths(&report, true);
    let history = file_history::FileHistoryEntry::new(
        "Move to Recycle Bin",
        file_history::recycled_history_items(&report.recycle_ids),
        true,
    )
    .map(HistoryMutation::Record);
    let tracked = history.as_ref().map_or(0, |history| match history {
        HistoryMutation::Record(entry) => entry.items.len(),
        HistoryMutation::Apply(_) => 0,
    });
    let completed = report.completed_paths.len();
    let mut completion = Completion::from_report(report, "Moved to Recycle Bin", mutation_impact);
    completion.append_untracked_history(completed, tracked);
    completion.history = history;
    completion
}

/// Permanently delete paths the user has already confirmed. There is no
/// history entry: nothing can bring them back.
pub(super) fn permanently_delete(paths: Vec<PathBuf>, known_items: Option<u64>) -> Completion {
    let report = fs::permanently_delete_counted(&paths, known_items);
    let impact = impact_for_completed_paths(&report, false);
    Completion::from_report(report, "Permanently deleted", impact)
}

pub(super) fn restore_recycle_bin(ids: Option<Vec<PathBuf>>) -> Completion {
    let ids = match ids {
        Some(ids) => ids,
        None => match fs::read_recycle_bin() {
            Ok(items) => items.into_iter().map(|item| item.id).collect(),
            Err(error) => {
                return Completion::error(format!("Could not list Recycle Bin items: {error}"))
                    .with_mutation_impact(MutationImpact::NoChange);
            }
        },
    };
    let report = fs::restore_recycle_bin_items(&ids);
    let mutation_impact = restore_mutation_impact(&report);
    let history = file_history::FileHistoryEntry::new(
        "Restore from Recycle Bin",
        file_history::restored_history_items(&report.completed_items),
        true,
    )
    .map(HistoryMutation::Record);
    let tracked = history.as_ref().map_or(0, |history| match history {
        HistoryMutation::Record(entry) => entry.items.len(),
        HistoryMutation::Apply(_) => 0,
    });
    let completed = report.completed;
    let mut completion = Completion::from_report(report, "Restored", mutation_impact);
    completion.append_untracked_history(completed, tracked);
    completion.history = history;
    completion
}

pub(super) fn apply_history(
    entry: file_history::FileHistoryEntry,
    direction: file_history::HistoryDirection,
    devices: std::sync::Arc<dyn crate::portable_devices::PortableBackend>,
) -> Completion {
    let update = file_history::apply(&entry, direction, devices.as_ref());
    let verb = match direction {
        file_history::HistoryDirection::Undo => "Undid",
        file_history::HistoryDirection::Redo => "Redid",
    };
    let message = if update.errors.is_empty() {
        format!("{verb} {} item(s) from {}", update.completed, entry.label)
    } else if update.completed == 0 {
        let failed_verb = match direction {
            file_history::HistoryDirection::Undo => "undo",
            file_history::HistoryDirection::Redo => "redo",
        };
        format!(
            "Could not {failed_verb} {}: {}",
            entry.label, update.errors[0]
        )
    } else {
        format!(
            "{verb} {} item(s); {} could not be changed",
            update.completed,
            update.errors.len()
        )
    };
    let details = (!update.errors.is_empty()).then(|| operation_recovery::OperationDetails {
        summary: message.clone(),
        lines: update.errors.clone(),
        retry: None,
    });
    let mutation_impact = update.mutation_impact.clone();
    Completion {
        message,
        counts: None,
        pending_transfer_update: None,
        details,
        history: Some(HistoryMutation::Apply(Box::new(update))),
        mutation_impact,
        conflict: None,
        reveal: None,
    }
}

/// Extract whole archives beside themselves; undo removes what was extracted.
pub(super) fn extract_archives(archives: Vec<PathBuf>, into_folder: bool) -> Completion {
    let report = fs::extract_archives(&archives, into_folder);
    let history = file_history::FileHistoryEntry::new(
        "Extract",
        file_history::transfer_history_items(&report.completed_items, fs::TransferMode::Copy),
        true,
    )
    .map(HistoryMutation::Record);
    let mutation_impact = transfer_mutation_impact(&report, fs::TransferMode::Copy);
    Completion::from_report(report, "Extracted", mutation_impact).with_optional_history(history)
}

/// Compress `sources` into a new zip beside the first of them. Undo sends
/// the archive to the Recycle Bin.
pub(super) fn compress_to_zip(sources: Vec<PathBuf>) -> Completion {
    if crate::archives::refuse_mutation(&sources, &[]).is_some() {
        return Completion::error(crate::archives::READ_ONLY_MESSAGE);
    }
    let Some(target) = crate::zip_create::archive_path_for(&sources) else {
        return Completion::error("Select files or folders to compress");
    };
    let progress = crate::operation_jobs::current();
    if let Some(progress) = &progress {
        progress.begin_batch();
        progress.mark_cancellable();
    }
    let cancelled = || progress.as_ref().is_some_and(|p| p.cancel_requested());
    let report = |done, total| {
        if let Some(progress) = &progress {
            progress.report(done, total);
        }
    };
    let name = target
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    match crate::zip_create::compress(&sources, &target, &cancelled, &report) {
        Ok(outcome) => {
            let plural = if outcome.files == 1 { "" } else { "s" };
            let mut message = format!("Created {name} ({} file{plural})", outcome.files);
            if outcome.skipped_links > 0 {
                message.push_str(&format!(
                    "; left out {} link(s) to other folders",
                    outcome.skipped_links
                ));
            }
            let history = file_history::FileHistoryEntry::new(
                "Compress",
                vec![file_history::FileHistoryItem::Recycle {
                    path: target.clone(),
                    recycle_id: None,
                    forward_to_bin: false,
                }],
                true,
            )
            .map(HistoryMutation::Record);
            let mut completion = Completion::message(message)
                .with_mutation_impact(MutationImpact::from_changed_paths([target.clone()], []))
                .with_optional_history(history);
            completion.reveal = Some(target);
            completion
        }
        Err(crate::zip_create::ZipError::Cancelled) => {
            Completion::message(format!("Cancelled creating {name}"))
        }
        Err(crate::zip_create::ZipError::Failed(error)) => {
            Completion::error(format!("Could not create {name}: {error}"))
        }
    }
}

pub(super) fn create_shortcuts(paths: Vec<PathBuf>, destination: PathBuf) -> Completion {
    let report = fs::create_shortcuts(&paths, &destination);
    let mutation_impact = shortcut_mutation_impact(&report, &destination);
    let items = report
        .completed_items
        .iter()
        .map(|(_, target)| file_history::FileHistoryItem::Recycle {
            path: target.clone(),
            recycle_id: None,
            forward_to_bin: false,
        })
        .collect();
    let history = file_history::FileHistoryEntry::new("Create shortcut", items, true)
        .map(HistoryMutation::Record);
    Completion::from_report(report, "Created shortcuts for", mutation_impact)
        .with_optional_history(history)
}

pub(super) fn empty_recycle_bin() -> Completion {
    match fs::empty_recycle_bin() {
        Ok(()) => Completion::message("Recycle Bin emptied").with_mutation_impact(
            MutationImpact::from_locations([PathBuf::from(fs::RECYCLE_BIN_PATH)], []),
        ),
        Err(error) => Completion::error(format!("Could not empty Recycle Bin: {error}")),
    }
}

impl Completion {
    pub(super) fn with_mutation_impact(mut self, mutation_impact: MutationImpact) -> Self {
        self.mutation_impact = mutation_impact;
        self
    }

    fn with_optional_history(mut self, history: Option<HistoryMutation>) -> Self {
        self.history = history;
        self
    }
}

/// Convert filesystem paths confirmed to have changed into their parent
/// listing locations. An inconsistent report is unknown rather than a reason
/// to guess which directory should be reloaded.
pub(super) fn impact_for_completed_paths(
    report: &fs::OperationReport,
    include_recycle_bin: bool,
) -> MutationImpact {
    if !report.uncertain_paths.is_empty() {
        return MutationImpact::Unknown;
    }
    if report.completed_paths.len() != report.completed {
        return if report.completed == 0 && report.completed_paths.is_empty() {
            MutationImpact::NoChange
        } else {
            MutationImpact::Unknown
        };
    }
    if report.completed_paths.is_empty() {
        return MutationImpact::NoChange;
    }
    let impact = MutationImpact::from_changed_paths(report.completed_paths.clone(), [])
        .with_subtree_roots(report.completed_paths.iter().cloned());
    if include_recycle_bin {
        impact.with_location(PathBuf::from(fs::RECYCLE_BIN_PATH))
    } else {
        impact
    }
}

fn transfer_mutation_impact(
    report: &fs::OperationReport,
    mode: fs::TransferMode,
) -> MutationImpact {
    if report.completed == 0
        && report.completed_items.is_empty()
        && report.operation_error.is_some()
    {
        return MutationImpact::Unknown;
    }
    if report.completed_items.len() != report.completed {
        return if report.completed == 0 && report.completed_items.is_empty() {
            if report.operation_error.is_some() {
                MutationImpact::Unknown
            } else {
                MutationImpact::NoChange
            }
        } else {
            MutationImpact::Unknown
        };
    }
    let path_moves = if mode == fs::TransferMode::Move {
        report.completed_items.clone()
    } else {
        Vec::new()
    };
    let mut impact = MutationImpact::from_changed_paths(
        report
            .completed_items
            .iter()
            .flat_map(|(source, destination)| {
                if mode == fs::TransferMode::Move {
                    [Some(source.clone()), Some(destination.clone())]
                } else {
                    [None, Some(destination.clone())]
                }
                .into_iter()
                .flatten()
            }),
        path_moves,
    );
    if mode == fs::TransferMode::Copy {
        impact = impact.with_subtree_roots(
            report
                .completed_items
                .iter()
                .map(|(_, destination)| destination.clone()),
        );
    }
    impact
}

fn restore_mutation_impact(report: &fs::OperationReport) -> MutationImpact {
    if report.completed == 0
        && report.completed_items.is_empty()
        && report.operation_error.is_some()
    {
        return MutationImpact::Unknown;
    }
    if report.completed_items.len() != report.completed {
        return if report.completed == 0 && report.completed_items.is_empty() {
            if report.operation_error.is_some() {
                MutationImpact::Unknown
            } else {
                MutationImpact::NoChange
            }
        } else {
            MutationImpact::Unknown
        };
    }
    if report.completed_items.is_empty() {
        return MutationImpact::NoChange;
    }
    MutationImpact::from_changed_paths(
        report
            .completed_items
            .iter()
            .map(|(_, destination)| destination.clone()),
        [],
    )
    .with_location(PathBuf::from(fs::RECYCLE_BIN_PATH))
    .with_subtree_roots(
        report
            .completed_items
            .iter()
            .map(|(_, destination)| destination.clone()),
    )
}

fn shortcut_mutation_impact(report: &fs::OperationReport, destination: &Path) -> MutationImpact {
    if report.completed_items.is_empty()
        && report.failures.is_empty()
        && report.operation_error.is_none()
    {
        return MutationImpact::NoChange;
    }
    let mut impact = MutationImpact::from_changed_paths(
        report
            .completed_items
            .iter()
            .map(|(_, target)| target.clone()),
        [],
    );
    if impact == MutationImpact::NoChange {
        impact = MutationImpact::from_locations([destination.to_path_buf()], []);
    }
    impact
}

pub(super) fn pending_transfer_matches_clipboard(
    pending: &PendingTransfer,
    clipboard_paths: &[PathBuf],
    clipboard_mode: fs::TransferMode,
    drift_owns_clipboard: bool,
    clipboard_sequence: u32,
) -> bool {
    drift_owns_clipboard
        && pending.clipboard_sequence == clipboard_sequence
        && pending.mode == clipboard_mode
        && pending.clipboard_paths.len() == clipboard_paths.len()
        && pending
            .clipboard_paths
            .iter()
            .zip(clipboard_paths)
            .all(|(pending, clipboard)| {
                pending
                    .to_string_lossy()
                    .eq_ignore_ascii_case(&clipboard.to_string_lossy())
            })
}

pub(super) fn pending_transfer_paths_for_paste(
    pending: &PendingTransfer,
    clipboard_paths: &[PathBuf],
    clipboard_mode: fs::TransferMode,
    drift_owns_clipboard: bool,
    clipboard_sequence: u32,
) -> Option<Vec<PathBuf>> {
    pending_transfer_matches_clipboard(
        pending,
        clipboard_paths,
        clipboard_mode,
        drift_owns_clipboard,
        clipboard_sequence,
    )
    .then(|| pending.paths.clone())
}

pub(super) fn pending_transfer_after_operation(
    current: Option<&PendingTransfer>,
    update: &PendingTransferUpdate,
) -> Option<Option<PendingTransfer>> {
    let current = current?;
    if current.generation != update.generation || current.mode != update.mode {
        return None;
    }
    Some((!update.retry_paths.is_empty()).then(|| PendingTransfer {
        paths: update.retry_paths.clone(),
        clipboard_paths: current.clipboard_paths.clone(),
        mode: update.mode,
        generation: update.generation,
        clipboard_sequence: current.clipboard_sequence,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operation_recovery::{TransferDestination, TransferRetry};

    #[test]
    fn partial_completion_keeps_retry_paths_and_failure_details_together() {
        let retry_path = PathBuf::from(r"C:\Data\retry.txt");
        let destination = PathBuf::from(r"C:\Data\destination");
        let report = fs::OperationReport {
            completed: 1,
            failures: vec!["Access denied".into()],
            retry_paths: vec![retry_path.clone()],
            ..Default::default()
        };
        let completion = Completion::from_report_with_retry(
            report,
            "Copied",
            Some(TransferRetry {
                paths: vec![retry_path.clone()],
                portable_sources: Vec::new(),
                destination: TransferDestination::Folder(destination.clone()),
                mode: fs::TransferMode::Copy,
                conflict_resolution: None,
                pending_generation: Some(17),
            }),
            MutationImpact::Unknown,
        );

        assert_eq!(
            completion.message,
            "Copied: 1 succeeded, 1 failed (Access denied)"
        );
        let details = completion.details.expect("partial result has details");
        assert_eq!(details.summary, completion.message);
        assert_eq!(details.lines[0], "Access denied");
        assert_eq!(details.lines[1], "Not completed:");
        assert_eq!(details.lines[2], retry_path.display().to_string());
        let retry = details.retry.expect("unfinished paths are retryable");
        assert_eq!(retry.paths, vec![retry_path]);
        match &retry.destination {
            TransferDestination::Folder(path) => assert_eq!(path, &destination),
            TransferDestination::SourceParents | TransferDestination::Portable(_) => {
                panic!("retry keeps its folder target")
            }
        }
        assert_eq!(retry.mode, fs::TransferMode::Copy);
        assert_eq!(retry.pending_generation, Some(17));
    }

    #[test]
    fn partial_transfer_refreshes_only_confirmed_paths() {
        let source = PathBuf::from(r"C:\Data\one.txt");
        let target = PathBuf::from(r"D:\Archive\one.txt");
        let report = fs::OperationReport {
            completed: 1,
            completed_items: vec![(source.clone(), target.clone())],
            failures: vec!["two.txt: access denied".into()],
            ..Default::default()
        };

        let impact = transfer_mutation_impact(&report, fs::TransferMode::Move);
        let MutationImpact::Known {
            locations,
            path_moves,
            ..
        } = impact
        else {
            panic!("the completed move has known affected folders");
        };
        assert_eq!(
            locations,
            vec![PathBuf::from(r"C:\Data"), PathBuf::from(r"D:\Archive")]
        );
        assert_eq!(path_moves, vec![(source, target)]);
    }

    #[test]
    fn successful_item_without_a_reported_target_is_unknown() {
        let report = fs::OperationReport {
            completed: 1,
            ..Default::default()
        };
        assert_eq!(
            transfer_mutation_impact(&report, fs::TransferMode::Copy),
            MutationImpact::Unknown
        );
    }

    #[test]
    fn no_successful_items_means_no_change() {
        assert_eq!(
            transfer_mutation_impact(&fs::OperationReport::default(), fs::TransferMode::Move),
            MutationImpact::NoChange
        );
        assert_eq!(
            transfer_mutation_impact(&fs::OperationReport::default(), fs::TransferMode::Copy),
            MutationImpact::NoChange
        );
        assert_eq!(
            impact_for_completed_paths(&fs::OperationReport::default(), true),
            MutationImpact::NoChange
        );
    }

    #[test]
    fn ambiguous_batch_errors_fall_back_to_global_refresh() {
        let malformed_transfer = fs::OperationReport {
            operation_error: Some("shell returned incomplete results".into()),
            ..Default::default()
        };
        assert_eq!(
            transfer_mutation_impact(&malformed_transfer, fs::TransferMode::Move),
            MutationImpact::Unknown
        );

        let malformed_restore = fs::OperationReport {
            operation_error: Some("restore result omitted destination".into()),
            ..Default::default()
        };
        assert_eq!(
            restore_mutation_impact(&malformed_restore),
            MutationImpact::Unknown
        );

        let unverified_delete = fs::OperationReport {
            completed: 1,
            completed_paths: vec![PathBuf::from(r"C:\Data\done.txt")],
            uncertain_paths: vec![PathBuf::from(r"C:\Data\maybe.txt")],
            ..Default::default()
        };
        assert_eq!(
            impact_for_completed_paths(&unverified_delete, true),
            MutationImpact::Unknown
        );
    }

    #[test]
    fn confirmed_existing_shortcuts_are_a_no_change() {
        let report = fs::OperationReport {
            completed: 2,
            ..Default::default()
        };
        assert_eq!(
            shortcut_mutation_impact(&report, &PathBuf::from(r"C:\Data")),
            MutationImpact::NoChange
        );
    }

    #[test]
    fn recycle_bin_delete_tracks_source_parent_and_virtual_listing() {
        let source = PathBuf::from(r"C:\Data\one.txt");
        let impact = impact_for_completed_paths(
            &fs::OperationReport {
                completed: 1,
                completed_paths: vec![source],
                ..Default::default()
            },
            true,
        );
        assert_eq!(
            impact.locations(),
            &[
                PathBuf::from(r"C:\Data"),
                PathBuf::from(fs::RECYCLE_BIN_PATH)
            ]
        );
    }

    #[test]
    fn stale_pending_cut_requires_current_owned_paths_and_matching_mode() {
        let path = PathBuf::from(r"C:\Data\source.txt");
        let pending = PendingTransfer {
            paths: vec![path.clone()],
            clipboard_paths: vec![path.clone()],
            mode: fs::TransferMode::Move,
            generation: 7,
            clipboard_sequence: 41,
        };

        assert!(pending_transfer_matches_clipboard(
            &pending,
            std::slice::from_ref(&path),
            fs::TransferMode::Move,
            true,
            41,
        ));
        assert!(!pending_transfer_matches_clipboard(
            &pending,
            &[PathBuf::from(r"C:\Data\replacement.txt")],
            fs::TransferMode::Move,
            true,
            41,
        ));
        assert!(!pending_transfer_matches_clipboard(
            &pending,
            std::slice::from_ref(&path),
            fs::TransferMode::Copy,
            true,
            41,
        ));
        assert!(!pending_transfer_matches_clipboard(
            &pending,
            std::slice::from_ref(&path),
            fs::TransferMode::Move,
            false,
            41,
        ));
        assert!(
            !pending_transfer_matches_clipboard(
                &pending,
                std::slice::from_ref(&path),
                fs::TransferMode::Move,
                true,
                42,
            ),
            "a new identical clipboard write has a different identity"
        );
    }

    #[test]
    fn partial_move_retries_only_remaining_paths_and_ignores_old_completion() {
        let first = PathBuf::from(r"C:\Data\already-moved.txt");
        let second = PathBuf::from(r"C:\Data\retry.txt");
        let pending = PendingTransfer {
            paths: vec![first.clone(), second.clone()],
            clipboard_paths: vec![first.clone(), second.clone()],
            mode: fs::TransferMode::Move,
            generation: 21,
            clipboard_sequence: 68,
        };
        let update = PendingTransferUpdate {
            generation: 21,
            mode: fs::TransferMode::Move,
            retry_paths: vec![second.clone()],
        };

        let remaining = pending_transfer_after_operation(Some(&pending), &update)
            .expect("completion generation still matches")
            .expect("one source remains unfinished");
        assert_eq!(remaining.paths, vec![second.clone()]);
        assert_eq!(
            remaining.clipboard_paths,
            vec![first.clone(), second.clone()]
        );
        assert_eq!(
            pending_transfer_paths_for_paste(
                &remaining,
                &[first.clone(), second.clone()],
                fs::TransferMode::Move,
                true,
                68,
            ),
            Some(vec![second])
        );

        let newer_copy = PendingTransfer {
            paths: vec![first.clone()],
            clipboard_paths: vec![first],
            mode: fs::TransferMode::Copy,
            generation: 22,
            clipboard_sequence: 69,
        };
        assert!(pending_transfer_after_operation(Some(&newer_copy), &update).is_none());
    }
}

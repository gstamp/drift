//! Drift's commands on phones and cameras: what each action does when the
//! active panel, its selection, or the target panel is a portable device.
//!
//! The work itself lives in `portable_transfer`; this module turns panel
//! state into jobs, routes their results into the progress card, conflict
//! questions, retry and undo, and keeps device listings fresh afterwards.

use super::*;
use crate::portable_devices::{LocationState, PortableBackend, PortableError, PortableItemRef};
use crate::portable_transfer::{
    self as transfer, Control, Outcome, PortableSource, TransferResult,
};
use std::cell::RefCell;
use std::sync::Arc;

/// Larger selections are not copied to the PC just to offer them to other
/// apps; Drift itself still pastes them straight from the device.
const STAGE_FOR_OTHER_APPS_LIMIT: u64 = 2 * 1024 * 1024 * 1024;
/// Dragging device files into another app copies them first, on the UI
/// thread, so only small drags are offered.
const EXTERNAL_DRAG_LIMIT: u64 = 64 * 1024 * 1024;
const CACHE_MAX_AGE: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);

/// Device items copied or cut in Drift. Valid while the system clipboard
/// still holds what Drift put there.
#[derive(Clone)]
pub(crate) struct PortableClipboard {
    pub items: Vec<PortableSource>,
    pub mode: fs::TransferMode,
    pub sequence: u32,
    /// Tells this copy from a later one even when the system clipboard's
    /// sequence number happens not to change.
    pub generation: ClipboardGeneration,
}

/// Identifies one copy of device items. `Locations` issues them (P3.7).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ClipboardGeneration(u64);

impl From<u64> for ClipboardGeneration {
    fn from(id: u64) -> Self {
        Self(id)
    }
}

/// Whether files staged for copy `generation` may still go on the system
/// clipboard: Drift's device clipboard is still that copy, and nothing else
/// was copied since it started.
fn staged_copy_is_current(
    clipboard: Option<&PortableClipboard>,
    generation: ClipboardGeneration,
    started: u32,
    now: u32,
) -> bool {
    clipboard.is_some_and(|clipboard| {
        clipboard.generation == generation && clipboard.sequence == started && started == now
    })
}

thread_local! {
    /// Device items carried by the drag that is being dropped right now.
    static DROPPED: RefCell<Vec<PortableSource>> = const { RefCell::new(Vec::new()) };
}

/// The filesystem paths of a dropped drag. Its device items are kept for the
/// drop handler that runs next on this thread.
pub(crate) fn drag_sources(payload: &FileDrag) -> Vec<PathBuf> {
    DROPPED.with(|dropped| *dropped.borrow_mut() = payload.portable.clone());
    payload.paths.clone()
}

pub(crate) fn take_dropped() -> Vec<PortableSource> {
    DROPPED.with(|dropped| std::mem::take(&mut *dropped.borrow_mut()))
}

pub(crate) fn source_of(entry: &FileEntry) -> Option<PortableSource> {
    let item = entry.portable_target.clone()?;
    // Storages and the device itself are places, not items to transfer.
    if item.ancestors.len() < 2 {
        return None;
    }
    Some(PortableSource {
        item,
        is_folder: entry.is_folder,
        size: entry.size_bytes.unwrap_or(0),
        modified: entry.modified_time,
    })
}

/// The drag payload's device items for a row: the selection when the row is
/// selected, otherwise the row itself.
pub(crate) fn drag_items(
    entry: &FileEntry,
    selected: bool,
    selection: &[PortableSource],
) -> Vec<PortableSource> {
    if selected {
        selection.to_vec()
    } else {
        source_of(entry).into_iter().collect()
    }
}

pub(crate) fn clipboard_sequence() -> u32 {
    #[cfg(windows)]
    // SAFETY: GetClipboardSequenceNumber takes no pointers and returns a plain counter, so there is no memory to uphold.
    unsafe {
        windows_sys::Win32::System::DataExchange::GetClipboardSequenceNumber()
    }
    #[cfg(not(windows))]
    0
}

fn describe(items: &[PortableSource]) -> String {
    match items {
        [single] => single.item.name.clone(),
        _ => format!("{} items", items.len()),
    }
}

fn cache_root() -> PathBuf {
    std::env::temp_dir().join("Drift").join("portable-cache")
}

/// Remove copies made for other apps once they are a day old.
pub(crate) fn cleanup_cache() {
    let Ok(entries) = std::fs::read_dir(cache_root()) else {
        return;
    };
    for entry in entries.flatten() {
        let old = entry
            .metadata()
            .and_then(|metadata| metadata.modified())
            .ok()
            .and_then(|modified| modified.elapsed().ok())
            .is_some_and(|age| age > CACHE_MAX_AGE);
        if old {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// Copy device items into a fresh folder under the cache, for apps that only
/// understand filesystem paths.
pub(crate) fn stage_for_other_apps(
    devices: &dyn PortableBackend,
    items: &[PortableSource],
) -> Result<Vec<PathBuf>, PortableError> {
    let folder = cache_root().join(format!(
        "{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    std::fs::create_dir_all(&folder).map_err(|error| PortableError::other(error.to_string()))?;
    let never = || false;
    let ignore = |_, _| {};
    let result = match transfer::device_to_pc(
        devices,
        items,
        &folder,
        fs::TransferMode::Copy,
        Some(&fs::ConflictResolution::new()),
        &Control {
            cancelled: &never,
            progress: &ignore,
        },
    ) {
        Outcome::Done(result) => result,
        Outcome::Ask(_) => return Err(PortableError::other("The staging folder was not empty")),
    };
    if let Some(error) = result
        .report
        .failures
        .first()
        .or(result.report.operation_error.as_ref())
    {
        if result.report.completed == 0 {
            let _ = std::fs::remove_dir_all(&folder);
            return Err(PortableError::other(error.clone()));
        }
    }
    Ok(result
        .report
        .completed_items
        .into_iter()
        .map(|(_, target)| target)
        .collect())
}

/// What another app receives when device rows are dragged out of Drift.
pub(crate) fn external_drag_payload(
    devices: &dyn PortableBackend,
    payload: &FileDrag,
) -> Option<ExternalDragPayload> {
    if payload.portable.is_empty() {
        return external_drag_files(&payload.paths);
    }
    let total: u64 = payload.portable.iter().map(|item| item.size).sum();
    if total > EXTERNAL_DRAG_LIMIT || payload.portable.iter().any(|item| item.is_folder) {
        return None;
    }
    let mut paths = payload.paths.clone();
    paths.extend(stage_for_other_apps(devices, &payload.portable).ok()?);
    external_drag_files(&paths)
}

/// Turn a portable job's result into the card's completion.
fn completion(
    backend: &dyn PortableBackend,
    result: TransferResult,
    verb: &str,
    retry: Option<operation_recovery::TransferRetry>,
    history: Option<(&str, Vec<file_history::FileHistoryItem>)>,
    local_folders: Vec<PathBuf>,
) -> file_operations::Completion {
    for folder in &result.changed {
        backend.note_changed(folder);
    }
    let impact = if local_folders.is_empty() {
        operation_impact::MutationImpact::NoChange
    } else {
        operation_impact::MutationImpact::from_locations(local_folders, [])
    };
    let details = operation_recovery::OperationDetails::from_report(&result.report, verb, retry);
    let mut completion = file_operations::Completion::from_report(result.report, verb, impact);
    completion.details = details;
    if let Some((label, items)) = history {
        completion.history = file_history::FileHistoryEntry::new(label, items, true)
            .map(file_operations::HistoryMutation::Record);
    }
    completion
}

fn job_control<R>(work: impl FnOnce(&Control<'_>) -> R) -> R {
    let progress = operation_jobs::current().unwrap_or_default();
    progress.begin_batch();
    progress.mark_cancellable();
    let cancelled = || progress.cancel_requested();
    let report = |done, total| progress.report(done, total);
    work(&Control {
        cancelled: &cancelled,
        progress: &report,
    })
}

/// Copy or move device items into a PC folder. Name clashes come back as a
/// question in the card; the answers re-run this same work.
pub(crate) fn device_to_pc_work(
    backend: Arc<dyn PortableBackend>,
    sources: Vec<PortableSource>,
    destination: PathBuf,
    mode: fs::TransferMode,
    resolution: Option<fs::ConflictResolution>,
) -> file_operations::Completion {
    let outcome = job_control(|control| {
        transfer::device_to_pc(
            backend.as_ref(),
            &sources,
            &destination,
            mode,
            resolution.as_ref(),
            control,
        )
    });
    let result = match outcome {
        Outcome::Ask(clashes) => {
            let message = file_operations::clash_message(&clashes, &destination);
            let mut completion = file_operations::Completion::message(message);
            let (sources, destination) = (sources.clone(), destination.clone());
            let retry_backend = backend.clone();
            completion.conflict = Some(Box::new(file_operations::ConflictQuestion::custom(
                clashes,
                destination.clone(),
                Arc::new(move |answers| {
                    device_to_pc_work(
                        retry_backend.clone(),
                        sources.clone(),
                        destination.clone(),
                        mode,
                        Some(answers),
                    )
                }),
            )));
            return completion;
        }
        Outcome::Done(result) => result,
    };
    let verb = match mode {
        fs::TransferMode::Copy => "Copied",
        fs::TransferMode::Move => "Moved",
    };
    let retry = Some(operation_recovery::TransferRetry {
        paths: Vec::new(),
        portable_sources: result.retry_items.clone(),
        destination: operation_recovery::TransferDestination::Folder(destination.clone()),
        mode,
        pending_generation: None,
    });
    // Undo of a copy recycles the new files. A move off a device cannot be
    // put back by undo, so it records nothing.
    let history = (mode == fs::TransferMode::Copy).then(|| {
        (
            "Copy",
            file_history::transfer_history_items(
                &result.report.completed_items,
                fs::TransferMode::Copy,
            ),
        )
    });
    completion(
        backend.as_ref(),
        result,
        verb,
        retry,
        history,
        vec![destination],
    )
}

/// Copy or move PC paths into a device folder.
pub(crate) fn pc_to_device_work(
    backend: Arc<dyn PortableBackend>,
    paths: Vec<PathBuf>,
    destination: PortableItemRef,
    mode: fs::TransferMode,
    resolution: Option<fs::ConflictResolution>,
) -> file_operations::Completion {
    let outcome = job_control(|control| {
        transfer::pc_to_device(
            backend.as_ref(),
            &paths,
            &destination,
            mode,
            resolution.as_ref(),
            control,
        )
    });
    let result = match outcome {
        Outcome::Ask(clashes) => {
            let label = PathBuf::from(&destination.name);
            let message = file_operations::clash_message(&clashes, &label);
            let mut completion = file_operations::Completion::message(message);
            let (paths, destination) = (paths.clone(), destination.clone());
            let retry_backend = backend.clone();
            completion.conflict = Some(Box::new(file_operations::ConflictQuestion::custom(
                clashes,
                label,
                Arc::new(move |answers| {
                    pc_to_device_work(
                        retry_backend.clone(),
                        paths.clone(),
                        destination.clone(),
                        mode,
                        Some(answers),
                    )
                }),
            )));
            return completion;
        }
        Outcome::Done(result) => result,
    };
    let place = portable_devices::place_word(&destination.device_id);
    let verb = match mode {
        fs::TransferMode::Copy => format!("Copied to the {place}"),
        fs::TransferMode::Move => format!("Moved to the {place}"),
    };
    let retry = Some(operation_recovery::TransferRetry {
        paths: result.report.retry_paths.clone(),
        portable_sources: Vec::new(),
        destination: operation_recovery::TransferDestination::Portable(destination.clone()),
        mode,
        pending_generation: None,
    });
    // Undo deletes the copies from the device; the originals are still on
    // the PC. A move recycled the originals, so it is not undoable here.
    let history = (mode == fs::TransferMode::Copy).then(|| {
        (
            if place == "server" {
                "Copy to server"
            } else {
                "Copy to device"
            },
            result
                .created
                .iter()
                .map(|(parent, name)| {
                    file_history::FileHistoryItem::Portable(Box::new(
                        transfer::PortableChange::Created {
                            parent: parent.clone(),
                            name: name.clone(),
                        },
                    ))
                })
                .collect(),
        )
    });
    let mut local: Vec<PathBuf> = result
        .report
        .completed_paths
        .iter()
        .filter_map(|path| path.parent().map(Path::to_path_buf))
        .collect();
    local.dedup();
    completion(backend.as_ref(), result, &verb, retry, history, local)
}

fn within_work(
    backend: Arc<dyn PortableBackend>,
    items: Vec<PortableSource>,
    destination: PortableItemRef,
    mode: fs::TransferMode,
    resolution: Option<fs::ConflictResolution>,
) -> file_operations::Completion {
    let outcome = job_control(|control| match mode {
        fs::TransferMode::Copy => transfer::copy_within_device(
            backend.as_ref(),
            &items,
            &destination,
            resolution.as_ref(),
            control,
        ),
        fs::TransferMode::Move => transfer::move_within_device(
            backend.as_ref(),
            &items,
            &destination,
            resolution.as_ref(),
            control,
        ),
    });
    let result = match outcome {
        Outcome::Ask(clashes) => {
            let label = PathBuf::from(&destination.name);
            let message = file_operations::clash_message(&clashes, &label);
            let mut completion = file_operations::Completion::message(message);
            let (items, destination) = (items.clone(), destination.clone());
            let retry_backend = backend.clone();
            completion.conflict = Some(Box::new(file_operations::ConflictQuestion::custom(
                clashes,
                label,
                Arc::new(move |answers| {
                    within_work(
                        retry_backend.clone(),
                        items.clone(),
                        destination.clone(),
                        mode,
                        Some(answers),
                    )
                }),
            )));
            return completion;
        }
        Outcome::Done(result) => result,
    };
    let (verb, label, changes): (&str, &str, Vec<file_history::FileHistoryItem>) = match mode {
        fs::TransferMode::Copy => (
            "Copied",
            "Copy",
            result
                .created
                .iter()
                .map(|(parent, name)| {
                    file_history::FileHistoryItem::Portable(Box::new(
                        transfer::PortableChange::Created {
                            parent: parent.clone(),
                            name: name.clone(),
                        },
                    ))
                })
                .collect(),
        ),
        fs::TransferMode::Move => (
            "Moved",
            "Move",
            result
                .moved
                .iter()
                .cloned()
                .chain(result.created.iter().map(|(parent, name)| {
                    transfer::PortableChange::Created {
                        parent: parent.clone(),
                        name: name.clone(),
                    }
                }))
                .map(|change| file_history::FileHistoryItem::Portable(Box::new(change)))
                .collect(),
        ),
    };
    completion(
        backend.as_ref(),
        result,
        verb,
        None,
        Some((label, changes)),
        Vec::new(),
    )
}

fn delete_work(
    backend: Arc<dyn PortableBackend>,
    items: Vec<PortableSource>,
) -> file_operations::Completion {
    let result = job_control(|control| transfer::delete_items(backend.as_ref(), &items, control));
    completion(backend.as_ref(), result, "Deleted", None, None, Vec::new())
}

impl Drift {
    pub(super) fn panel_portable_location(&self, id: PanelId) -> Option<PortableItemRef> {
        self.panels
            .get(&id)
            .and_then(|panel| portable_devices::parse_location_key(&panel.current))
    }

    pub(super) fn panel_selected_portable(&self, id: PanelId) -> Vec<PortableSource> {
        let Some(panel) = self.panels.get(&id) else {
            return Vec::new();
        };
        if portable_devices::parse_location_key(&panel.current).is_none() {
            return Vec::new();
        }
        self.panel_visible(id)
            .into_iter()
            .filter(|(_, entry)| panel.is_entry_selected(entry))
            .filter_map(|(_, entry)| source_of(&entry))
            .collect()
    }

    /// Whether the storage behind a device location accepts new items.
    fn portable_storage_writable(&self, location: &PortableItemRef) -> Result<(), PortableError> {
        if location.ancestors.is_empty() {
            return Err(PortableError::other(
                if crate::webdav::is_server_device(&location.device_id) {
                    "Open the server's Files folder first"
                } else {
                    "Open one of the device's storage locations first"
                },
            ));
        }
        match self.locations.portable_device_worker.storage_info(location) {
            Some(info) if !info.can_write() => Err(format!(
                "{} is read-only",
                location
                    .storage()
                    .map_or_else(|| location.name.clone(), |storage| storage.name)
            )
            .into()),
            _ => Ok(()),
        }
    }

    fn portable_storage_deletable(&self, location: &PortableItemRef) -> Result<(), PortableError> {
        match self.locations.portable_device_worker.storage_info(location) {
            Some(info) if !info.can_delete() => Err(format!(
                "Items on {} cannot be deleted",
                location
                    .storage()
                    .map_or_else(|| location.name.clone(), |storage| storage.name)
            )
            .into()),
            _ => Ok(()),
        }
    }

    /// Run `id` when it involves a portable device. Returns false to let the
    /// ordinary handler run.
    pub(super) fn run_portable_action(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let active = self.active;
        let here = self.panel_portable_location(active);
        let neighbor_target = |this: &Self, direction: isize| {
            adjacent_panel(&this.panel_leaf_ids(), this.active, direction)
        };
        let handled = match id {
            "file.copy-next-panel"
            | "file.copy-previous-panel"
            | "file.move-next-panel"
            | "file.move-previous-panel" => {
                let direction = if id.ends_with("next-panel") { 1 } else { -1 };
                let mode = if id.starts_with("file.copy") {
                    fs::TransferMode::Copy
                } else {
                    fs::TransferMode::Move
                };
                let Some(target) = neighbor_target(self, direction) else {
                    return false;
                };
                let target_portable = self.panel_portable_location(target);
                if here.is_none() && target_portable.is_none() {
                    return false;
                }
                let sources = self.panel_selected_portable(active);
                let paths: Vec<PathBuf> = self
                    .panel_selected_rows(active)
                    .into_iter()
                    .map(|(path, _)| path)
                    .collect();
                match (target_portable, self.panel_directory(target)) {
                    (Some(folder), _) if !sources.is_empty() => {
                        self.queue_portable_move_within(sources, folder, mode)
                    }
                    (Some(folder), _) => self.queue_pc_to_device(paths, folder, mode),
                    (None, Some(folder)) => self.queue_device_to_pc(sources, folder, mode),
                    (None, None) => {
                        self.chrome.status_message =
                            Some("The neighboring panel is not open to a folder".into());
                    }
                }
                true
            }
            _ if here.is_none() => false,
            "file.open" => {
                self.open_portable_selection(active, cx);
                true
            }
            "file.copy" | "file.cut" => {
                let mode = if id == "file.copy" {
                    fs::TransferMode::Copy
                } else {
                    fs::TransferMode::Move
                };
                self.copy_portable_to_clipboard(mode, cx);
                true
            }
            "file.paste" => {
                self.paste_into_portable(cx);
                true
            }
            "file.delete" | "file.permanent-delete" => {
                self.confirm_portable_delete(window, cx);
                true
            }
            "file.new-folder" => {
                let Some(location) = here.clone() else {
                    return false;
                };
                match self.portable_storage_writable(&location) {
                    Ok(()) => self.start_name_prompt(
                        NamePrompt::PortableNewFolder(location),
                        "New folder".to_string(),
                        window,
                        cx,
                    ),
                    Err(message) => self.chrome.status_message = Some(message.to_string()),
                }
                true
            }
            "rename.open" => {
                let selection = self.panel_selected_portable(active);
                match selection.as_slice() {
                    [single] => {
                        let Some(location) = here.clone() else {
                            return false;
                        };
                        match self.portable_storage_writable(&location) {
                            Ok(()) => self.start_name_prompt(
                                NamePrompt::PortableRename(single.item.clone()),
                                single.item.name.clone(),
                                window,
                                cx,
                            ),
                            Err(message) => self.chrome.status_message = Some(message.to_string()),
                        }
                    }
                    [] => self.chrome.status_message = Some("Select an item to rename".into()),
                    _ => {
                        self.chrome.status_message = Some(format!(
                            "Rename one item at a time on a {}",
                            here.as_ref()
                                .map_or("device", |here| portable_devices::place_word(
                                    &here.device_id
                                ))
                        ))
                    }
                }
                true
            }
            "file.copy-path" | "file.copy-path-smart" => {
                let text = self
                    .panel_selected_portable(active)
                    .iter()
                    .map(|item| item.item.display_path())
                    .collect::<Vec<_>>()
                    .join("\n");
                let text = if text.is_empty() {
                    here.as_ref()
                        .map(PortableItemRef::display_path)
                        .unwrap_or_default()
                } else {
                    text
                };
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                self.chrome.status_message = Some(format!(
                    "Copied the {} location",
                    here.as_ref()
                        .map_or("device", |here| portable_devices::place_word(
                            &here.device_id
                        ))
                ));
                true
            }
            _ if portable_location_allows_action(id) => false,
            _ => {
                self.chrome.status_message = Some(
                    if here
                        .as_ref()
                        .is_some_and(|here| crate::webdav::is_server_device(&here.device_id))
                    {
                        "That isn't available on a server yet"
                    } else {
                        "That isn't available on a portable device"
                    }
                    .into(),
                );
                true
            }
        };
        if handled {
            cx.notify();
        }
        handled
    }

    pub(super) fn queue_device_to_pc(
        &mut self,
        sources: Vec<PortableSource>,
        destination: PathBuf,
        mode: fs::TransferMode,
    ) {
        if sources.is_empty() {
            self.chrome.status_message = Some("Select one or more items first".into());
            return;
        }
        let device = sources[0].item.device_name.clone();
        if let Some(location) = sources[0].item.parent() {
            if mode == fs::TransferMode::Move {
                if let Err(message) = self.portable_storage_deletable(&location) {
                    self.chrome.status_message = Some(format!("{message}. Copy them instead"));
                    return;
                }
            }
        }
        let title = match mode {
            fs::TransferMode::Copy => format!("Copying {} from {device}", describe(&sources)),
            fs::TransferMode::Move => format!("Moving {} from {device}", describe(&sources)),
        };
        let key = operation_jobs::job_key(("portable-pull", &sources, &destination, mode));
        let folder = destination.clone();
        let devices = self.locations.devices.clone();
        self.submit_job_at(title, "to", Some(&folder), key, (&[], false), move || {
            device_to_pc_work(devices, sources, destination, mode, None)
        });
    }

    pub(super) fn queue_pc_to_device(
        &mut self,
        paths: Vec<PathBuf>,
        destination: PortableItemRef,
        mode: fs::TransferMode,
    ) {
        if paths.is_empty() {
            self.chrome.status_message = Some("Select one or more files first".into());
            return;
        }
        if let Err(message) = self.portable_storage_writable(&destination) {
            self.chrome.status_message = Some(message.to_string());
            return;
        }
        if paths.iter().any(|path| archives::is_member(path)) {
            self.chrome.status_message = Some(format!(
                "Extract items from the archive before copying them to a {}",
                portable_devices::place_word(&destination.device_id)
            ));
            return;
        }
        let title = match mode {
            fs::TransferMode::Copy => format!(
                "Copying {} to {}",
                operation_jobs::describe_items(&paths, "item"),
                destination.device_name
            ),
            fs::TransferMode::Move => format!(
                "Moving {} to {}",
                operation_jobs::describe_items(&paths, "item"),
                destination.device_name
            ),
        };
        let key = operation_jobs::job_key(("portable-push", &paths, &destination, mode));
        let detail = format!("to {}", destination.name);
        let panel = self.portable_job_panel(&destination);
        let sources = paths.clone();
        let devices = self.locations.devices.clone();
        self.submit_job(
            title,
            detail,
            panel,
            Some(key),
            (&sources, mode == fs::TransferMode::Move),
            move || pc_to_device_work(devices, paths, destination, mode, None),
        );
    }

    fn queue_portable_move_within(
        &mut self,
        items: Vec<PortableSource>,
        destination: PortableItemRef,
        mode: fs::TransferMode,
    ) {
        if items.is_empty() {
            return;
        }
        if mode == fs::TransferMode::Move
            && items
                .iter()
                .any(|item| item.item.device_id != destination.device_id)
        {
            for location in items.iter().filter_map(|item| item.item.parent()) {
                if let Err(message) = self.portable_storage_deletable(&location) {
                    self.chrome.status_message = Some(format!("{message}. Copy them instead"));
                    return;
                }
            }
        }
        if let Err(message) = self.portable_storage_writable(&destination) {
            self.chrome.status_message = Some(message.to_string());
            return;
        }
        let title = match mode {
            fs::TransferMode::Copy => format!("Copying {}", describe(&items)),
            fs::TransferMode::Move => format!("Moving {}", describe(&items)),
        };
        let key = operation_jobs::job_key(("portable-within", mode, &items, &destination));
        let detail = format!("to {}", destination.name);
        let panel = self.portable_job_panel(&destination);
        let devices = self.locations.devices.clone();
        self.submit_job(title, detail, panel, Some(key), (&[], false), move || {
            within_work(devices, items, destination, mode, None)
        });
    }

    /// The panel showing a device folder, else the active panel.
    fn portable_job_panel(&self, folder: &PortableItemRef) -> Option<PanelId> {
        let key = folder.key();
        let leaves = self.panel_leaf_ids();
        leaves
            .iter()
            .copied()
            .find(|id| {
                self.panels
                    .get(id)
                    .is_some_and(|panel| panel.current == key)
            })
            .or_else(|| leaves.contains(&self.active).then_some(self.active))
    }

    /// Retry the unfinished part of a portable transfer. Returns false when
    /// `retry` is an ordinary filesystem retry.
    pub(super) fn retry_portable_transfer(
        &mut self,
        retry: &operation_recovery::TransferRetry,
    ) -> bool {
        match &retry.destination {
            operation_recovery::TransferDestination::Portable(folder) => {
                self.queue_pc_to_device(retry.paths.clone(), folder.clone(), retry.mode);
                true
            }
            operation_recovery::TransferDestination::Folder(folder)
                if !retry.portable_sources.is_empty() =>
            {
                self.queue_device_to_pc(retry.portable_sources.clone(), folder.clone(), retry.mode);
                true
            }
            _ => false,
        }
    }

    fn confirm_portable_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let items = self.panel_selected_portable(self.active);
        let Some(first) = items.first() else {
            self.chrome.status_message = Some("Select one or more items first".into());
            return;
        };
        if let Some(location) = first.item.parent() {
            if let Err(message) = self.portable_storage_deletable(&location) {
                self.chrome.status_message = Some(message.to_string());
                return;
            }
        }
        let consequence =
            delete_consequence(crate::webdav::is_server_device(&first.item.device_id));
        self.ask_portable_delete(items, consequence, window, cx);
    }

    pub(super) fn queue_portable_delete(&mut self, items: Vec<PortableSource>) {
        if items.is_empty() {
            return;
        }
        let device = items[0].item.device_name.clone();
        let title = format!("Deleting {} from {device}", describe(&items));
        let key = operation_jobs::job_key(("portable-delete", &items));
        let panel = items[0]
            .item
            .parent()
            .and_then(|parent| self.portable_job_panel(&parent));
        let devices = self.locations.devices.clone();
        self.submit_job(
            title,
            String::new(),
            panel,
            Some(key),
            (&[], false),
            move || delete_work(devices, items),
        );
    }

    /// Finish a device rename or new-folder prompt off the UI thread.
    pub(super) fn submit_portable_name_prompt(
        &mut self,
        prompt: NamePrompt,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_name_prompt(Some(prompt.clone()));
        self.rename.pending = true;
        self.begin_file_operation();
        self.rename.error = None;
        self.chrome.status_message = Some(match &prompt {
            NamePrompt::PortableRename(item) | NamePrompt::PortableNewFolder(item)
                if crate::webdav::is_server_device(&item.device_id) =>
            {
                format!("Updating {}…", item.device_name)
            }
            _ => "Updating the device…".into(),
        });
        let backend = self.locations.devices.clone();
        cx.spawn_in(window, async move |this, cx| {
            let worker_prompt = prompt.clone();
            let worker_name = name.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    match &worker_prompt {
                        NamePrompt::PortableRename(item) => {
                            let from = item.name.clone();
                            transfer::rename_item(backend.as_ref(), item, &worker_name).and_then(
                                |renamed| {
                                    let Some(parent) = renamed.parent() else {
                                        return Err(crate::portable_devices::PortableError::other(
                                            "The renamed item has no parent folder.",
                                        ));
                                    };
                                    Ok((
                                        parent.clone(),
                                        transfer::PortableChange::Renamed {
                                            parent,
                                            from,
                                            to: worker_name.clone(),
                                        },
                                    ))
                                },
                            )
                        }
                        NamePrompt::PortableNewFolder(parent) => {
                            transfer::create_folder(backend.as_ref(), parent, &worker_name).map(
                                |_| {
                                    (
                                        parent.clone(),
                                        transfer::PortableChange::Created {
                                            parent: parent.clone(),
                                            name: worker_name.trim().to_string(),
                                        },
                                    )
                                },
                            )
                        }
                        _ => Err(portable_devices::PortableError::other(
                            "Not a device prompt",
                        )),
                    }
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.rename.pending = false;
                let prompt_visible = this.overlays.is(Overlay::NamePrompt);
                match result {
                    Ok((folder, change)) => {
                        let label = match &change {
                            transfer::PortableChange::Renamed { .. } => "Rename",
                            _ => "Create folder",
                        };
                        if let Some(server_move) = change.server_path_move(true) {
                            this.remap_server_locations(&[server_move]);
                        }
                        if let Some(entry) = file_history::FileHistoryEntry::new(
                            label,
                            vec![file_history::FileHistoryItem::Portable(Box::new(change))],
                            true,
                        ) {
                            this.operations_hub.history.record(entry);
                        }
                        this.locations.devices.note_changed(&folder);
                        this.reload_changed_portable_locations();
                        this.chrome.status_message = Some(match label {
                            "Rename" => format!("Renamed to {name}"),
                            _ => format!("Created {name}"),
                        });
                        this.set_name_prompt(None);
                        this.rename.name.reset_text();
                        if prompt_visible {
                            window.focus(&this.chrome.focus_handle, cx);
                        }
                    }
                    Err(error) => {
                        if prompt_visible {
                            this.rename.error = Some(error.message.clone());
                        }
                        this.chrome.status_message =
                            Some(format!("Operation failed: {}", error.message));
                    }
                }
                this.end_file_operation();
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Re-read device folders changed by finished work. Rows already shown
    /// stay until the new ones arrive.
    pub(super) fn reload_changed_portable_locations(&mut self) -> bool {
        let changed = self.locations.devices.take_changed();
        if changed.is_empty() {
            return false;
        }
        for key in changed {
            let shown = self.panels.values().any(|panel| panel.current == key);
            if shown {
                self.locations.portable_device_worker.reload(&key);
            } else {
                self.locations.portable_device_worker.invalidate(&key);
                self.datasets.remove(&key);
            }
        }
        true
    }

    /// Open the selected device file in its default app, from a copy on the
    /// PC. Folders, storages and the device itself open in the panel.
    pub(super) fn open_portable_selection(&mut self, id: PanelId, cx: &mut Context<Self>) {
        let items = self.panel_selected_portable(id);
        let Some(first) = items.first().cloned() else {
            // Storages and the device itself are not transferable items, but
            // folders among them still open in the panel. Anything else at a
            // device's root has nothing to open; never hand it back to
            // `panel_open_selected`, which would call here again.
            let selected = self.panel_first_selected_index(id);
            let target = selected.and_then(|selected| {
                self.panel_entries(id)
                    .get(selected)
                    .and_then(|entry| Some((entry.portable_target.clone()?, entry.is_folder)))
            });
            match target {
                Some((target, true)) => self.panel_navigate(id, &target.key(), cx),
                Some((target, false)) => {
                    self.chrome.status_message = Some(format!("{} can't be opened", target.name))
                }
                None => {}
            }
            return;
        };
        if first.is_folder {
            self.panel_navigate(id, &first.item.key(), cx);
            return;
        }
        self.chrome.status_message = Some(format!("Opening {}…", first.item.name));
        let devices = self.locations.devices.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let staged =
                        stage_for_other_apps(devices.as_ref(), std::slice::from_ref(&first))?;
                    let path = staged
                        .first()
                        .ok_or_else(|| "The file could not be copied".to_string())?;
                    fs::open_with_default_app(path)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Err(error) = result {
                    this.chrome.status_message = Some(format!("Could not open the file: {error}"));
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn copy_portable_to_clipboard(&mut self, mode: fs::TransferMode, cx: &mut Context<Self>) {
        let items = self.panel_selected_portable(self.active);
        if items.is_empty() {
            self.chrome.status_message = Some("Select one or more items first".into());
            return;
        }
        if mode == fs::TransferMode::Move {
            if let Some(Err(message)) = items[0]
                .item
                .parent()
                .map(|parent| self.portable_storage_deletable(&parent))
            {
                self.chrome.status_message = Some(message.to_string());
                return;
            }
        }
        // Other apps get a plain-text placeholder now and real files once
        // they are copied off the device; Drift pastes from the device.
        let names = items
            .iter()
            .map(|item| item.item.display_path())
            .collect::<Vec<_>>()
            .join("\n");
        cx.write_to_clipboard(ClipboardItem::new_string(names));
        self.operations_hub.pending_transfer = None;
        let sequence = clipboard_sequence();
        let started = sequence;
        let generation = self.locations.clipboard_generations.issue();
        self.locations.portable_clipboard = Some(PortableClipboard {
            generation,
            items: items.clone(),
            mode,
            sequence,
        });
        let verb = if mode == fs::TransferMode::Copy {
            "Copied"
        } else {
            "Cut"
        };
        self.chrome.status_message = Some(format!("{verb} {}", describe(&items)));
        let total: u64 = items.iter().map(|item| item.size).sum();
        if mode == fs::TransferMode::Move || total > STAGE_FOR_OTHER_APPS_LIMIT {
            return;
        }
        let devices = self.locations.devices.clone();
        cx.spawn(async move |this, cx| {
            let staged = cx
                .background_executor()
                .spawn(async move { stage_for_other_apps(devices.as_ref(), &items) })
                .await;
            let _ = this.update(cx, |this, cx| {
                let Ok(paths) = staged else {
                    return;
                };
                let current = staged_copy_is_current(
                    this.locations.portable_clipboard.as_ref(),
                    generation,
                    started,
                    clipboard_sequence(),
                );
                if current && !paths.is_empty() {
                    let status = this.chrome.status_message.clone();
                    this.set_file_clipboard_paths(fs::TransferMode::Copy, paths, cx);
                    this.chrome.status_message = status;
                    let sequence = clipboard_sequence();
                    if let Some(clipboard) = this.locations.portable_clipboard.as_mut() {
                        clipboard.sequence = sequence;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Device items Drift copied or cut, if the clipboard still holds them.
    pub(super) fn current_portable_clipboard(&self) -> Option<PortableClipboard> {
        self.locations
            .portable_clipboard
            .clone()
            .filter(|clipboard| clipboard.sequence == clipboard_sequence())
    }

    /// Paste into a PC folder from device items Drift copied. Returns false
    /// when the clipboard holds something else.
    pub(super) fn paste_portable_clipboard_into(&mut self, destination: PathBuf) -> bool {
        let Some(clipboard) = self.current_portable_clipboard() else {
            return false;
        };
        if clipboard.mode == fs::TransferMode::Move {
            self.locations.portable_clipboard = None;
        }
        self.queue_device_to_pc(clipboard.items, destination, clipboard.mode);
        true
    }

    fn paste_into_portable(&mut self, cx: &mut Context<Self>) {
        let Some(destination) = self.panel_portable_location(self.active) else {
            return;
        };
        if let Some(clipboard) = self.current_portable_clipboard() {
            if clipboard.mode == fs::TransferMode::Move {
                self.locations.portable_clipboard = None;
            }
            self.queue_portable_move_within(clipboard.items, destination, clipboard.mode);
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
        if paths.is_empty() {
            self.chrome.status_message = Some("The clipboard does not contain files".into());
            return;
        }
        let mode = fs::file_clipboard_state(&paths)
            .map(|(mode, _, _)| mode)
            .unwrap_or(fs::TransferMode::Copy);
        self.operations_hub.pending_transfer = None;
        self.queue_pc_to_device(paths, destination, mode);
    }

    /// A drop whose destination is a panel's own folder: a PC folder, or a
    /// device folder.
    pub(super) fn drop_into_panel(
        &mut self,
        id: PanelId,
        paths: Vec<PathBuf>,
        effect: drag_cue::DropEffect,
    ) {
        if let Some(destination) = self.panel_directory(id) {
            self.queue_drag_drop(paths, destination, effect);
            return;
        }
        let portable = take_dropped();
        let Some(folder) = self.panel_portable_location(id) else {
            return;
        };
        self.drop_on_portable_folder(folder, portable, paths, effect);
    }

    /// A drop onto a folder row inside a device panel. Device items and PC
    /// paths land in that folder, honoring the copy or move cue.
    pub(super) fn drop_into_portable_folder(
        &mut self,
        folder: PortableItemRef,
        paths: Vec<PathBuf>,
        effect: drag_cue::DropEffect,
    ) {
        let portable = take_dropped();
        self.drop_on_portable_folder(folder, portable, paths, effect);
    }

    fn drop_on_portable_folder(
        &mut self,
        folder: PortableItemRef,
        portable: Vec<PortableSource>,
        paths: Vec<PathBuf>,
        effect: drag_cue::DropEffect,
    ) {
        let mode = match effect {
            drag_cue::DropEffect::Move => fs::TransferMode::Move,
            drag_cue::DropEffect::Copy | drag_cue::DropEffect::Choose => fs::TransferMode::Copy,
            drag_cue::DropEffect::Shortcut => {
                self.chrome.status_message = Some(format!(
                    "Shortcuts can't be created on a {}",
                    portable_devices::place_word(&folder.device_id)
                ));
                return;
            }
        };
        if !portable.is_empty() {
            if mode == fs::TransferMode::Move
                && portable
                    .iter()
                    .any(|item| item.item.parent().as_ref() == Some(&folder))
            {
                return;
            }
            self.queue_portable_move_within(portable, folder, mode);
        } else if !paths.is_empty() {
            // Dragging in from the PC copies unless Shift asks for a move.
            let mode = if effect == drag_cue::DropEffect::Move
                && paths.iter().all(|path| !archives::is_member(path))
            {
                mode
            } else {
                fs::TransferMode::Copy
            };
            self.queue_pc_to_device(paths, folder, mode);
        }
    }

    /// A drop of device items onto a PC folder. Returns false when the drop
    /// carried no device items.
    pub(super) fn drop_portable_items(
        &mut self,
        portable: Vec<PortableSource>,
        destination: &Path,
        effect: drag_cue::DropEffect,
    ) -> bool {
        if portable.is_empty() {
            return false;
        }
        if effect == drag_cue::DropEffect::Shortcut {
            self.chrome.status_message = Some(format!(
                "Shortcuts to {} items aren't supported",
                portable_devices::place_word(&portable[0].item.device_id)
            ));
            return true;
        }
        // Leaving a device always copies, like leaving another drive. Cut and
        // paste, or Move to the other panel, moves.
        self.queue_device_to_pc(portable, destination.to_path_buf(), fs::TransferMode::Copy);
        true
    }

    /// What the panel should say while a device location shows no rows.
    pub(super) fn portable_empty_state(
        &self,
        id: PanelId,
    ) -> Option<(String, Option<&'static str>)> {
        let panel = self.panels.get(&id)?;
        let location = portable_devices::parse_location_key(&panel.current)?;
        // Rows hidden by filters get the ordinary "No items match" message
        // with its Clear filters button.
        if panel.has_visible_entries(&self.datasets)
            || self
                .datasets
                .get(&panel.current)
                .is_some_and(|rows| !rows.is_empty())
        {
            return None;
        }
        let device = &location.device_name;
        let server = crate::webdav::is_server_device(&location.device_id);
        Some(match self.locations.portable_device_worker.location_state(&panel.current) {
            LocationState::Loading if server => (
                format!("Reading {} from {device}…", location.name),
                None,
            ),
            LocationState::Loading => (format!("Reading {}…", location.name), None),
            LocationState::Ready => ("This folder is empty.".to_string(), None),
            LocationState::NoStorage if server => (
                format!("{device} lists no folders to open."),
                Some("Retry"),
            ),
            LocationState::NoStorage => (
                format!(
                    "{device} isn't sharing its files. Unlock it, then choose File transfer in its USB notification."
                ),
                Some("Retry"),
            ),
            LocationState::Failed(error) => (error, Some("Retry")),
            LocationState::SignInRequired(error) => (error, Some("Sign in again")),
            LocationState::Disconnected if server => (
                format!("{device} was removed from Drift. Add it again, or go back to This PC."),
                Some("This PC"),
            ),
            LocationState::Disconnected => (
                format!("{device} is disconnected. Reconnect it, or go back to This PC."),
                Some("This PC"),
            ),
        })
    }

    pub(super) fn portable_empty_state_action(
        &mut self,
        id: PanelId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(key) = self.panels.get(&id).map(|panel| panel.current.clone()) else {
            return;
        };
        match self.locations.portable_device_worker.location_state(&key) {
            LocationState::Disconnected => self.panel_navigate(id, "This PC", cx),
            LocationState::SignInRequired(_) => {
                let account = portable_devices::parse_location_key(&key).and_then(|location| {
                    self.servers.manager.account_for_device(&location.device_id)
                });
                match account {
                    Some(account) => self.open_add_server(Some(account), window, cx),
                    None => self.open_add_server(None, window, cx),
                }
            }
            _ => {
                self.locations.portable_device_worker.request_discovery();
                self.locations.portable_device_worker.reload(&key);
            }
        }
        cx.notify();
    }
}

/// Commands that work in a device folder as they do anywhere: navigation,
/// views, selection, panels and history.
fn portable_location_allows_action(id: &str) -> bool {
    !(id.starts_with("file.") || id.starts_with("rename."))
        || matches!(id, "file.undo" | "file.redo")
}

/// What a permanent delete of device or server items means for the user.
fn delete_consequence(on_server: bool) -> &'static str {
    if on_server {
        "Drift can't undo this. If the server keeps deleted files, you can restore from there."
    } else {
        "Devices have no Recycle Bin, so this can't be undone."
    }
}

#[cfg(test)]
mod tests {
    use super::{staged_copy_is_current, ClipboardGeneration, PortableClipboard};
    use crate::fs::TransferMode;

    #[test]
    fn delete_consequence_says_where_a_deleted_item_can_still_be_found() {
        assert!(super::delete_consequence(true).contains("If the server keeps deleted files"));
        assert!(super::delete_consequence(false).contains("Devices have no Recycle Bin"));
    }

    fn generation(id: u64) -> ClipboardGeneration {
        ClipboardGeneration::from(id)
    }

    fn clipboard(generation: u64, sequence: u32) -> PortableClipboard {
        PortableClipboard {
            items: Vec::new(),
            mode: TransferMode::Copy,
            sequence,
            generation: self::generation(generation),
        }
    }

    #[test]
    fn staged_files_reach_the_clipboard_only_for_the_copy_that_staged_them() {
        // Copy A (generation 1) started at sequence 10.
        assert!(staged_copy_is_current(
            Some(&clipboard(1, 10)),
            generation(1),
            10,
            10
        ));
        // A later Cut of B, even at the same sequence number, wins.
        assert!(!staged_copy_is_current(
            Some(&clipboard(2, 10)),
            generation(1),
            10,
            10
        ));
        // Something else was copied in another app.
        assert!(!staged_copy_is_current(
            Some(&clipboard(1, 10)),
            generation(1),
            10,
            11
        ));
        assert!(!staged_copy_is_current(None, generation(1), 10, 10));
    }
}

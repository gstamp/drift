//! The file-operation lifecycle. A window asks for an operation; this module
//! decides what the job is called, how it is identified, which sources it
//! takes, and what work runs. Placement on screen stays with the window.
use crate::{archives, file_history, file_operations, fs, operation_jobs, operation_recovery};
use std::path::{Path, PathBuf};

/// Where a transfer lands. Device destinations are not transfers here: they
/// run as device jobs with their own work.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum TransferTarget {
    Folder(PathBuf),
    /// A duplicate, written beside each source.
    SourceParents,
}

impl TransferTarget {
    fn destination(&self) -> operation_recovery::TransferDestination {
        match self {
            Self::Folder(folder) => operation_recovery::TransferDestination::Folder(folder.clone()),
            Self::SourceParents => operation_recovery::TransferDestination::SourceParents,
        }
    }
}

/// A copy, move, or duplicate the user asked for.
pub(super) struct TransferRequest {
    pub(super) paths: Vec<PathBuf>,
    pub(super) target: TransferTarget,
    pub(super) mode: fs::TransferMode,
    /// The pending-transfer generation this request answers, if any.
    pub(super) pending_generation: Option<u64>,
    /// The system clipboard entry a completed move must clear.
    pub(super) completed_move_clipboard: Option<(Vec<PathBuf>, u32)>,
    /// A drop from outside the window: re-check the sources before moving them.
    pub(super) validate_drop: bool,
}

/// Where a job's card appears, and the phrase that says where its work happens.
pub(super) enum Placement {
    /// "to {folder}": the card belongs with the destination.
    To(PathBuf),
    /// "in {folder}": the card belongs with the folder the work happens in.
    In(PathBuf),
    /// "from {folder}": the card belongs with the folder the items came from.
    From(PathBuf),
    /// "beside the originals": a duplicate's card belongs with its sources.
    BesideSources,
    /// Work with no folder: the card's detail is this text, if any.
    Detail(String),
}

/// The parent folder of the first path, which is where a card is placed.
pub(super) fn first_parent(paths: &[PathBuf]) -> Option<&Path> {
    paths.first().and_then(|path| path.parent())
}

/// Everything the window needs to queue a job, with no window state.
pub(super) struct PreparedJob {
    pub(super) title: String,
    /// Repeats with the same key are refused. `None` means every submission runs.
    pub(super) key: Option<u64>,
    pub(super) sources: Vec<PathBuf>,
    pub(super) takes_sources: bool,
    pub(super) placement: Placement,
    pub(super) work: operation_jobs::Work,
}

impl TransferRequest {
    /// Turn the request into a job. Repeats are recognised by `key`, so the
    /// same transfer however it was started (paste, drop, retry) keys alike.
    pub(super) fn prepare(self) -> PreparedJob {
        let destination = self.target.destination();
        let key = transfer_key(self.mode, &self.paths, &destination);
        let (title, takes_sources, placement) = match &self.target {
            TransferTarget::Folder(folder) => (
                transfer_title(self.mode, &self.paths),
                self.mode == fs::TransferMode::Move,
                Placement::To(folder.clone()),
            ),
            TransferTarget::SourceParents => (
                format!(
                    "Duplicating {}",
                    operation_jobs::describe_items(&self.paths, "item")
                ),
                false,
                Placement::BesideSources,
            ),
        };
        let sources = self.paths.clone();
        let work = self.work(destination);
        PreparedJob {
            title,
            key: Some(key),
            sources,
            takes_sources,
            placement,
            work,
        }
    }

    fn work(self, destination: operation_recovery::TransferDestination) -> operation_jobs::Work {
        Box::new(move || {
            if self.validate_drop {
                let TransferTarget::Folder(folder) = self.target else {
                    return file_operations::Completion::message(
                        "The drop would not change any paths",
                    );
                };
                return match crate::operation_lifecycle::validated_drag_sources(self.paths, &folder)
                {
                    Ok(paths) if !paths.is_empty() => file_operations::run_transfer(
                        paths,
                        operation_recovery::TransferDestination::Folder(folder),
                        self.mode,
                        None,
                        None,
                    ),
                    Ok(_) => {
                        file_operations::Completion::message("The drop would not change any paths")
                    }
                    Err(message) => {
                        file_operations::Completion::message(message.message().to_string())
                    }
                };
            }
            file_operations::run_transfer(
                self.paths,
                destination,
                self.mode,
                self.completed_move_clipboard,
                self.pending_generation,
            )
        })
    }
}

/// "Copying 3 items" / "Moving report.pdf".
fn transfer_title(mode: fs::TransferMode, paths: &[PathBuf]) -> String {
    let items = operation_jobs::describe_items(paths, "item");
    match mode {
        fs::TransferMode::Copy => format!("Copying {items}"),
        fs::TransferMode::Move => format!("Moving {items}"),
    }
}

/// One key for a transfer however it was started (paste, drop, retry), so a
/// repeat is recognised.
fn transfer_key(
    mode: fs::TransferMode,
    paths: &[PathBuf],
    destination: &operation_recovery::TransferDestination,
) -> u64 {
    operation_jobs::job_key(("transfer", mode, paths, destination))
}

pub(crate) fn validated_drag_sources(
    paths: Vec<PathBuf>,
    destination: &Path,
) -> Result<Vec<PathBuf>, crate::fs::FsError> {
    if !destination.is_dir() {
        return Err("Drop target is not an available folder".into());
    }
    let destination_real = destination.canonicalize().ok();
    let mut accepted = Vec::with_capacity(paths.len());
    for source in paths {
        if source.is_dir() && transfer_destination_is_within_source(&source, destination) {
            return Err(format!(
                "Cannot transfer a folder into itself or one of its descendants: {}",
                source.display()
            )
            .into());
        }
        if source.parent().is_some_and(|parent| {
            parent == destination
                || destination_real
                    .as_ref()
                    .is_some_and(|real| parent.canonicalize().ok().as_ref() == Some(real))
        }) {
            continue;
        }
        accepted.push(source);
    }
    Ok(accepted)
}

pub(crate) fn transfer_destination_is_within_source(source: &Path, destination: &Path) -> bool {
    let source = source
        .canonicalize()
        .unwrap_or_else(|_| source.to_path_buf());
    let destination = destination
        .canonicalize()
        .unwrap_or_else(|_| destination.to_path_buf());
    let source = source.to_string_lossy().replace('\\', "/");
    let destination = destination.to_string_lossy().replace('\\', "/");
    #[cfg(windows)]
    let (source, destination) = (source.to_lowercase(), destination.to_lowercase());
    let source = source.trim_end_matches('/');
    destination == source
        || destination
            .strip_prefix(source)
            .is_some_and(|suffix| suffix.starts_with('/'))
}

/// Where work in `folder` is shown: the card belongs with that folder, if any.
fn in_placement(folder: Option<&Path>) -> Placement {
    folder.map_or_else(
        || Placement::Detail(String::new()),
        |folder| Placement::In(folder.to_path_buf()),
    )
}

/// Move the selection to the Recycle Bin. An empty selection queues nothing.
pub(super) fn prepare_delete(paths: Vec<PathBuf>) -> Option<PreparedJob> {
    if paths.is_empty() {
        return None;
    }
    let title = format!(
        "Moving {} to the Recycle Bin",
        operation_jobs::describe_items(&paths, "item")
    );
    let placement = match first_parent(&paths) {
        Some(folder) => Placement::From(folder.to_path_buf()),
        None => Placement::Detail(String::new()),
    };
    let key = operation_jobs::job_key(("recycle", &paths));
    let sources = paths.clone();
    Some(PreparedJob {
        title,
        key: Some(key),
        sources,
        takes_sources: true,
        placement,
        work: Box::new(move || file_operations::delete_to_recycle_bin(paths)),
    })
}

/// Permanently delete paths the user has already confirmed. `known_items`
/// counts everything they hold when the listing already knows.
pub(super) fn prepare_permanent_delete(
    paths: Vec<PathBuf>,
    known_items: Option<u64>,
) -> Option<PreparedJob> {
    if paths.is_empty() {
        return None;
    }
    let title = format!(
        "Permanently deleting {}",
        operation_jobs::describe_items(&paths, "item")
    );
    let placement = match first_parent(&paths) {
        Some(folder) => Placement::From(folder.to_path_buf()),
        None => Placement::Detail(String::new()),
    };
    let key = operation_jobs::job_key(("permanent-delete", &paths));
    let sources = paths.clone();
    Some(PreparedJob {
        title,
        key: Some(key),
        sources,
        takes_sources: true,
        placement,
        work: Box::new(move || file_operations::permanently_delete(paths, known_items)),
    })
}

/// Extract zip archives beside themselves, or into their own folders.
pub(super) fn prepare_extract(
    archives: Vec<PathBuf>,
    into_folder: bool,
) -> Result<PreparedJob, &'static str> {
    if archives.is_empty() {
        return Err("Select one or more zip archives first");
    }
    let title = format!(
        "Extracting {}",
        operation_jobs::describe_items(&archives, "archive")
    );
    let placement = in_placement(first_parent(&archives));
    let key = operation_jobs::job_key(("extract", into_folder, &archives));
    let sources = archives.clone();
    Ok(PreparedJob {
        title,
        key: Some(key),
        sources,
        takes_sources: false,
        placement,
        work: Box::new(move || file_operations::extract_archives(archives, into_folder)),
    })
}

/// Compress the selection into a new zip beside it. Refusals are the message
/// the user should see.
pub(super) fn prepare_compress(paths: Vec<PathBuf>) -> Result<PreparedJob, &'static str> {
    if paths.is_empty() {
        return Err("Select files or folders to compress");
    }
    if archives::refuse_mutation(&paths, &[]).is_some() {
        return Err(archives::READ_ONLY_MESSAGE);
    }
    if paths.iter().any(|path| fs::is_recycle_bin_path(path)) {
        return Err("Restore items from the Recycle Bin first");
    }
    let title = format!(
        "Compressing {}",
        operation_jobs::describe_items(&paths, "item")
    );
    let placement = in_placement(first_parent(&paths));
    let key = operation_jobs::job_key(("compress", &paths));
    let sources = paths.clone();
    Ok(PreparedJob {
        title,
        key: Some(key),
        sources,
        takes_sources: false,
        placement,
        work: Box::new(move || file_operations::compress_to_zip(paths)),
    })
}

/// Create shortcuts to dropped items inside a folder. An empty drop queues nothing.
pub(super) fn prepare_shortcuts(paths: Vec<PathBuf>, destination: PathBuf) -> Option<PreparedJob> {
    if paths.is_empty() {
        return None;
    }
    let title = format!(
        "Creating shortcuts to {}",
        operation_jobs::describe_items(&paths, "item")
    );
    let key = operation_jobs::job_key(("shortcuts", &paths, &destination));
    let sources = paths.clone();
    let placement = Placement::In(destination.clone());
    Some(PreparedJob {
        title,
        key: Some(key),
        sources,
        takes_sources: false,
        placement,
        work: Box::new(move || {
            if destination.is_dir() {
                file_operations::create_shortcuts(paths, destination)
            } else {
                file_operations::Completion::message("Drop target is not an available folder")
            }
        }),
    })
}

/// Restore the given Recycle Bin items, or the whole bin when `ids` is `None`.
pub(super) fn prepare_restore(ids: Option<Vec<PathBuf>>) -> PreparedJob {
    let title = match ids.as_deref() {
        Some(ids) if ids.len() == 1 => "Restoring 1 item".to_string(),
        Some(ids) => format!("Restoring {} items", ids.len()),
        None => "Restoring the Recycle Bin".to_string(),
    };
    let key = operation_jobs::job_key(("restore", &ids));
    PreparedJob {
        title,
        key: Some(key),
        sources: Vec::new(),
        takes_sources: false,
        placement: Placement::Detail("from the Recycle Bin".into()),
        work: Box::new(move || file_operations::restore_recycle_bin(ids)),
    }
}

/// Undo or redo one history entry. History jobs are not deduplicated.
pub(super) fn prepare_history(
    entry: file_history::FileHistoryEntry,
    direction: file_history::HistoryDirection,
    devices: std::sync::Arc<dyn crate::portable_devices::PortableBackend>,
) -> PreparedJob {
    let verb = match direction {
        file_history::HistoryDirection::Undo => "Undoing",
        file_history::HistoryDirection::Redo => "Redoing",
    };
    PreparedJob {
        title: format!("{verb} {}", entry.label),
        key: None,
        sources: Vec::new(),
        takes_sources: false,
        placement: Placement::Detail(String::new()),
        work: Box::new(move || file_operations::apply_history(entry, direction, devices)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn request(target: TransferTarget, mode: fs::TransferMode) -> TransferRequest {
        TransferRequest {
            paths: vec![
                PathBuf::from(r"C:\src\a.txt"),
                PathBuf::from(r"C:\src\b.txt"),
            ],
            target,
            mode,
            pending_generation: None,
            completed_move_clipboard: None,
            validate_drop: false,
        }
    }

    #[test]
    fn transfers_place_and_take_sources_by_target_and_mode() {
        let job = request(
            TransferTarget::Folder(PathBuf::from(r"C:\Backup")),
            fs::TransferMode::Move,
        )
        .prepare();
        assert_eq!(job.title, "Moving 2 items");
        assert!(job.takes_sources);
        assert_eq!(job.sources.len(), 2);
        assert!(
            matches!(job.placement, Placement::To(ref folder) if folder == Path::new(r"C:\Backup"))
        );

        let job = request(
            TransferTarget::Folder(PathBuf::from(r"C:\Backup")),
            fs::TransferMode::Copy,
        )
        .prepare();
        assert_eq!(job.title, "Copying 2 items");
        assert!(!job.takes_sources);

        let job = request(TransferTarget::SourceParents, fs::TransferMode::Copy).prepare();
        assert_eq!(job.title, "Duplicating 2 items");
        assert!(!job.takes_sources);
        assert!(matches!(job.placement, Placement::BesideSources));
    }

    #[test]
    fn transfer_keys_match_by_destination_however_they_were_started() {
        let target = TransferTarget::Folder(PathBuf::from(r"C:\Backup"));
        let pasted = request(target.clone(), fs::TransferMode::Move).prepare();
        let mut dropped = request(target, fs::TransferMode::Move);
        dropped.validate_drop = true;
        assert_eq!(pasted.key, dropped.prepare().key);

        let a = request(
            TransferTarget::Folder(PathBuf::from(r"C:\Backup")),
            fs::TransferMode::Copy,
        )
        .prepare();
        let b = request(
            TransferTarget::Folder(PathBuf::from(r"D:\Archive")),
            fs::TransferMode::Copy,
        )
        .prepare();
        assert_ne!(a.key, b.key);
    }
}

#[cfg(test)]
mod prepare_tests {
    use super::*;

    fn two_files() -> Vec<PathBuf> {
        vec![
            PathBuf::from(r"C:\src\a.txt"),
            PathBuf::from(r"C:\src\b.txt"),
        ]
    }

    #[test]
    fn delete_and_shortcut_jobs_take_and_place_their_sources() {
        let job = prepare_delete(two_files()).expect("a selection queues a job");
        assert_eq!(job.title, "Moving 2 items to the Recycle Bin");
        assert!(job.takes_sources);
        assert_eq!(job.sources.len(), 2);
        assert!(
            matches!(job.placement, Placement::From(ref folder) if folder == Path::new(r"C:\src"))
        );
        assert!(job.key.is_some());
        assert!(prepare_delete(Vec::new()).is_none());

        assert!(prepare_shortcuts(Vec::new(), PathBuf::from(r"C:\Desk")).is_none());
        let job = prepare_shortcuts(two_files(), PathBuf::from(r"C:\Desk")).unwrap();
        assert_eq!(job.title, "Creating shortcuts to 2 items");
        assert!(!job.takes_sources);
        assert!(
            matches!(job.placement, Placement::In(ref folder) if folder == Path::new(r"C:\Desk"))
        );
    }

    #[test]
    fn extract_and_compress_refuse_empty_or_recycle_bin_selections() {
        let refused = prepare_extract(Vec::new(), false).err();
        assert_eq!(refused, Some("Select one or more zip archives first"));

        assert_eq!(
            prepare_compress(Vec::new()).err(),
            Some("Select files or folders to compress")
        );
        let bin = vec![PathBuf::from(fs::RECYCLE_BIN_PATH)];
        assert_eq!(
            prepare_compress(bin).err(),
            Some("Restore items from the Recycle Bin first")
        );
    }

    #[test]
    fn extract_compress_and_restore_place_by_mode_and_key() {
        let beside = prepare_extract(vec![PathBuf::from(r"C:\src\pack.zip")], false).unwrap();
        let into = prepare_extract(vec![PathBuf::from(r"C:\src\pack.zip")], true).unwrap();
        assert_eq!(beside.title, "Extracting pack.zip");
        assert!(!beside.takes_sources);
        assert!(
            matches!(beside.placement, Placement::In(ref folder) if folder == Path::new(r"C:\src"))
        );
        assert_ne!(beside.key, into.key);

        let job = prepare_compress(two_files()).unwrap();
        assert_eq!(job.title, "Compressing 2 items");
        assert!(
            matches!(job.placement, Placement::In(ref folder) if folder == Path::new(r"C:\src"))
        );

        let one = prepare_restore(Some(vec![PathBuf::from("$R1")]));
        assert_eq!(one.title, "Restoring 1 item");
        let two = prepare_restore(Some(two_files()));
        assert_eq!(two.title, "Restoring 2 items");
        let bin = prepare_restore(None);
        assert_eq!(bin.title, "Restoring the Recycle Bin");
        assert!(
            matches!(bin.placement, Placement::Detail(ref text) if text == "from the Recycle Bin")
        );
        assert_ne!(one.key, bin.key);
    }
}

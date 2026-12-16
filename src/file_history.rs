//! Session-scoped undo and redo for Drift file operations.
use crate::{
    fs::{self, TransferMode},
    ids::IdGen,
    operation_impact::MutationImpact,
};
use std::path::{Path, PathBuf};

const HISTORY_LIMIT: usize = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MoveKind {
    Transfer,
    Rename,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum FileHistoryItem {
    Move {
        from: PathBuf,
        to: PathBuf,
        kind: MoveKind,
    },
    Recycle {
        path: PathBuf,
        recycle_id: Option<PathBuf>,
        /// True when the original operation moves the path into the Recycle Bin.
        forward_to_bin: bool,
    },
    /// A change on a phone or camera.
    Portable(Box<crate::portable_transfer::PortableChange>),
}

/// Identifies a recorded history entry. Issued by [`FileOperationHistory`]
/// when the entry is recorded (P3.7).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct HistoryId(u64);

impl From<u64> for HistoryId {
    fn from(id: u64) -> Self {
        Self(id)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FileHistoryEntry {
    /// [`HistoryId::default`] until the history records the entry. Only
    /// recorded entries sit in the stacks, so this value is never matched.
    pub id: HistoryId,
    pub label: String,
    pub items: Vec<FileHistoryItem>,
    /// True means the item's original operation is currently applied.
    pub applied: Vec<bool>,
}

impl FileHistoryEntry {
    pub fn new(
        label: impl Into<String>,
        items: Vec<FileHistoryItem>,
        applied: bool,
    ) -> Option<Self> {
        if items.is_empty() {
            return None;
        }
        let label = label.into();
        Some(Self {
            id: HistoryId::default(),
            label,
            applied: vec![applied; items.len()],
            items,
        })
    }

    fn all_applied(&self) -> bool {
        self.applied.iter().all(|applied| *applied)
    }

    fn all_undone(&self) -> bool {
        self.applied.iter().all(|applied| !*applied)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HistoryDirection {
    Undo,
    Redo,
}

#[derive(Clone, Debug)]
pub(crate) struct FileHistoryUpdate {
    pub direction: HistoryDirection,
    pub entry: FileHistoryEntry,
    pub completed: usize,
    pub errors: Vec<String>,
    pub mutation_impact: MutationImpact,
}

#[derive(Default)]
pub(crate) struct FileOperationHistory {
    undo: Vec<FileHistoryEntry>,
    redo: Vec<FileHistoryEntry>,
    ids: IdGen<HistoryId>,
}

impl FileOperationHistory {
    /// Stores the entry as the newest undo step and returns its ID.
    pub fn record(&mut self, mut entry: FileHistoryEntry) -> HistoryId {
        entry.id = self.ids.issue();
        let id = entry.id;
        // A partially completed undo or redo has already changed some paths.
        // Start a fresh history after the next user operation instead of
        // allowing a later command to replay stale assumptions.
        if self
            .undo
            .iter()
            .chain(&self.redo)
            .any(|entry| !entry.all_applied() && !entry.all_undone())
        {
            self.undo.clear();
            self.redo.clear();
        }
        self.redo.clear();
        self.undo.push(entry);
        if self.undo.len() > HISTORY_LIMIT {
            self.undo.remove(0);
        }
        id
    }

    /// The entry Undo would apply next. A job row offers Undo only while its
    /// own entry is this one.
    pub fn newest_undo_id(&self) -> Option<HistoryId> {
        self.undo.last().map(|entry| entry.id)
    }

    pub fn next(&self, direction: HistoryDirection) -> Option<FileHistoryEntry> {
        match direction {
            HistoryDirection::Undo => self.undo.last().cloned(),
            HistoryDirection::Redo => self.redo.last().cloned(),
        }
    }

    pub fn complete(&mut self, update: FileHistoryUpdate) {
        let (source, destination) = match update.direction {
            HistoryDirection::Undo => (&mut self.undo, &mut self.redo),
            HistoryDirection::Redo => (&mut self.redo, &mut self.undo),
        };
        let Some(top) = source.last_mut().filter(|top| top.id == update.entry.id) else {
            return;
        };
        *top = update.entry;
        let finished = match update.direction {
            HistoryDirection::Undo => top.all_undone(),
            HistoryDirection::Redo => top.all_applied(),
        };
        if finished {
            if let Some(entry) = source.pop() {
                destination.push(entry);
            }
        }
    }
}

pub(crate) fn apply(
    entry: &FileHistoryEntry,
    direction: HistoryDirection,
    devices: &dyn crate::portable_devices::PortableBackend,
) -> FileHistoryUpdate {
    let mut entry = entry.clone();
    let redo = direction == HistoryDirection::Redo;
    let mut completed = 0;
    let mut errors = Vec::new();
    let mut mutation_impact = MutationImpact::NoChange;

    for (index, item) in entry.items.clone().into_iter().enumerate() {
        if entry.applied[index] == redo {
            continue;
        }
        match apply_item(&item, redo, devices) {
            Ok((updated_item, item_impact)) => {
                entry.items[index] = updated_item;
                entry.applied[index] = redo;
                completed += 1;
                mutation_impact = mutation_impact.merge(item_impact);
            }
            Err(error) => {
                errors.push(error.message);
                mutation_impact = mutation_impact.merge(*error.mutation_impact);
            }
        }
    }

    FileHistoryUpdate {
        direction,
        entry,
        completed,
        errors,
        mutation_impact,
    }
}

struct ApplyItemError {
    message: String,
    mutation_impact: Box<MutationImpact>,
}

impl ApplyItemError {
    fn no_change(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            mutation_impact: Box::new(MutationImpact::NoChange),
        }
    }
}

fn apply_item(
    item: &FileHistoryItem,
    redo: bool,
    devices: &dyn crate::portable_devices::PortableBackend,
) -> Result<(FileHistoryItem, MutationImpact), ApplyItemError> {
    match item {
        FileHistoryItem::Portable(change) => {
            crate::portable_transfer::apply_change(devices, change, redo)
                .map_err(|error| ApplyItemError::no_change(error.message))?;
            for folder in change.folders() {
                devices.note_changed(&folder);
            }
            Ok((item.clone(), MutationImpact::NoChange))
        }
        FileHistoryItem::Move { from, to, kind } => {
            let (source, target) = if redo { (from, to) } else { (to, from) };
            ensure_move_is_safe(source, target)
                .map_err(|error| ApplyItemError::no_change(error.message().to_string()))?;
            match kind {
                MoveKind::Rename => fs::rename_no_replace(source, target)
                    .map_err(|error| ApplyItemError::no_change(error.to_string())),
                MoveKind::Transfer => {
                    let destination = target.parent().ok_or_else(|| {
                        ApplyItemError::no_change("The destination has no parent folder")
                    })?;
                    let report = fs::transfer_paths(
                        std::slice::from_ref(source),
                        destination,
                        TransferMode::Move,
                    );
                    let reported_move = report.completed_items.iter().any(|(from, to)| {
                        fs::rename_paths_equal(from, source) && fs::rename_paths_equal(to, target)
                    });
                    if report.completed == 1 && report.completed_items.len() == 1 && reported_move {
                        Ok(())
                    } else {
                        let impact = if report.completed == 0
                            && report.completed_items.is_empty()
                            && report.uncertain_paths.is_empty()
                            && report.operation_error.is_none()
                        {
                            MutationImpact::NoChange
                        } else if report.completed_items.len() == 1 && reported_move {
                            MutationImpact::from_changed_paths(
                                [source.clone(), target.clone()],
                                [(source.clone(), target.clone())],
                            )
                        } else {
                            MutationImpact::Unknown
                        };
                        Err(ApplyItemError {
                            message: report.message("Move"),
                            mutation_impact: Box::new(impact),
                        })
                    }
                }
            }
            .map_err(|error| ApplyItemError {
                message: format!(
                    "Could not move {} to {}: {}",
                    source.display(),
                    target.display(),
                    error.message
                ),
                mutation_impact: error.mutation_impact,
            })?;
            Ok((
                item.clone(),
                MutationImpact::from_changed_paths(
                    [source.clone(), target.clone()],
                    [(source.clone(), target.clone())],
                ),
            ))
        }
        FileHistoryItem::Recycle {
            path,
            recycle_id,
            forward_to_bin,
        } => {
            let to_bin = if redo {
                *forward_to_bin
            } else {
                !*forward_to_bin
            };
            if to_bin {
                let (id, impact) = recycle_path(path)?;
                Ok((
                    FileHistoryItem::Recycle {
                        path: path.clone(),
                        recycle_id: Some(id),
                        forward_to_bin: *forward_to_bin,
                    },
                    impact,
                ))
            } else {
                let id = recycle_id.as_ref().ok_or_else(|| {
                    ApplyItemError::no_change(format!(
                        "Recycle Bin record for {} is unavailable",
                        path.display()
                    ))
                })?;
                ensure_path_is_absent(path)
                    .map_err(|error| ApplyItemError::no_change(error.message().to_string()))?;
                let report = fs::restore_recycle_bin_items(std::slice::from_ref(id));
                let reported_path = report
                    .completed_items
                    .iter()
                    .find(|(reported_id, _)| fs::rename_paths_equal(reported_id, id))
                    .map(|(_, destination)| destination.as_path());
                let impact = restore_report_impact(&report);
                if report.completed != 1
                    || report.completed_items.len() != 1
                    || reported_path.is_none_or(|destination| {
                        !fs::rename_paths_equal(destination, path)
                            || std::fs::symlink_metadata(destination).is_err()
                    })
                {
                    return Err(ApplyItemError {
                        message: report.message("Restore"),
                        mutation_impact: Box::new(impact),
                    });
                }
                Ok((
                    FileHistoryItem::Recycle {
                        path: path.clone(),
                        recycle_id: None,
                        forward_to_bin: *forward_to_bin,
                    },
                    recycle_change_impact(path),
                ))
            }
        }
    }
}

fn ensure_move_is_safe(source: &Path, target: &Path) -> Result<(), crate::fs::FsError> {
    match std::fs::symlink_metadata(source) {
        Ok(_) => {}
        Err(error) => return Err(format!("{} is unavailable: {error}", source.display()).into()),
    }
    if fs::rename_paths_equal(source, target) {
        return Ok(());
    }
    match std::fs::symlink_metadata(target) {
        Ok(_) => Err(format!(
            "Cannot move {} because {} already exists",
            source.display(),
            target.display()
        )
        .into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("Could not inspect {}: {error}", target.display()).into()),
    }
}

fn ensure_path_is_absent(path: &Path) -> Result<(), crate::fs::FsError> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => Err(format!(
            "Cannot restore {} because that path already exists",
            path.display()
        )
        .into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("Could not inspect {}: {error}", path.display()).into()),
    }
}

fn recycle_path(path: &Path) -> Result<(PathBuf, MutationImpact), ApplyItemError> {
    let before = fs::read_recycle_bin().map_err(|error| {
        ApplyItemError::no_change(format!("Could not inspect the Recycle Bin: {error}"))
    })?;
    let known_ids = before
        .into_iter()
        .map(|item| item.id)
        .collect::<std::collections::HashSet<_>>();
    let path_buf = path.to_path_buf();
    let report = fs::delete_to_recycle_bin(std::slice::from_ref(&path_buf));
    let confirmed_removed = report.completed == 1
        && report.completed_paths.len() == 1
        && fs::rename_paths_equal(&report.completed_paths[0], path)
        && report.uncertain_paths.is_empty();
    if !confirmed_removed {
        let impact = if report.completed == 0 && report.completed_paths.is_empty() {
            if report.uncertain_paths.is_empty() {
                MutationImpact::NoChange
            } else {
                MutationImpact::Unknown
            }
        } else if report.completed_paths.len() == report.completed
            && report.completed_paths.len() == 1
            && fs::rename_paths_equal(&report.completed_paths[0], path)
            && report.uncertain_paths.is_empty()
        {
            recycle_change_impact(path)
        } else {
            MutationImpact::Unknown
        };
        return Err(ApplyItemError {
            message: report.message("Moved to Recycle Bin"),
            mutation_impact: Box::new(impact),
        });
    }
    let impact = recycle_change_impact(path);
    let items = fs::read_recycle_bin().map_err(|error| ApplyItemError {
        message: format!("Could not identify the Recycle Bin item: {error}"),
        mutation_impact: Box::new(impact.clone()),
    })?;
    items
        .into_iter()
        .find(|item| {
            !known_ids.contains(&item.id)
                && fs::rename_paths_equal(&recycle_item_original_path(item), path)
        })
        .map(|item| (item.id, impact.clone()))
        .ok_or_else(|| ApplyItemError {
            message: format!(
                "Could not identify the Recycle Bin copy of {}",
                path.display()
            ),
            mutation_impact: Box::new(impact),
        })
}

fn recycle_change_impact(path: &Path) -> MutationImpact {
    MutationImpact::from_changed_paths([path.to_path_buf()], [])
        .with_location(PathBuf::from(fs::RECYCLE_BIN_PATH))
        .with_subtree_root(path.to_path_buf())
}

fn restore_report_impact(report: &fs::OperationReport) -> MutationImpact {
    if !report.uncertain_paths.is_empty() {
        return MutationImpact::Unknown;
    }
    if report.completed == 0
        && report.completed_items.is_empty()
        && report.uncertain_paths.is_empty()
    {
        return if report.operation_error.is_none() {
            MutationImpact::NoChange
        } else {
            MutationImpact::Unknown
        };
    }
    if report.completed_items.len() != report.completed {
        return MutationImpact::Unknown;
    }
    report
        .completed_items
        .iter()
        .fold(MutationImpact::NoChange, |impact, (_, destination)| {
            impact.merge(recycle_change_impact(destination))
        })
}

fn recycle_item_original_path(item: &fs::RecycleBinItem) -> PathBuf {
    PathBuf::from(&item.original_location).join(&item.name)
}

pub(crate) fn recycle_history_items(
    paths: &[PathBuf],
    before_ids: &std::collections::HashSet<PathBuf>,
    items: &[fs::RecycleBinItem],
) -> Vec<FileHistoryItem> {
    paths
        .iter()
        .filter_map(|path| {
            let item = items.iter().find(|item| {
                !before_ids.contains(&item.id)
                    && fs::rename_paths_equal(&recycle_item_original_path(item), path)
            })?;
            Some(FileHistoryItem::Recycle {
                path: path.clone(),
                recycle_id: Some(item.id.clone()),
                forward_to_bin: true,
            })
        })
        .collect()
}

pub(crate) fn transfer_history_items(
    items: &[(PathBuf, PathBuf)],
    mode: TransferMode,
) -> Vec<FileHistoryItem> {
    items
        .iter()
        .map(|(source, target)| match mode {
            TransferMode::Move => FileHistoryItem::Move {
                from: source.clone(),
                to: target.clone(),
                kind: MoveKind::Transfer,
            },
            TransferMode::Copy => FileHistoryItem::Recycle {
                path: target.clone(),
                recycle_id: None,
                forward_to_bin: false,
            },
        })
        .collect()
}

pub(crate) fn rename_history_items(items: &[(PathBuf, PathBuf)]) -> Vec<FileHistoryItem> {
    items
        .iter()
        .map(|(from, to)| FileHistoryItem::Move {
            from: from.clone(),
            to: to.clone(),
            kind: MoveKind::Rename,
        })
        .collect()
}

pub(crate) fn restored_history_items(items: &[(PathBuf, PathBuf)]) -> Vec<FileHistoryItem> {
    items
        .iter()
        .filter_map(|(recycle_id, path)| {
            std::fs::symlink_metadata(path).ok()?;
            Some(FileHistoryItem::Recycle {
                path: path.clone(),
                recycle_id: Some(recycle_id.clone()),
                forward_to_bin: false,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{
        apply, restore_report_impact, FileHistoryEntry, FileHistoryItem, FileOperationHistory,
        HistoryDirection, HistoryId, MoveKind,
    };
    use crate::fs;
    use crate::operation_impact::MutationImpact;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn recording_issues_ids_in_order_and_newest_undo_reports_the_last() {
        let item = || FileHistoryItem::Move {
            from: PathBuf::from("a.txt"),
            to: PathBuf::from("b.txt"),
            kind: MoveKind::Rename,
        };
        let mut history = FileOperationHistory::default();
        let first = FileHistoryEntry::new("First", vec![item()], true).unwrap();
        let second = FileHistoryEntry::new("Second", vec![item()], true).unwrap();
        assert_eq!(
            first.id,
            HistoryId::default(),
            "unrecorded entries have no ID"
        );
        let first_id = history.record(first);
        let second_id = history.record(second);
        assert_ne!(first_id, second_id);
        assert_eq!(history.newest_undo_id(), Some(second_id));
        assert_eq!(history.next(HistoryDirection::Undo).unwrap().id, second_id);
    }

    #[test]
    fn undo_and_redo_move_entries_between_stacks() {
        let mut history = FileOperationHistory::default();
        let entry = FileHistoryEntry::new(
            "Rename",
            vec![FileHistoryItem::Move {
                from: PathBuf::from("old.txt"),
                to: PathBuf::from("new.txt"),
                kind: MoveKind::Rename,
            }],
            true,
        )
        .unwrap();
        // The history issues the ID; updates must carry the recorded entry.
        let entry = FileHistoryEntry {
            id: history.record(entry.clone()),
            ..entry.clone()
        };
        let mut undone = entry.clone();
        undone.applied[0] = false;
        history.complete(super::FileHistoryUpdate {
            direction: HistoryDirection::Undo,
            entry: undone,
            completed: 1,
            errors: Vec::new(),
            mutation_impact: MutationImpact::NoChange,
        });
        assert_eq!(history.next(HistoryDirection::Undo), None);
        assert!(history.next(HistoryDirection::Redo).is_some());

        let mut redone = entry;
        redone.applied[0] = true;
        history.complete(super::FileHistoryUpdate {
            direction: HistoryDirection::Redo,
            entry: redone,
            completed: 1,
            errors: Vec::new(),
            mutation_impact: MutationImpact::NoChange,
        });
        assert!(history.next(HistoryDirection::Undo).is_some());
        assert_eq!(history.next(HistoryDirection::Redo), None);
    }

    #[test]
    fn restore_impact_tracks_known_destinations_and_unknown_batch_errors() {
        let destination = PathBuf::from(r"C:\Data\restored-folder");
        let known = restore_report_impact(&fs::OperationReport {
            completed: 1,
            completed_items: vec![(
                PathBuf::from(r"C:\$Recycle.Bin\item-id"),
                destination.clone(),
            )],
            ..Default::default()
        });
        assert!(known.locations().contains(&PathBuf::from(r"C:\Data")));
        assert!(known
            .locations()
            .contains(&PathBuf::from(fs::RECYCLE_BIN_PATH)));
        assert!(known.subtree_roots().contains(&destination));

        assert_eq!(
            restore_report_impact(&fs::OperationReport {
                operation_error: Some("malformed shell result".into()),
                ..Default::default()
            }),
            MutationImpact::Unknown
        );
    }

    #[test]
    fn partial_undo_tracks_each_item_without_claiming_the_batch_finished() {
        let mut history = FileOperationHistory::default();
        let entry = FileHistoryEntry::new(
            "Move",
            vec![
                FileHistoryItem::Move {
                    from: PathBuf::from("a"),
                    to: PathBuf::from("a2"),
                    kind: MoveKind::Transfer,
                },
                FileHistoryItem::Move {
                    from: PathBuf::from("b"),
                    to: PathBuf::from("b2"),
                    kind: MoveKind::Transfer,
                },
            ],
            true,
        )
        .unwrap();
        // The history issues the ID; updates must carry the recorded entry.
        let entry = FileHistoryEntry {
            id: history.record(entry.clone()),
            ..entry.clone()
        };
        let mut partial = entry.clone();
        partial.applied[0] = false;
        history.complete(super::FileHistoryUpdate {
            direction: HistoryDirection::Undo,
            entry: partial,
            completed: 1,
            errors: vec!["b is unavailable".into()],
            mutation_impact: MutationImpact::NoChange,
        });
        let current = history.next(HistoryDirection::Undo).unwrap();
        assert_eq!(current.applied, vec![false, true]);
        assert_eq!(history.next(HistoryDirection::Redo), None);
    }

    #[test]
    fn rename_history_roundtrips_a_real_file() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = crate::test_support::TestPath::new(
            std::env::temp_dir().join(format!("DriftHistoryRename-{stamp}")),
        );
        std::fs::create_dir_all(&root).unwrap();
        let from = root.join("before.txt");
        let to = root.join("after.txt");
        std::fs::write(&from, b"undo fixture").unwrap();
        fs::rename_no_replace(&from, &to).unwrap();

        let entry = FileHistoryEntry::new(
            "Rename",
            vec![FileHistoryItem::Move {
                from: from.clone(),
                to: to.clone(),
                kind: MoveKind::Rename,
            }],
            true,
        )
        .unwrap();
        let undone = apply(
            &entry,
            HistoryDirection::Undo,
            &*crate::portable_devices::default_backend(),
        );
        assert_eq!(undone.completed, 1, "{:?}", undone.errors);
        assert_eq!(std::fs::read(&from).unwrap(), b"undo fixture");
        assert!(!to.exists());

        let redone = apply(
            &undone.entry,
            HistoryDirection::Redo,
            &*crate::portable_devices::default_backend(),
        );
        assert_eq!(redone.completed, 1, "{:?}", redone.errors);
        assert_eq!(std::fs::read(&to).unwrap(), b"undo fixture");
        assert!(!from.exists());
    }

    #[test]
    fn undo_does_not_replace_a_path_created_after_the_operation() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = crate::test_support::TestPath::new(
            std::env::temp_dir().join(format!("DriftHistoryConflict-{stamp}")),
        );
        std::fs::create_dir_all(&root).unwrap();
        let from = root.join("before.txt");
        let to = root.join("after.txt");
        std::fs::write(&from, b"new occupant").unwrap();
        std::fs::write(&to, b"original target").unwrap();
        let entry = FileHistoryEntry::new(
            "Rename",
            vec![FileHistoryItem::Move {
                from: from.clone(),
                to: to.clone(),
                kind: MoveKind::Rename,
            }],
            true,
        )
        .unwrap();

        let update = apply(
            &entry,
            HistoryDirection::Undo,
            &*crate::portable_devices::default_backend(),
        );
        assert_eq!(update.completed, 0);
        assert_eq!(update.errors.len(), 1);
        assert_eq!(std::fs::read(&from).unwrap(), b"new occupant");
        assert_eq!(std::fs::read(&to).unwrap(), b"original target");
        std::fs::remove_dir_all(root).unwrap();
    }
}

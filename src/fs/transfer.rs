//! Copy and move planning, name-clash resolution, archive extraction, and the
//! operation report used by transfers.

use super::*;

pub(super) const VIRTUAL_DROP_CACHE_MAX_AGE: std::time::Duration =
    std::time::Duration::from_secs(7 * 24 * 60 * 60);

pub(super) fn virtual_drop_cache_root() -> PathBuf {
    std::env::temp_dir()
        .join("Drift")
        .join("virtual-drop-cache")
}

pub(super) fn cleanup_expired_virtual_drop_cache() {
    let root = virtual_drop_cache_root();
    let Ok(entries) = std::fs::read_dir(&root) else {
        return;
    };
    let now = std::time::SystemTime::now();
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_dir() {
            continue;
        }
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        let expired = metadata
            .modified()
            .ok()
            .and_then(|modified| now.duration_since(modified).ok())
            .is_some_and(|age| age >= VIRTUAL_DROP_CACHE_MAX_AGE);
        if expired {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// Remove staged virtual files after Drift has finished transferring them.
/// Failed or canceled transfers remain available until the cache's seven-day
/// expiry so a caller can retry without losing its source data.
pub fn cleanup_virtual_drop_sources(paths: &[PathBuf]) {
    let root = virtual_drop_cache_root();
    let mut sessions = HashSet::new();
    for path in paths {
        let Ok(relative) = path.strip_prefix(&root) else {
            continue;
        };
        let Some(Component::Normal(session)) = relative.components().next() else {
            continue;
        };
        sessions.insert(root.join(session));
    }
    for session in sessions {
        let _ = std::fs::remove_dir_all(session);
    }
}

/// Result from a batch operation. Failures are kept per item so one locked
/// file does not prevent the remaining selected files from being processed.
#[derive(Clone, Debug, Default)]
pub struct OperationReport {
    pub completed: usize,
    /// Original and resulting paths for successful transfers and restores.
    pub completed_items: Vec<(PathBuf, PathBuf)>,
    /// Original paths that were successfully removed or moved to the Recycle Bin.
    pub completed_paths: Vec<PathBuf>,
    /// Paths whose post-operation state could not be verified. Their mutation
    /// effects cannot be represented as a confirmed partial success.
    pub uncertain_paths: Vec<PathBuf>,
    pub skipped: usize,
    pub cancelled_items: usize,
    pub cancelled: bool,
    pub failures: Vec<String>,
    /// More failures inside the requested items, beyond the first one each
    /// line in `failures` names. Shown in the results, not counted.
    pub failure_details: Vec<String>,
    /// Batch-level failure details that do not correspond to one source item.
    pub operation_error: Option<String>,
    /// Source paths that did not finish and are safe to offer for a retry.
    pub retry_paths: Vec<PathBuf>,
    /// For a Recycle Bin delete: each completed path and the ID of the
    /// Recycle Bin item it became, as the Shell reported them.
    pub recycle_ids: Vec<(PathBuf, PathBuf)>,
    /// Every file and folder handled, contents included, when the work
    /// counted them. A folder that failed on one locked file still deleted
    /// everything else inside it.
    pub items: Option<ItemTally>,
}

/// Items counted one by one, including everything inside folders.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ItemTally {
    pub done: u64,
    pub failed: u64,
}

impl OperationReport {
    pub fn message(&self, verb: &str) -> String {
        let clean = self.failures.is_empty() && self.operation_error.is_none();
        if clean && self.skipped > 0 && self.cancelled_items == 0 && !self.cancelled {
            return format!("{verb} {}, skipped {}", self.completed, self.skipped);
        }
        if self.skipped == 0 && self.cancelled_items == 0 && !self.cancelled {
            if self.failures.is_empty() {
                if let Some(error) = &self.operation_error {
                    return format!(
                        "{verb}: {} completed (Windows operation error: {error})",
                        self.completed
                    );
                }
                return format!(
                    "{verb} {} item{}",
                    self.completed,
                    if self.completed == 1 { "" } else { "s" }
                );
            }
            let detail = self.failures.first().cloned().unwrap_or_default();
            let summary = format!(
                "{verb}: {} succeeded, {} failed ({detail})",
                self.completed,
                self.failures.len()
            );
            return self
                .operation_error
                .as_ref()
                .map_or(summary.clone(), |error| {
                    format!("{summary}; Windows operation error: {error}")
                });
        }

        let mut details = vec![format!("{} completed", self.completed)];
        if self.skipped > 0 {
            details.push(format!("{} skipped", self.skipped));
        }
        if self.cancelled_items > 0 {
            details.push(format!("{} canceled", self.cancelled_items));
        }
        if !self.failures.is_empty() {
            let detail = self.failures.first().cloned().unwrap_or_default();
            details.push(format!("{} failed ({detail})", self.failures.len()));
        }
        if let Some(error) = &self.operation_error {
            details.push(format!("Windows operation error: {error}"));
        }
        if self.cancelled && self.cancelled_items == 0 {
            details.push("canceled".to_string());
        }
        format!("{verb}: {}", details.join(", "))
    }
}

/// Copy or move a batch into `destination`. Existing files are never silently
/// overwritten. A cross-volume move copies first and removes the source only
/// after the copy succeeds.
pub fn transfer_paths(
    sources: &[PathBuf],
    destination: &Path,
    mode: TransferMode,
) -> OperationReport {
    if crate::archives::is_location(destination) {
        return archive_refusal(sources);
    }
    if sources
        .iter()
        .any(|source| crate::archives::is_member(source))
    {
        return transfer_from_archives(sources, destination);
    }
    transfer_filesystem_paths(sources, destination, mode)
}

pub use crate::model::{ConflictChoice, ConflictResolution, NameClash};

/// Stop sizing the sources after this many entries and let the copy engine
/// report a shortfall itself. Keeps the check cheap on very large trees.
const SPACE_CHECK_ENTRY_LIMIT: usize = 200_000;

/// Why `sources` will not fit in `destination`, checked before a transfer
/// starts. A copy that runs out of space otherwise waits on a Windows prompt
/// at 0%. Returns `None` when the transfer fits, when free space is unknown,
/// for a move within one volume (it needs no space), and when the sources
/// are too large to size quickly.
pub fn space_shortfall(
    sources: &[PathBuf],
    destination: &Path,
    mode: TransferMode,
) -> Option<String> {
    space_shortfall_with(sources, destination, mode, |path| {
        drive_usage(path).map(|(_, free)| free)
    })
}

pub(crate) fn space_shortfall_with(
    sources: &[PathBuf],
    destination: &Path,
    mode: TransferMode,
    free_bytes: impl Fn(&Path) -> Option<u64>,
) -> Option<String> {
    let sources: Vec<&PathBuf> = sources
        .iter()
        .filter(|source| mode == TransferMode::Copy || !same_volume(source, destination))
        .collect();
    if sources.is_empty() {
        return None;
    }
    let free = free_bytes(destination)?;
    let mut needed = 0u64;
    let mut entries = 0usize;
    for source in sources {
        needed = needed.saturating_add(bytes_under(source, &mut entries)?);
    }
    (needed > free).then(|| {
        format!(
            "Not enough space on {} ({} needed, {} free)",
            volume_label(destination),
            format_size(needed).0,
            format_size(free).0
        )
    })
}

/// Total file bytes under `path`. `None` once `entries` passes the limit.
fn bytes_under(path: &Path, entries: &mut usize) -> Option<u64> {
    *entries += 1;
    if *entries > SPACE_CHECK_ENTRY_LIMIT {
        return None;
    }
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() => {
            let mut total = 0u64;
            for entry in std::fs::read_dir(path).into_iter().flatten().flatten() {
                total = total.saturating_add(bytes_under(&entry.path(), entries)?);
            }
            Some(total)
        }
        Ok(metadata) => Some(metadata.len()),
        Err(_) => Some(0),
    }
}

/// The drive or share part of a path, such as `C:` or a UNC share.
fn path_prefix(path: &Path) -> Option<String> {
    match path.components().next()? {
        std::path::Component::Prefix(prefix) => {
            Some(prefix.as_os_str().to_string_lossy().to_lowercase())
        }
        _ => None,
    }
}

fn same_volume(a: &Path, b: &Path) -> bool {
    path_prefix(a).is_some_and(|prefix| Some(prefix) == path_prefix(b))
}

fn volume_label(path: &Path) -> String {
    match path.components().next() {
        Some(std::path::Component::Prefix(prefix)) => {
            prefix.as_os_str().to_string_lossy().into_owned()
        }
        _ => path.display().to_string(),
    }
}

/// Sources whose names already exist in `destination`. Names compare the way
/// the filesystem does, so `Report.pdf` clashes with `report.pdf` on Windows.
/// An item moved onto itself is not a clash.
pub fn move_name_clashes(sources: &[PathBuf], destination: &Path) -> Vec<NameClash> {
    sources
        .iter()
        .filter_map(|source| {
            let target = destination.join(source.file_name()?);
            if crate::cloud_sync::path_equal(&target, source) {
                return None;
            }
            let existing = std::fs::symlink_metadata(&target).ok()?;
            Some(NameClash {
                source: source.clone(),
                existing_is_folder: existing.is_dir(),
            })
        })
        .collect()
}

/// Move `sources` into `destination`, applying `resolution` to the names that
/// are taken. Skipped items count as skipped, not as cancelled or retryable.
/// Replaced items run as a second Shell batch that answers "Yes to all", so a
/// clash nobody was asked about is never overwritten silently.
pub fn move_paths_resolved(
    sources: &[PathBuf],
    destination: &Path,
    resolution: &ConflictResolution,
) -> OperationReport {
    if crate::archives::is_location(destination) {
        return archive_refusal(sources);
    }
    let clashes: HashMap<PathBuf, bool> = move_name_clashes(sources, destination)
        .into_iter()
        .map(|clash| (clash.source, clash.existing_is_folder))
        .collect();
    let mut report = OperationReport::default();
    let mut plain = Vec::new();
    let mut plain_names = Vec::new();
    let mut replace = Vec::new();
    let mut reserved: Option<HashSet<String>> = None;
    for source in sources {
        let choice = clashes
            .contains_key(source)
            .then(|| resolution.get(source).copied())
            .flatten();
        match choice {
            Some(ConflictChoice::Skip) => report.skipped += 1,
            Some(ConflictChoice::Replace) => replace.push(source.clone()),
            Some(ConflictChoice::KeepBoth) => {
                let reserved = reserved.get_or_insert_with(|| {
                    // Existing names, plus every name this move will bring in.
                    let mut names: HashSet<String> = std::fs::read_dir(destination)
                        .into_iter()
                        .flatten()
                        .flatten()
                        .map(|entry| entry.file_name().to_string_lossy().to_lowercase())
                        .collect();
                    names.extend(sources.iter().filter_map(|source| {
                        Some(source.file_name()?.to_string_lossy().to_lowercase())
                    }));
                    names
                });
                plain.push(source.clone());
                plain_names.push(Some(keep_both_name(source, reserved)));
            }
            None => {
                plain.push(source.clone());
                plain_names.push(None);
            }
        }
    }
    if let Some(progress) = crate::operation_jobs::current() {
        progress.expect_batches(usize::from(!plain.is_empty()) + usize::from(!replace.is_empty()));
    }
    if !plain.is_empty() {
        let part = transfer_batch(&plain, destination, TransferMode::Move, &plain_names, false);
        merge_report(&mut report, part);
    }
    if !replace.is_empty() {
        if report.cancelled {
            report.cancelled_items += replace.len();
            report.retry_paths.extend(replace);
        } else {
            let mut part = transfer_batch(&replace, destination, TransferMode::Move, &[], true);
            // A merged folder holds what was already there, so undoing the
            // move would carry those items away too. It is left out of undo.
            part.completed_items
                .retain(|(source, _)| !clashes.get(source).copied().unwrap_or(false));
            merge_report(&mut report, part);
        }
    }
    report
}

/// `report (2).pdf`, `report (3).pdf`, ... or `Photos (2)` for a folder: the
/// first name not in `reserved`, which then reserves it.
pub(super) fn keep_both_name(source: &Path, reserved: &mut HashSet<String>) -> String {
    let name = source
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let is_folder = source.is_dir();
    let stem = if is_folder { &name[..] } else { stem_of(&name) };
    let extension = if is_folder { "" } else { ext_of(&name) };
    let suffix = if extension.is_empty() {
        String::new()
    } else {
        format!(".{extension}")
    };
    let mut index = 2u64;
    loop {
        let candidate = format!("{stem} ({index}){suffix}");
        if reserved.insert(candidate.to_lowercase()) {
            return candidate;
        }
        index += 1;
    }
}

/// Every source is refused because the operation would write into an archive.
pub(super) fn archive_refusal(sources: &[PathBuf]) -> OperationReport {
    let mut report = OperationReport {
        operation_error: Some(crate::archives::READ_ONLY_MESSAGE.to_string()),
        ..OperationReport::default()
    };
    for source in sources {
        report.failures.push(format!(
            "{}: {}",
            source.display(),
            crate::archives::READ_ONLY_MESSAGE
        ));
    }
    report
}

/// Items leave an archive by extraction into a staging folder, followed by an
/// ordinary copy. The shell copy keeps Drift's conflict naming, progress, and
/// undo. A move out of an archive copies, because the archive is read-only.
pub(super) fn transfer_from_archives(sources: &[PathBuf], destination: &Path) -> OperationReport {
    let (members, regular): (Vec<PathBuf>, Vec<PathBuf>) = sources
        .iter()
        .cloned()
        .partition(|source| crate::archives::is_member(source));
    let progress = crate::operation_jobs::current();
    if let Some(progress) = progress.as_ref() {
        // Regular items and archive members are two Shell calls.
        progress
            .expect_batches(usize::from(!regular.is_empty()) + usize::from(!members.is_empty()));
    }
    let mut report = if regular.is_empty() {
        OperationReport::default()
    } else {
        transfer_filesystem_paths(&regular, destination, TransferMode::Copy)
    };
    // Staging extracts every member before the Shell could refuse it.
    if report.cancelled || progress.as_ref().is_some_and(|p| p.cancel_requested()) {
        report.cancelled = true;
        report.cancelled_items += members.len();
        report.retry_paths.extend(members);
        return report;
    }
    let (folder, staged) = match crate::archives::stage(&members) {
        Ok(staged) => staged,
        Err(error) => {
            for member in &members {
                report
                    .failures
                    .push(format!("{}: {error}", member.display()));
                report.retry_paths.push(member.clone());
            }
            return report;
        }
    };
    let staged_paths: Vec<PathBuf> = staged.iter().map(|(_, staged)| staged.clone()).collect();
    let original_for = |path: &Path| {
        staged
            .iter()
            .find(|(_, staged)| staged == path)
            .map_or_else(|| path.to_path_buf(), |(source, _)| source.clone())
    };
    let copied = transfer_filesystem_paths(&staged_paths, destination, TransferMode::Copy);
    let _ = std::fs::remove_dir_all(&folder);
    report.completed += copied.completed;
    report.completed_items.extend(
        copied
            .completed_items
            .into_iter()
            .map(|(source, target)| (original_for(&source), target)),
    );
    report.skipped += copied.skipped;
    report.cancelled_items += copied.cancelled_items;
    report.cancelled |= copied.cancelled;
    report.failures.extend(copied.failures);
    report.operation_error = report.operation_error.or(copied.operation_error);
    report
        .retry_paths
        .extend(copied.retry_paths.iter().map(|path| original_for(path)));
    report
}

pub(super) fn merge_report(into: &mut OperationReport, part: OperationReport) {
    into.completed += part.completed;
    into.completed_items.extend(part.completed_items);
    into.completed_paths.extend(part.completed_paths);
    into.uncertain_paths.extend(part.uncertain_paths);
    into.skipped += part.skipped;
    into.cancelled_items += part.cancelled_items;
    into.cancelled |= part.cancelled;
    into.failures.extend(part.failures);
    if into.operation_error.is_none() {
        into.operation_error = part.operation_error;
    }
    into.retry_paths.extend(part.retry_paths);
}

/// Extract whole archives beside themselves. With `into_folder`, each
/// archive's contents go into a new folder named after it, unless the archive
/// already holds a single top-level folder, which is extracted as it is.
/// Without it, every top-level item lands directly beside the archive. Names
/// that already exist get Drift's usual copy suffix; nothing is replaced.
pub fn extract_archives(archives: &[PathBuf], into_folder: bool) -> OperationReport {
    let mut report = OperationReport::default();
    let progress = crate::operation_jobs::current();
    if let Some(progress) = progress.as_ref().filter(|_| archives.len() > 1) {
        // How many Shell calls each archive needs is not known ahead. Cancel
        // is honoured between archives too, while the next one is staged.
        progress.expect_unknown_batches();
    }
    for archive in archives {
        // Each archive is staged before the Shell can refuse it, so stop
        // here once cancel is asked for.
        if report.cancelled || progress.as_ref().is_some_and(|p| p.cancel_requested()) {
            report.cancelled = true;
            report.cancelled_items += 1;
            report.retry_paths.push(archive.clone());
            continue;
        }
        let Some(destination) = archive
            .parent()
            .filter(|parent| !crate::archives::is_location(parent))
        else {
            report.failures.push(format!(
                "{}: extract an archive that is inside another archive by copying it out first",
                archive.display()
            ));
            continue;
        };
        let top = match crate::archives::top_level_members(archive) {
            Ok(top) => top,
            Err(error) => {
                report
                    .failures
                    .push(format!("{}: {error}", archive.display()));
                report.retry_paths.push(archive.clone());
                continue;
            }
        };
        let single_folder = top.len() == 1 && top[0].1;
        let part = if !into_folder || single_folder {
            let members: Vec<PathBuf> = top.into_iter().map(|(path, _)| path).collect();
            transfer_from_archives(&members, destination)
        } else {
            match crate::archives::stage(std::slice::from_ref(archive)) {
                Ok((folder, staged)) => {
                    let paths: Vec<PathBuf> =
                        staged.into_iter().map(|(_, staged)| staged).collect();
                    let mut part =
                        transfer_filesystem_paths(&paths, destination, TransferMode::Copy);
                    let _ = std::fs::remove_dir_all(&folder);
                    for (source, _) in &mut part.completed_items {
                        *source = archive.clone();
                    }
                    part.retry_paths = if part.retry_paths.is_empty() {
                        Vec::new()
                    } else {
                        vec![archive.clone()]
                    };
                    part
                }
                Err(error) => {
                    let mut part = OperationReport::default();
                    part.failures
                        .push(format!("{}: {error}", archive.display()));
                    part.retry_paths.push(archive.clone());
                    part
                }
            }
        };
        merge_report(&mut report, part);
    }
    report
}

pub(super) fn transfer_filesystem_paths(
    sources: &[PathBuf],
    destination: &Path,
    mode: TransferMode,
) -> OperationReport {
    transfer_batch(sources, destination, mode, &[], false)
}

/// One filesystem transfer. For a Move, `move_names[i]` gives source `i` a
/// new leaf name; `overwrite` replaces existing files and merges folders of
/// the same name without asking. Copies always pick free names.
pub(super) fn transfer_batch(
    sources: &[PathBuf],
    destination: &Path,
    mode: TransferMode,
    move_names: &[Option<String>],
    overwrite: bool,
) -> OperationReport {
    #[cfg(windows)]
    {
        transfer_paths_with_shell(sources, destination, mode, move_names, overwrite)
    }

    #[cfg(not(windows))]
    {
        let mut report = OperationReport::default();
        let copy_names = if mode == TransferMode::Copy {
            match allocate_copy_names(destination, sources) {
                Ok(names) => names,
                Err(error) => {
                    for source in sources {
                        report.failures.push(format!(
                            "{}: could not inspect destination: {error}",
                            source.display()
                        ));
                        report.retry_paths.push(source.clone());
                    }
                    return report;
                }
            }
        } else {
            vec![None; sources.len()]
        };
        for (index, source) in sources.iter().enumerate() {
            let Some(name) = source.file_name() else {
                report
                    .failures
                    .push(format!("{} has no file name", source.display()));
                report.retry_paths.push(source.clone());
                continue;
            };
            let target = match mode {
                TransferMode::Copy => match copy_names[index].as_deref() {
                    Some(copy_name) => destination.join(copy_name),
                    None => {
                        report
                            .failures
                            .push(format!("{} has no copy name", source.display()));
                        report.retry_paths.push(source.clone());
                        continue;
                    }
                },
                TransferMode::Move => destination.join(
                    move_names
                        .get(index)
                        .cloned()
                        .flatten()
                        .unwrap_or_else(|| name.to_string_lossy().into_owned()),
                ),
            };
            if overwrite && mode == TransferMode::Move && target_has_entry(&target) {
                let removed = if target.is_dir() {
                    std::fs::remove_dir_all(&target)
                } else {
                    std::fs::remove_file(&target)
                };
                if let Err(error) = removed {
                    report
                        .failures
                        .push(format!("{}: {error}", source.display()));
                    report.retry_paths.push(source.clone());
                    continue;
                }
            }
            let result = match mode {
                TransferMode::Copy => copy_path(source, &target),
                TransferMode::Move => move_path(source, &target),
            };
            match result {
                Ok(()) => {
                    report.completed += 1;
                    report
                        .completed_items
                        .push((source.clone(), target.clone()));
                }
                Err(error) => {
                    report
                        .failures
                        .push(format!("{}: {error}", source.display()));
                    report.retry_paths.push(source.clone());
                }
            }
        }
        report
    }
}

/// Copy each source beside itself, sharing the transfer allocator and Shell
/// progress/conflict handling. Group by parent so each directory is scanned once.
pub fn duplicate_paths(sources: &[PathBuf]) -> OperationReport {
    if sources
        .iter()
        .any(|source| crate::archives::is_member(source))
    {
        return archive_refusal(sources);
    }
    let mut report = OperationReport::default();
    let mut groups: Vec<(PathBuf, Vec<PathBuf>)> = Vec::new();
    let mut parents = HashMap::new();
    let mut seen = HashSet::new();
    for source in sources {
        if !seen.insert(source.clone()) {
            continue;
        }
        let Some(parent) = source.parent().filter(|_| source.file_name().is_some()) else {
            report
                .failures
                .push(format!("{} has no containing folder", source.display()));
            continue;
        };
        let index = *parents.entry(parent.to_path_buf()).or_insert_with(|| {
            groups.push((parent.to_path_buf(), Vec::new()));
            groups.len() - 1
        });
        groups[index].1.push(source.clone());
    }
    if let Some(progress) = crate::operation_jobs::current() {
        progress.expect_batches(groups.len());
    }
    for (parent, paths) in groups {
        // Cancel applies to the whole Duplicate request, including later folders.
        if report.cancelled {
            report.cancelled_items += paths.len();
            report.retry_paths.extend(paths);
            continue;
        }
        let result = transfer_paths(&paths, &parent, TransferMode::Copy);
        report.completed += result.completed;
        report.completed_items.extend(result.completed_items);
        report.skipped += result.skipped;
        report.cancelled_items += result.cancelled_items;
        report.cancelled |= result.cancelled;
        report.failures.extend(result.failures);
        if let Some(error) = result.operation_error {
            report
                .failures
                .push(format!("{}: {error}", parent.display()));
        }
        report.retry_paths.extend(result.retry_paths);
    }
    report
}

/// Plan copy destination leaf names without replacing entries already in the
/// destination. Names are reserved as they are assigned so a batch containing
/// duplicate basenames also receives distinct targets.
pub(super) fn allocate_copy_names(
    destination: &Path,
    sources: &[PathBuf],
) -> io::Result<Vec<Option<String>>> {
    let mut reserved = HashSet::new();
    for entry in std::fs::read_dir(destination)? {
        let entry = entry?;
        reserved.insert(entry.file_name().to_string_lossy().to_lowercase());
    }

    Ok(sources
        .iter()
        .map(|source| {
            let name = source.file_name()?.to_string_lossy().into_owned();
            let key = name.to_lowercase();
            if reserved.insert(key) {
                return Some(name);
            }

            let is_folder = source.is_dir();
            let stem = if is_folder { &name[..] } else { stem_of(&name) };
            let extension = if is_folder { "" } else { ext_of(&name) };
            let suffix = if extension.is_empty() {
                String::new()
            } else {
                format!(".{extension}")
            };
            let first = format!("{stem} - Copy{suffix}");
            if reserved.insert(first.to_lowercase()) {
                return Some(first);
            }

            let mut index = 1u64;
            loop {
                let candidate = format!("{stem} - Copy ({index}){suffix}");
                if reserved.insert(candidate.to_lowercase()) {
                    return Some(candidate);
                }
                index += 1;
            }
        })
        .collect())
}

#[cfg(not(windows))]
pub(super) fn copy_path(source: &Path, target: &Path) -> io::Result<()> {
    let metadata = std::fs::symlink_metadata(source)?;
    if metadata.file_type().is_symlink() {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "symbolic links are skipped",
        ));
    }
    if target_has_entry(target) {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "destination already exists",
        ));
    }
    if metadata.is_dir() {
        let source_real = source.canonicalize()?;
        let target_parent = target.parent().unwrap_or_else(|| Path::new("."));
        let parent_real = target_parent.canonicalize()?;
        if parent_real.starts_with(&source_real) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "cannot copy a folder into itself",
            ));
        }
        std::fs::create_dir(target)?;
        for entry in std::fs::read_dir(source)? {
            let entry = entry?;
            let child_target = target.join(entry.file_name());
            if let Err(error) = copy_path(&entry.path(), &child_target) {
                let _ = std::fs::remove_dir_all(target);
                return Err(error);
            }
        }
        std::fs::set_permissions(target, metadata.permissions())?;
        Ok(())
    } else {
        std::fs::copy(source, target)?;
        Ok(())
    }
}

#[cfg(not(windows))]
pub(super) fn move_path(source: &Path, target: &Path) -> io::Result<()> {
    if target_has_entry(target) {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "destination already exists",
        ));
    }
    match std::fs::rename(source, target) {
        Ok(()) => Ok(()),
        Err(rename_error) => {
            copy_path(source, target).map_err(|copy_error| {
                io::Error::new(
                    copy_error.kind(),
                    format!("move failed ({rename_error}); copy fallback failed ({copy_error})"),
                )
            })?;
            let remove_result = if source.is_dir() {
                std::fs::remove_dir_all(source)
            } else {
                std::fs::remove_file(source)
            };
            if let Err(error) = remove_result {
                let _ = if target.is_dir() {
                    std::fs::remove_dir_all(target)
                } else {
                    std::fs::remove_file(target)
                };
                return Err(error);
            }
            Ok(())
        }
    }
}

#[cfg(not(windows))]
pub(super) fn target_has_entry(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

#[cfg(all(test, windows))]
pub(super) mod job_progress_tests {
    use super::{delete_to_recycle_bin, transfer_paths, TransferMode};
    use crate::operation_jobs::{self, ProgressHandle};
    use std::time::{Duration, Instant};

    fn scratch(tag: &str) -> crate::test_support::TestPath {
        let dir = crate::test_support::TestPath::new(
            std::env::temp_dir().join(format!("drift-job-progress-{tag}-{}", std::process::id())),
        );
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::create_dir_all(dir.join("dst")).unwrap();
        dir
    }

    /// Cancel as soon as the Shell reports progress inside the first file.
    fn cancel_on_first_progress(handle: &ProgressHandle) -> std::thread::JoinHandle<bool> {
        let watcher = handle.clone();
        std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(20);
            while Instant::now() < deadline {
                if watcher.fraction().is_some_and(|fraction| fraction > 0.0) {
                    watcher.request_cancel();
                    return true;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            false
        })
    }

    #[test]
    fn cancelling_a_copy_mid_file_stops_it_and_leaves_no_partial_file() {
        let dir = scratch("copy");
        let big = dir.join("src").join("big.bin");
        let file = std::fs::File::create(&big).unwrap();
        file.set_len(512 * 1024 * 1024).unwrap();
        drop(file);
        let small = dir.join("src").join("small.txt");
        std::fs::write(&small, "after the big file").unwrap();

        let handle = ProgressHandle::new(0);
        let watcher = cancel_on_first_progress(&handle);
        let report = operation_jobs::run_with(handle.clone(), || {
            transfer_paths(
                &[big.clone(), small.clone()],
                &dir.join("dst"),
                TransferMode::Copy,
            )
        });
        assert!(watcher.join().unwrap(), "the Shell never reported progress");
        assert!(
            !handle.cancellable(),
            "cancel is no longer offered once the Shell has finished"
        );
        assert!(report.cancelled, "{}", report.message("Copied"));
        assert_eq!(report.completed, 0);
        assert!(
            !dir.join("dst").join("big.bin").exists(),
            "the cancelled file must not be left half-written"
        );
        assert!(!dir.join("dst").join("small.txt").exists());
        assert_eq!(report.retry_paths, vec![big.clone(), small.clone()]);
        assert!(big.exists() && small.exists());
    }

    #[test]
    fn a_cancel_requested_before_the_shell_starts_changes_nothing() {
        let dir = scratch("precancel");
        let doomed = dir.join("src").join("keep.txt");
        std::fs::write(&doomed, "keep").unwrap();
        let handle = ProgressHandle::new(0);
        handle.request_cancel();
        let report = operation_jobs::run_with(handle, || {
            delete_to_recycle_bin(std::slice::from_ref(&doomed))
        });
        assert!(report.cancelled, "{}", report.message("Deleted"));
        assert!(doomed.exists());
        assert_eq!(report.retry_paths, vec![doomed.clone()]);
    }
}

#[cfg(all(test, windows))]
pub(super) mod move_conflict_tests {
    use super::{move_name_clashes, move_paths_resolved, ConflictChoice, ConflictResolution};
    use crate::operation_jobs::{self, ProgressHandle};
    use std::path::{Path, PathBuf};

    fn scratch(tag: &str) -> crate::test_support::TestPath {
        let dir = crate::test_support::TestPath::new(
            std::env::temp_dir().join(format!("drift-move-conflict-{tag}-{}", std::process::id())),
        );
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::create_dir_all(dir.join("dst")).unwrap();
        dir
    }

    /// Runs as a Drift job does, so the Shell is silent. A prompt from the
    /// Shell would block here and fail the test by timing out.
    fn resolved(
        sources: &[PathBuf],
        destination: &Path,
        choice: ConflictChoice,
    ) -> super::OperationReport {
        let resolution: ConflictResolution = sources
            .iter()
            .map(|source| (source.clone(), choice))
            .collect();
        operation_jobs::run_with(ProgressHandle::new(0), || {
            move_paths_resolved(sources, destination, &resolution)
        })
    }

    fn read(path: &Path) -> String {
        std::fs::read_to_string(path).unwrap()
    }

    #[test]
    fn clashes_are_found_by_name_ignoring_case_but_not_for_an_item_moved_onto_itself() {
        let dir = scratch("scan");
        let (src, dst) = (dir.join("src"), dir.join("dst"));
        std::fs::write(src.join("Report.txt"), "new").unwrap();
        std::fs::write(src.join("fresh.txt"), "new").unwrap();
        std::fs::create_dir(src.join("Photos")).unwrap();
        std::fs::write(dst.join("report.txt"), "old").unwrap();
        std::fs::create_dir(dst.join("photos")).unwrap();
        let sources = vec![
            src.join("Report.txt"),
            src.join("fresh.txt"),
            src.join("Photos"),
        ];
        let clashes = move_name_clashes(&sources, &dst);
        assert_eq!(clashes.len(), 2);
        assert_eq!(clashes[0].source, src.join("Report.txt"));
        assert!(!clashes[0].existing_is_folder);
        assert_eq!(clashes[1].source, src.join("Photos"));
        assert!(clashes[1].existing_is_folder);
        assert!(move_name_clashes(&[src.join("fresh.txt")], &src).is_empty());
    }

    #[test]
    fn skip_leaves_the_clashing_item_and_moves_the_rest() {
        let dir = scratch("skip");
        let (src, dst) = (dir.join("src"), dir.join("dst"));
        std::fs::write(src.join("a.txt"), "new").unwrap();
        std::fs::write(src.join("b.txt"), "b").unwrap();
        std::fs::write(dst.join("a.txt"), "old").unwrap();
        let report = resolved(
            &[src.join("a.txt"), src.join("b.txt")],
            &dst,
            ConflictChoice::Skip,
        );
        assert_eq!(
            (report.completed, report.skipped, report.cancelled_items),
            (1, 1, 0)
        );
        assert!(report.retry_paths.is_empty(), "a skip is not left to retry");
        assert_eq!(report.message("Moved"), "Moved 1, skipped 1");
        assert_eq!(read(&src.join("a.txt")), "new");
        assert_eq!(read(&dst.join("a.txt")), "old");
        assert_eq!(read(&dst.join("b.txt")), "b");
    }

    #[test]
    fn keep_both_moves_under_a_free_numbered_name() {
        let dir = scratch("keep");
        let (src, dst) = (dir.join("src"), dir.join("dst"));
        std::fs::write(src.join("a.txt"), "new").unwrap();
        std::fs::create_dir(src.join("Photos")).unwrap();
        std::fs::write(src.join("Photos").join("inner.txt"), "inner").unwrap();
        std::fs::write(dst.join("a.txt"), "old").unwrap();
        std::fs::write(dst.join("a (2).txt"), "older").unwrap();
        std::fs::create_dir(dst.join("Photos")).unwrap();
        let report = resolved(
            &[src.join("a.txt"), src.join("Photos")],
            &dst,
            ConflictChoice::KeepBoth,
        );
        assert_eq!(report.completed, 2, "{:?}", report.failures);
        assert_eq!(read(&dst.join("a.txt")), "old");
        assert_eq!(read(&dst.join("a (2).txt")), "older");
        assert_eq!(read(&dst.join("a (3).txt")), "new");
        assert_eq!(read(&dst.join("Photos (2)").join("inner.txt")), "inner");
        assert!(!src.join("a.txt").exists());
        // The Shell reports long paths; the temp folder may be a short one.
        assert!(report
            .completed_items
            .iter()
            .any(|(_, target)| target.file_name().is_some_and(|name| name == "a (3).txt")));
    }

    #[test]
    fn replace_overwrites_files_and_merges_folders_without_a_prompt() {
        let dir = scratch("replace");
        let (src, dst) = (dir.join("src"), dir.join("dst"));
        std::fs::write(src.join("a.txt"), "new").unwrap();
        std::fs::write(src.join("plain.txt"), "plain").unwrap();
        std::fs::create_dir(src.join("Photos")).unwrap();
        std::fs::write(src.join("Photos").join("same.txt"), "new same").unwrap();
        std::fs::write(src.join("Photos").join("added.txt"), "added").unwrap();
        std::fs::write(dst.join("a.txt"), "old").unwrap();
        std::fs::create_dir(dst.join("Photos")).unwrap();
        std::fs::write(dst.join("Photos").join("same.txt"), "old same").unwrap();
        std::fs::write(dst.join("Photos").join("kept.txt"), "kept").unwrap();
        let sources = [src.join("a.txt"), src.join("plain.txt"), src.join("Photos")];
        let report = resolved(&sources, &dst, ConflictChoice::Replace);
        assert_eq!(report.completed, 3, "{:?}", report.failures);
        assert!(report.failures.is_empty());
        assert_eq!(read(&dst.join("a.txt")), "new");
        assert_eq!(read(&dst.join("plain.txt")), "plain");
        assert_eq!(read(&dst.join("Photos").join("same.txt")), "new same");
        assert_eq!(read(&dst.join("Photos").join("added.txt")), "added");
        assert_eq!(read(&dst.join("Photos").join("kept.txt")), "kept");
        assert!(!src.join("a.txt").exists());
        // The merged folder holds items that were already there, so undo
        // must not carry it back.
        assert!(!report
            .completed_items
            .iter()
            .any(|(source, _)| source == &src.join("Photos")));
    }
}

#[cfg(all(test, windows))]
mod space_check_tests {
    use super::{space_shortfall_with, TransferMode};
    use std::path::PathBuf;

    fn scratch(tag: &str) -> crate::test_support::TestPath {
        let dir = crate::test_support::TestPath::new(
            std::env::temp_dir().join(format!("drift-space-check-{tag}-{}", std::process::id())),
        );
        std::fs::create_dir_all(dir.join("folder/inner")).unwrap();
        std::fs::write(dir.join("a.bin"), vec![0u8; 3000]).unwrap();
        std::fs::write(dir.join("folder/b.bin"), vec![0u8; 2000]).unwrap();
        std::fs::write(dir.join("folder/inner/c.bin"), vec![0u8; 1000]).unwrap();
        dir
    }

    #[test]
    fn a_copy_larger_than_the_free_space_reports_the_shortfall() {
        let dir = scratch("short");
        let sources = vec![dir.join("a.bin"), dir.join("folder")];
        let dest = PathBuf::from(r"D:\dest");
        let message = space_shortfall_with(&sources, &dest, TransferMode::Copy, |_| Some(5999))
            .expect("6000 bytes do not fit in 5999");
        assert!(message.starts_with("Not enough space on D: ("), "{message}");
        assert!(message.contains("needed"), "{message}");
        assert_eq!(
            space_shortfall_with(&sources, &dest, TransferMode::Copy, |_| Some(6000)),
            None,
            "an exact fit is allowed"
        );
    }

    #[test]
    fn a_move_within_one_volume_needs_no_space_but_across_volumes_does() {
        let dir = scratch("move");
        let sources = vec![dir.join("a.bin")];
        let same = dir.join("dest");
        assert_eq!(
            space_shortfall_with(&sources, &same, TransferMode::Move, |_| Some(0)),
            None
        );
        let other = if dir.to_string_lossy().to_lowercase().starts_with("z:") {
            PathBuf::from(r"Y:\dest")
        } else {
            PathBuf::from(r"Z:\dest")
        };
        assert!(space_shortfall_with(&sources, &other, TransferMode::Move, |_| Some(0)).is_some());
    }

    #[test]
    fn unknown_free_space_skips_the_check() {
        let dir = scratch("unknown");
        let sources = vec![dir.join("a.bin")];
        assert_eq!(
            space_shortfall_with(
                &sources,
                &PathBuf::from(r"D:\x"),
                TransferMode::Copy,
                |_| None
            ),
            None
        );
    }
}

//! File operations on phones and cameras: copy and move between a device and
//! the PC, delete, rename, new folder and moves within a device.
//!
//! These run on file-operation job threads through the process
//! [`PortableBackend`]. Each function opens its own device session, streams in
//! chunks so progress is per byte and cancel takes effect within one chunk, and
//! never leaves a partial file behind: a local copy is written to a
//! `.drift-partial` file and renamed into place, and an unfinished device
//! object is reverted, so nothing is created.

use crate::fs::{self, ConflictChoice, ConflictResolution, NameClash, OperationReport};
use crate::portable_devices::{
    PortableBackend, PortableError, PortableErrorKind, PortableItemRef, PortableSession,
};
use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

const PARTIAL_SUFFIX: &str = ".drift-partial";

/// Progress and cancel hooks. Jobs pass their `ProgressHandle`; tests pass
/// closures.
pub(crate) struct Control<'a> {
    pub cancelled: &'a dyn Fn() -> bool,
    pub progress: &'a dyn Fn(u64, u64),
}

impl Control<'_> {
    pub(crate) fn is_cancelled(&self) -> bool {
        (self.cancelled)()
    }
}

/// A portable item picked in a panel, with what the listing already knows.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct PortableSource {
    pub item: PortableItemRef,
    pub is_folder: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
}

/// Either a question about name clashes, asked before anything changes, or
/// the finished work.
pub(crate) enum Outcome<T> {
    Ask(Vec<NameClash>),
    Done(T),
}

/// The result of a transfer, in the shape the job card and history use.
#[derive(Default)]
pub(crate) struct TransferResult {
    pub report: OperationReport,
    /// Device sources still to do (device-to-PC), offered for Retry.
    pub retry_items: Vec<PortableSource>,
    /// New top-level items on the device (PC-to-device and copies within or
    /// between devices), for undo.
    pub created: Vec<(PortableItemRef, String)>,
    /// Device folders whose listings changed.
    pub changed: Vec<PortableItemRef>,
    /// Moves within or between devices, as undo records them.
    pub moved: Vec<PortableChange>,
    /// Copies made by this operation: original item, destination folder and
    /// final name. Redo uses these to create the copy again.
    pub copied: Vec<(PortableItemRef, PortableItemRef, String)>,
    /// Name of a zip archive created by this operation, if any.
    pub archive_name: Option<String>,
    /// Files written into a created zip archive.
    pub archive_files: usize,
}

enum ItemError {
    Cancelled,
    Failed(PortableError),
}

impl From<PortableError> for ItemError {
    fn from(error: PortableError) -> Self {
        if error.kind == PortableErrorKind::Cancelled {
            Self::Cancelled
        } else {
            Self::Failed(error)
        }
    }
}

fn into_portable_error(error: ItemError) -> PortableError {
    match error {
        ItemError::Failed(error) => error,
        ItemError::Cancelled => {
            PortableError::new(PortableErrorKind::Cancelled, "The operation was cancelled")
        }
    }
}

fn io_error(error: std::io::Error, context: impl std::fmt::Display) -> PortableError {
    let kind = if error.kind() == std::io::ErrorKind::StorageFull {
        PortableErrorKind::Full
    } else {
        PortableErrorKind::Other
    };
    PortableError::new(kind, format!("{context}: {error}"))
}

/// A Windows-safe version of a device file name. Phones allow `:`, `?`,
/// trailing dots and names such as `CON` that NTFS refuses.
pub(crate) fn windows_safe_name(name: &str) -> String {
    let mut safe: String = name
        .chars()
        .map(|character| match character {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            character if (character as u32) < 32 => '_',
            character => character,
        })
        .collect();
    while safe.ends_with('.') || safe.ends_with(' ') {
        safe.pop();
    }
    if safe.is_empty() {
        return "_".into();
    }
    let stem = safe
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit()
            && stem.as_bytes()[3] != b'0');
    if reserved {
        safe.insert(0, '_');
    }
    safe
}

/// `photo (2).jpg`, `photo (3).jpg`, ... or `Camera (2)`: the first name for
/// which `taken` is false.
pub(crate) fn keep_both_name(name: &str, is_folder: bool, taken: impl Fn(&str) -> bool) -> String {
    let (stem, suffix) = match name.rfind('.') {
        Some(dot) if !is_folder && dot > 0 => (&name[..dot], &name[dot..]),
        _ => (name, ""),
    };
    (2u64..)
        .map(|index| format!("{stem} ({index}){suffix}"))
        .find(|candidate| !taken(candidate))
        .unwrap_or_else(|| name.to_string())
}

/// `report - Copy.txt`, then `report - Copy (1).txt`: the name Duplicate gives
/// an item in `taken`, reserving the chosen name in `taken`.
fn duplicate_copy_name(name: &str, is_folder: bool, taken: &mut HashSet<String>) -> String {
    if taken.insert(name.to_lowercase()) {
        return name.to_string();
    }
    let stem = if is_folder { name } else { fs::stem_of(name) };
    let extension = if is_folder { "" } else { fs::ext_of(name) };
    let suffix = if extension.is_empty() {
        String::new()
    } else {
        format!(".{extension}")
    };
    let first = format!("{stem} - Copy{suffix}");
    let mut index = 1u64;
    loop {
        let candidate = if index == 1 {
            first.clone()
        } else {
            format!("{stem} - Copy ({}){suffix}", index - 1)
        };
        if taken.insert(candidate.to_lowercase()) {
            return candidate;
        }
        index += 1;
    }
}

fn partial_path(target: &Path) -> PathBuf {
    let mut name = target
        .file_name()
        .map(|name| name.to_os_string())
        .unwrap_or_default();
    name.push(PARTIAL_SUFFIX);
    target.with_file_name(name)
}

#[cfg(windows)]
fn set_hidden(path: &Path, hidden: bool) {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileAttributesW, SetFileAttributesW, FILE_ATTRIBUTE_HIDDEN, INVALID_FILE_ATTRIBUTES,
    };
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: wide is NUL-terminated and lives across both calls. The attribute calls take only that pointer and the attribute value, and the hidden bit is changed only after a valid read.
    unsafe {
        let attributes = GetFileAttributesW(wide.as_ptr());
        if attributes == INVALID_FILE_ATTRIBUTES {
            return;
        }
        let attributes = if hidden {
            attributes | FILE_ATTRIBUTE_HIDDEN
        } else {
            attributes & !FILE_ATTRIBUTE_HIDDEN
        };
        SetFileAttributesW(wide.as_ptr(), attributes);
    }
}

#[cfg(not(windows))]
fn set_hidden(_: &Path, _: bool) {}

/// Name clashes for device items copied into `destination`, keyed by the
/// local path each would take.
pub(crate) fn device_to_pc_clashes(
    sources: &[PortableSource],
    destination: &Path,
) -> Vec<NameClash> {
    sources
        .iter()
        .filter_map(|source| {
            let target = destination.join(windows_safe_name(&source.item.name));
            let existing = std::fs::symlink_metadata(&target).ok()?;
            Some(NameClash {
                source: target,
                existing_is_folder: existing.is_dir(),
            })
        })
        .collect()
}

struct Node {
    source: PortableSource,
    children: Vec<Node>,
}

impl Node {
    fn bytes(&self) -> u64 {
        if self.source.is_folder {
            self.children.iter().map(Node::bytes).sum()
        } else {
            self.source.size
        }
    }
}

fn walk_device(
    session: &mut dyn PortableSession,
    source: PortableSource,
    control: &Control<'_>,
) -> Result<Node, ItemError> {
    if !source.is_folder {
        return Ok(Node {
            source,
            children: Vec::new(),
        });
    }
    if control.is_cancelled() {
        return Err(ItemError::Cancelled);
    }
    let mut entries = Vec::new();
    session.list(&source.item.object_id, &mut |chunk| entries.extend(chunk))?;
    let mut children = Vec::with_capacity(entries.len());
    for entry in entries {
        let item = source
            .item
            .child(entry.object_id.clone(), entry.name.clone());
        let size = if !entry.is_folder && entry.size.is_none() {
            session
                .file_size(&item.object_id)?
                .unwrap_or(entry.size.unwrap_or(0))
        } else {
            entry.size.unwrap_or(0)
        };
        let child = PortableSource {
            item,
            is_folder: entry.is_folder,
            size,
            modified: entry.modified,
        };
        children.push(walk_device(session, child, control)?);
    }
    Ok(Node { source, children })
}

/// Walk a top-level source selected from a listing, refreshing its size
/// before streaming so a missing or stale listing size cannot fail the copy.
fn walk_source_device(
    session: &mut dyn PortableSession,
    mut source: PortableSource,
    control: &Control<'_>,
) -> Result<Node, ItemError> {
    if !source.is_folder {
        if let Some(size) = session.file_size(&source.item.object_id)? {
            source.size = size;
        }
    }
    walk_device(session, source, control)
}

struct Meter<'a, 'b> {
    control: &'a Control<'b>,
    done: u64,
    total: u64,
}

impl Meter<'_, '_> {
    fn advance(&mut self, bytes: u64) {
        self.done += bytes;
        (self.control.progress)(self.done.min(self.total), self.total.max(1));
    }
}

/// Stream one device file to `target`. With `replace`, an existing file is
/// swapped out only after the new one is complete.
fn pull_file(
    session: &mut dyn PortableSession,
    source: &PortableSource,
    target: &Path,
    replace: bool,
    meter: &mut Meter<'_, '_>,
) -> Result<(), ItemError> {
    let partial = partial_path(target);
    let result = (|| -> Result<(), ItemError> {
        let mut reader = session.read(&source.item.object_id)?;
        let mut file = std::fs::File::create(&partial)
            .map_err(|error| io_error(error, format!("Could not create {}", target.display())))?;
        set_hidden(&partial, true);
        let mut buffer = vec![0u8; reader.chunk_size().max(1)];
        loop {
            if meter.control.is_cancelled() {
                return Err(ItemError::Cancelled);
            }
            let count = reader.read_chunk(&mut buffer)?;
            if count == 0 {
                break;
            }
            file.write_all(&buffer[..count]).map_err(|error| {
                io_error(error, format!("Could not write {}", target.display()))
            })?;
            meter.advance(count as u64);
        }
        drop(reader);
        if let Some(modified) = source.modified {
            let _ = file.set_modified(modified);
        }
        file.sync_all()
            .map_err(|error| io_error(error, format!("Could not write {}", target.display())))?;
        drop(file);
        set_hidden(&partial, false);
        if replace {
            std::fs::rename(&partial, target)
        } else {
            fs::rename_no_replace(&partial, target)
        }
        .map_err(|error| io_error(error, format!("Could not finish {}", target.display())))?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&partial);
    }
    result
}

/// Copy a walked device tree to `target`, merging into an existing folder
/// when `replace` is set.
fn pull_node(
    session: &mut dyn PortableSession,
    node: &Node,
    target: &Path,
    replace: bool,
    meter: &mut Meter<'_, '_>,
) -> Result<(), ItemError> {
    if !node.source.is_folder {
        return pull_file(session, &node.source, target, replace, meter);
    }
    match std::fs::create_dir(target) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists && replace => {}
        Err(error) => {
            return Err(ItemError::Failed(io_error(
                error,
                format!("Could not create {}", target.display()),
            )))
        }
    }
    for child in &node.children {
        let child_target = target.join(windows_safe_name(&child.source.item.name));
        pull_node(session, child, &child_target, replace, meter)?;
    }
    if let Some(modified) = node.source.modified {
        if let Ok(directory) = std::fs::File::open(target) {
            let _ = directory.set_modified(modified);
        }
    }
    Ok(())
}

/// Delete a device item, folders included, bottom-up when the device cannot
/// delete recursively.
pub(crate) fn delete_tree(
    session: &mut dyn PortableSession,
    item: &PortableItemRef,
    is_folder: bool,
) -> Result<(), PortableError> {
    if !is_folder {
        return session.delete(&item.object_id, false);
    }
    if session.caps().recursive_delete {
        match session.delete(&item.object_id, true) {
            Ok(()) => return Ok(()),
            Err(error) if error.kind == PortableErrorKind::NotSupported => {}
            Err(error) => return Err(error),
        }
    }
    let mut children = Vec::new();
    session.list(&item.object_id, &mut |chunk| children.extend(chunk))?;
    for child in children {
        delete_tree(
            session,
            &item.child(child.object_id, child.name),
            child.is_folder,
        )?;
    }
    session.delete(&item.object_id, false)
}

fn open(
    backend: &dyn PortableBackend,
    device_id: &str,
) -> Result<Box<dyn PortableSession>, PortableError> {
    backend.open(device_id)
}

/// Copy or move device items into a PC folder.
///
/// Without `resolution`, existing names stop the work before anything
/// changes and come back as a question. A move removes each source from the
/// device only after its whole copy has finished.
pub(crate) fn device_to_pc(
    backend: &dyn PortableBackend,
    sources: &[PortableSource],
    destination: &Path,
    mode: fs::TransferMode,
    resolution: Option<&ConflictResolution>,
    control: &Control<'_>,
) -> Outcome<TransferResult> {
    let mut result = TransferResult::default();
    let Some(device_id) = sources.first().map(|source| source.item.device_id.clone()) else {
        return Outcome::Done(result);
    };
    if resolution.is_none() {
        let clashes = device_to_pc_clashes(sources, destination);
        if !clashes.is_empty() {
            return Outcome::Ask(clashes);
        }
    }
    let empty = ConflictResolution::new();
    let resolution = resolution.unwrap_or(&empty);

    let mut session = match open(backend, &device_id) {
        Ok(session) => session,
        Err(error) => {
            result.report.operation_error = Some(error.message);
            result.retry_items = sources.to_vec();
            return Outcome::Done(result);
        }
    };

    // Counting first gives the card a real total.
    let mut nodes = Vec::with_capacity(sources.len());
    for (index, source) in sources.iter().enumerate() {
        match walk_device(session.as_mut(), source.clone(), control) {
            Ok(node) => nodes.push(node),
            Err(ItemError::Cancelled) => {
                result.report.cancelled = true;
                result.report.cancelled_items = sources.len() - index;
                result.retry_items = sources[index..].to_vec();
                return Outcome::Done(result);
            }
            Err(ItemError::Failed(error)) => {
                let disconnected = error.kind == PortableErrorKind::Disconnected;
                result
                    .report
                    .failures
                    .push(format!("{}: {}", source.item.name, error.message));
                if disconnected {
                    result.retry_items = sources[index..].to_vec();
                    return Outcome::Done(result);
                }
                result.retry_items.push(source.clone());
            }
        }
    }

    let total = nodes.iter().map(Node::bytes).sum();
    let mut meter = Meter {
        control,
        done: 0,
        total,
    };
    let mut taken: HashSet<String> = HashSet::new();
    let mut moved_sources = Vec::new();
    for (index, node) in nodes.iter().enumerate() {
        let name = windows_safe_name(&node.source.item.name);
        let natural = destination.join(&name);
        let existing = std::fs::symlink_metadata(&natural).ok();
        let choice = existing.as_ref().map(|_| {
            *resolution
                .get(&natural)
                .unwrap_or(&ConflictChoice::KeepBoth)
        });
        let existing_folder = existing.as_ref().is_some_and(|metadata| metadata.is_dir());
        if choice == Some(ConflictChoice::Replace) && existing_folder != node.source.is_folder {
            result.report.failures.push(format!(
                "{}: a {} with that name is already there and cannot be replaced by a {}",
                node.source.item.name,
                if existing_folder { "folder" } else { "file" },
                if node.source.is_folder {
                    "folder"
                } else {
                    "file"
                },
            ));
            result.retry_items.push(node.source.clone());
            continue;
        }
        // Replacing a folder merges into it. Undo recycles what a copy added,
        // so a merged folder (which held the user's files) is left out.
        let merged = choice == Some(ConflictChoice::Replace) && existing_folder;
        let (target, replace) = match choice {
            None => (natural, false),
            Some(ConflictChoice::Skip) => {
                result.report.skipped += 1;
                continue;
            }
            Some(ConflictChoice::Replace) => (natural, true),
            Some(ConflictChoice::KeepBoth) => {
                let free = keep_both_name(&name, node.source.is_folder, |candidate| {
                    taken.contains(&candidate.to_lowercase())
                        || std::fs::symlink_metadata(destination.join(candidate)).is_ok()
                });
                (destination.join(free), false)
            }
        };
        if let Some(name) = target.file_name() {
            taken.insert(name.to_string_lossy().to_lowercase());
        }
        if name != node.source.item.name && choice.is_none() {
            result.report.failures.push(format!(
                "{} was saved as {name} because Windows does not allow its name",
                node.source.item.name
            ));
        }
        match pull_node(session.as_mut(), node, &target, replace, &mut meter) {
            Ok(()) => {
                result.report.completed += 1;
                if !merged {
                    result
                        .report
                        .completed_items
                        .push((target.clone(), target.clone()));
                }
                if mode == fs::TransferMode::Move {
                    moved_sources.push(node.source.clone());
                }
            }
            Err(ItemError::Cancelled) => {
                result.report.cancelled = true;
                result.report.cancelled_items += nodes.len() - index;
                result
                    .retry_items
                    .extend(nodes[index..].iter().map(|node| node.source.clone()));
                break;
            }
            Err(ItemError::Failed(error)) => {
                result
                    .report
                    .failures
                    .push(format!("{}: {}", node.source.item.name, error.message));
                result.retry_items.push(node.source.clone());
                if error.kind == PortableErrorKind::Disconnected {
                    result
                        .retry_items
                        .extend(nodes[index + 1..].iter().map(|node| node.source.clone()));
                    break;
                }
            }
        }
    }
    // A folder copy that failed part-way keeps what it copied; a file never
    // leaves a partial behind. Sources leave the device only after their
    // copies are complete.
    for source in moved_sources {
        match delete_tree(session.as_mut(), &source.item, source.is_folder) {
            Ok(()) => {
                if let Some(parent) = source.item.parent() {
                    result.changed.push(parent);
                }
            }
            Err(error) => result.report.failures.push(format!(
                "{} was copied but could not be removed from the {}: {}",
                source.item.name,
                crate::portable_devices::place_word(&source.item.device_id),
                error.message
            )),
        }
    }
    Outcome::Done(result)
}

/// Existing children of a device folder: name (lowercase) to object ID and
/// whether it is a folder.
fn device_children(
    session: &mut dyn PortableSession,
    folder: &PortableItemRef,
) -> Result<Vec<(String, String, bool)>, PortableError> {
    let mut entries = Vec::new();
    session.list(&folder.object_id, &mut |chunk| entries.extend(chunk))?;
    Ok(entries
        .into_iter()
        .map(|entry| (entry.name, entry.object_id, entry.is_folder))
        .collect())
}

fn find_child<'a>(
    children: &'a [(String, String, bool)],
    name: &str,
) -> Option<&'a (String, String, bool)> {
    children.iter().find(|(existing, _, _)| {
        existing.eq_ignore_ascii_case(name) || existing.to_lowercase() == name.to_lowercase()
    })
}

fn local_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn local_bytes(path: &Path) -> u64 {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() => std::fs::read_dir(path)
            .map(|entries| {
                entries
                    .flatten()
                    .map(|entry| local_bytes(&entry.path()))
                    .sum()
            })
            .unwrap_or(0),
        Ok(metadata) => metadata.len(),
        Err(_) => 0,
    }
}

fn largest_local_file(path: &Path) -> Option<(PathBuf, u64)> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() => std::fs::read_dir(path)
            .ok()?
            .flatten()
            .filter_map(|entry| largest_local_file(&entry.path()))
            .max_by_key(|(_, size)| *size),
        Ok(metadata) => Some((path.to_path_buf(), metadata.len())),
        Err(_) => None,
    }
}

/// Write one PC file into a device folder. Nothing is left on the device
/// unless the whole file arrived.
fn push_file(
    session: &mut dyn PortableSession,
    source: &Path,
    parent: &str,
    name: &str,
    meter: &mut Meter<'_, '_>,
) -> Result<String, ItemError> {
    let mut file = std::fs::File::open(source)
        .map_err(|error| io_error(error, format!("Could not open {}", source.display())))?;
    let size = file
        .metadata()
        .map_err(|error| io_error(error, format!("Could not read {}", source.display())))?
        .len();
    let mut writer = session.create_file(parent, name, size)?;
    let mut buffer = vec![0u8; writer.chunk_size().max(1)];
    loop {
        if meter.control.is_cancelled() {
            writer.revert();
            return Err(ItemError::Cancelled);
        }
        let count = match file.read(&mut buffer) {
            Ok(count) => count,
            Err(error) => {
                writer.revert();
                return Err(ItemError::Failed(io_error(
                    error,
                    format!("Could not read {}", source.display()),
                )));
            }
        };
        if count == 0 {
            break;
        }
        if let Err(error) = writer.write_chunk(&buffer[..count]) {
            writer.revert();
            return Err(error.into());
        }
        meter.advance(count as u64);
    }
    Ok(writer.commit()?)
}

/// Copy a PC file or folder into `parent` on the device as `name`.
/// `existing` is the device item already using that name, when the copy
/// replaces it: a folder merges into an existing folder, replacing files of
/// the same name inside it.
fn push_path(
    session: &mut dyn PortableSession,
    source: &Path,
    parent: &PortableItemRef,
    name: &str,
    existing: Option<(String, String, bool)>,
    meter: &mut Meter<'_, '_>,
) -> Result<(), ItemError> {
    let is_folder = std::fs::symlink_metadata(source)
        .map_err(|error| io_error(error, format!("Could not read {}", source.display())))?
        .is_dir();
    if !is_folder {
        return match existing {
            Some((_, old_id, old_is_folder)) => {
                replace_device_file(session, source, parent, name, &old_id, old_is_folder, meter)
            }
            None => push_file(session, source, &parent.object_id, name, meter).map(|_| ()),
        };
    }
    let (folder_id, merging) = match existing {
        Some((_, id, true)) => (id, true),
        Some((_, old_file, false)) => {
            // A folder replaces a file: the file goes first, or the device
            // would hold two items with one name.
            session.delete(&old_file, false)?;
            (session.create_folder(&parent.object_id, name)?, false)
        }
        None => (session.create_folder(&parent.object_id, name)?, false),
    };
    let folder = parent.child(folder_id, name);
    // A merge lists the existing folder once, not once per child.
    let children = if merging {
        device_children(session, &folder)?
    } else {
        Vec::new()
    };
    let mut entries: Vec<PathBuf> = std::fs::read_dir(source)
        .map_err(|error| io_error(error, format!("Could not read {}", source.display())))?
        .flatten()
        .map(|entry| entry.path())
        .collect();
    entries.sort();
    for entry in entries {
        if meter.control.is_cancelled() {
            return Err(ItemError::Cancelled);
        }
        let child_name = local_name(&entry);
        let child_existing = find_child(&children, &child_name).cloned();
        push_path(session, &entry, &folder, &child_name, child_existing, meter)?;
    }
    Ok(())
}

/// Replace an existing device item with a PC file: write the new one under
/// a temporary name, remove the old item (a folder with everything in it),
/// then rename. If the device cannot rename, the new data is kept under the
/// temporary name and reported.
fn replace_device_file(
    session: &mut dyn PortableSession,
    source: &Path,
    parent: &PortableItemRef,
    name: &str,
    old_id: &str,
    old_is_folder: bool,
    meter: &mut Meter<'_, '_>,
) -> Result<(), ItemError> {
    let temporary = format!("{name}{PARTIAL_SUFFIX}");
    let new_id = push_file(session, source, &parent.object_id, &temporary, meter)?;
    if let Err(error) = delete_tree(session, &parent.child(old_id, name), old_is_folder) {
        // Keep the device tidy: the new copy goes, the old item stays.
        return Err(match session.delete(&new_id, false) {
            Ok(()) => error.into(),
            Err(cleanup_error) => ItemError::Failed(PortableError::new(
                error.kind,
                format!(
                    "{}; could not remove temporary copy {temporary}: {}",
                    error.message, cleanup_error.message
                ),
            )),
        });
    }
    session.rename(&new_id, name).map(|_| ()).map_err(|error| {
        ItemError::Failed(PortableError::new(
            error.kind,
            format!(
                "{name} was copied as {temporary} because the {} could not rename it: {}",
                crate::portable_devices::place_word(&parent.device_id),
                error.message
            ),
        ))
    })
}

/// Copy or move PC paths into a device folder.
///
/// Free space and the storage's largest file size are checked before any
/// data moves. A move recycles each PC source only after its copy finished.
pub(crate) fn pc_to_device(
    backend: &dyn PortableBackend,
    sources: &[PathBuf],
    destination: &PortableItemRef,
    mode: fs::TransferMode,
    resolution: Option<&ConflictResolution>,
    control: &Control<'_>,
) -> Outcome<TransferResult> {
    let mut result = TransferResult::default();
    let fail_all = |result: &mut TransferResult, message: String| {
        result.report.operation_error = Some(message);
        result.report.retry_paths = sources.to_vec();
    };
    let mut session = match backend.open(&destination.device_id) {
        Ok(session) => session,
        Err(error) => {
            fail_all(&mut result, error.message);
            return Outcome::Done(result);
        }
    };
    if let Some(storage) = destination.storage() {
        if let Ok(info) = session.storage_info(&storage.object_id) {
            if !info.can_write() {
                fail_all(&mut result, format!("{} is read-only", storage.name));
                return Outcome::Done(result);
            }
            let needed: u64 = sources.iter().map(|source| local_bytes(source)).sum();
            if let Some(free) = info.free_bytes.filter(|free| needed > *free) {
                fail_all(
                    &mut result,
                    format!(
                        "Not enough space on {}: {} needed, {} free",
                        storage.name,
                        fs::format_size(needed).0,
                        fs::format_size(free).0
                    ),
                );
                return Outcome::Done(result);
            }
            if let Some(max) = info.max_object_size {
                if let Some((path, size)) = sources
                    .iter()
                    .filter_map(|source| largest_local_file(source))
                    .max_by_key(|(_, size)| *size)
                    .filter(|(_, size)| *size > max)
                {
                    fail_all(
                        &mut result,
                        format!(
                            "{} ({}) is larger than {} accepts ({})",
                            local_name(&path),
                            fs::format_size(size).0,
                            storage.name,
                            fs::format_size(max).0
                        ),
                    );
                    return Outcome::Done(result);
                }
            }
        }
    }
    let children = match device_children(session.as_mut(), destination) {
        Ok(children) => children,
        Err(error) => {
            fail_all(&mut result, error.message);
            return Outcome::Done(result);
        }
    };
    if resolution.is_none() {
        let clashes: Vec<NameClash> = sources
            .iter()
            .filter_map(|source| {
                let (_, _, is_folder) = find_child(&children, &local_name(source))?;
                Some(NameClash {
                    source: source.clone(),
                    existing_is_folder: *is_folder,
                })
            })
            .collect();
        if !clashes.is_empty() {
            return Outcome::Ask(clashes);
        }
    }
    let empty = ConflictResolution::new();
    let resolution = resolution.unwrap_or(&empty);
    let total = sources.iter().map(|source| local_bytes(source)).sum();
    let mut meter = Meter {
        control,
        done: 0,
        total,
    };
    let mut taken: HashSet<String> = children
        .iter()
        .map(|(name, _, _)| name.to_lowercase())
        .collect();
    let mut moved = Vec::new();
    result.changed.push(destination.clone());
    for (index, source) in sources.iter().enumerate() {
        let name = local_name(source);
        let clash = find_child(&children, &name).is_some();
        let choice = clash.then(|| *resolution.get(source).unwrap_or(&ConflictChoice::KeepBoth));
        let free_name = |taken: &HashSet<String>| {
            keep_both_name(&name, source.is_dir(), |candidate| {
                taken.contains(&candidate.to_lowercase())
            })
        };
        let (final_name, existing) = match choice {
            // Two sources with one name (from search results, say) must not
            // become two device items with one name.
            None if taken.contains(&name.to_lowercase()) => (free_name(&taken), None),
            None => (name.clone(), None),
            Some(ConflictChoice::Skip) => {
                result.report.skipped += 1;
                continue;
            }
            Some(ConflictChoice::Replace) => (name.clone(), find_child(&children, &name).cloned()),
            Some(ConflictChoice::KeepBoth) => (free_name(&taken), None),
        };
        let merge = existing.as_ref().is_some_and(|(_, _, folder)| *folder);
        taken.insert(final_name.to_lowercase());
        match push_path(
            session.as_mut(),
            source,
            destination,
            &final_name,
            existing,
            &mut meter,
        ) {
            Ok(()) => {
                result.report.completed += 1;
                if !merge {
                    result.created.push((destination.clone(), final_name));
                }
                if mode == fs::TransferMode::Move {
                    moved.push(source.clone());
                }
            }
            Err(ItemError::Cancelled) => {
                result.report.cancelled = true;
                result.report.cancelled_items += sources.len() - index;
                result
                    .report
                    .retry_paths
                    .extend(sources[index..].iter().cloned());
                break;
            }
            Err(ItemError::Failed(error)) => {
                result
                    .report
                    .failures
                    .push(format!("{name}: {}", error.message));
                result.report.retry_paths.push(source.clone());
                if error.kind == PortableErrorKind::Disconnected {
                    result
                        .report
                        .retry_paths
                        .extend(sources[index + 1..].iter().cloned());
                    break;
                }
            }
        }
    }
    if !moved.is_empty() {
        let recycled = fs::delete_to_recycle_bin(&moved);
        if recycled.completed_paths.len() < moved.len() {
            result.report.failures.push(format!(
                "Copied to the {}, but {} PC item(s) could not be moved to the Recycle Bin",
                crate::portable_devices::place_word(&destination.device_id),
                moved.len() - recycled.completed_paths.len().min(moved.len())
            ));
        }
        result.report.completed_paths = recycled.completed_paths;
    }
    Outcome::Done(result)
}

/// Permanently delete device items. Devices have no Recycle Bin.
pub(crate) fn delete_items(
    backend: &dyn PortableBackend,
    items: &[PortableSource],
    control: &Control<'_>,
) -> TransferResult {
    let mut result = TransferResult::default();
    let Some(device_id) = items.first().map(|item| item.item.device_id.clone()) else {
        return result;
    };
    let mut session = match backend.open(&device_id) {
        Ok(session) => session,
        Err(error) => {
            result.report.operation_error = Some(error.message);
            return result;
        }
    };
    let total = items.len() as u64;
    for (index, source) in items.iter().enumerate() {
        if control.is_cancelled() {
            result.report.cancelled = true;
            result.report.cancelled_items = items.len() - index;
            break;
        }
        match delete_tree(session.as_mut(), &source.item, source.is_folder) {
            Ok(()) => {
                result.report.completed += 1;
                if let Some(parent) = source.item.parent() {
                    if !result.changed.contains(&parent) {
                        result.changed.push(parent);
                    }
                }
            }
            Err(error) => {
                let disconnected = error.kind == PortableErrorKind::Disconnected;
                result
                    .report
                    .failures
                    .push(format!("{}: {}", source.item.name, error.message));
                if disconnected {
                    break;
                }
            }
        }
        (control.progress)(index as u64 + 1, total);
    }
    result
}

/// The name to use, trimmed, or why it cannot be used. Every later check
/// and the device call use the trimmed name, so `Photos ` cannot slip past
/// a check for `Photos`.
fn check_new_name(name: &str) -> Result<&str, PortableError> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(PortableError::other("Enter a name"));
    }
    if trimmed.contains(['/', '\\']) {
        return Err(PortableError::other("A name cannot contain / or \\"));
    }
    if trimmed == "." || trimmed == ".." {
        return Err(PortableError::other("That name is not allowed"));
    }
    Ok(trimmed)
}

/// Rename a device item, refusing a name already used in its folder.
pub(crate) fn rename_item(
    backend: &dyn PortableBackend,
    item: &PortableItemRef,
    new_name: &str,
) -> Result<PortableItemRef, PortableError> {
    let new_name = check_new_name(new_name)?;
    let parent = item.parent().ok_or_else(|| {
        PortableError::other(format!(
            "The {} itself cannot be renamed",
            crate::portable_devices::place_word(&item.device_id)
        ))
    })?;
    let mut session = backend.open(&item.device_id)?;
    let children = device_children(session.as_mut(), &parent)?;
    let same_item = |object_id: &str| object_id == item.object_id;
    if let Some((existing, id, _)) = find_child(&children, new_name) {
        if !same_item(id) {
            return Err(PortableError::other(format!(
                "{existing} already exists in {}",
                parent.name
            )));
        }
    }
    let renamed = session.rename(&item.object_id, new_name)?;
    Ok(parent.child(renamed, new_name))
}

fn check_writable(
    session: &mut dyn PortableSession,
    parent: &PortableItemRef,
) -> Result<(), PortableError> {
    if let Some(storage) = parent.storage() {
        if let Ok(info) = session.storage_info(&storage.object_id) {
            if !info.can_write() {
                return Err(PortableError::new(
                    PortableErrorKind::AccessDenied,
                    format!("{} is read-only", storage.name),
                ));
            }
        }
    }
    Ok(())
}

fn check_new_child(
    session: &mut dyn PortableSession,
    parent: &PortableItemRef,
    name: &str,
) -> Result<(), PortableError> {
    let children = device_children(session, parent)?;
    if let Some((existing, _, _)) = find_child(&children, name) {
        return Err(PortableError::other(format!(
            "{existing} already exists in {}",
            parent.name
        )));
    }
    Ok(())
}

/// Create a folder on the device.
pub(crate) fn create_folder(
    backend: &dyn PortableBackend,
    parent: &PortableItemRef,
    name: &str,
) -> Result<PortableItemRef, PortableError> {
    let name = check_new_name(name)?;
    let mut session = backend.open(&parent.device_id)?;
    check_writable(session.as_mut(), parent)?;
    check_new_child(session.as_mut(), parent, name)?;
    let id = session.create_folder(&parent.object_id, name)?;
    Ok(parent.child(id, name))
}

/// Create an empty file in a device or server folder.
pub(crate) fn create_empty_file(
    backend: &dyn PortableBackend,
    parent: &PortableItemRef,
    name: &str,
) -> Result<PortableItemRef, PortableError> {
    let name = check_new_name(name)?;
    let mut session = backend.open(&parent.device_id)?;
    check_writable(session.as_mut(), parent)?;
    check_new_child(session.as_mut(), parent, name)?;
    let writer = session.create_file(&parent.object_id, name, 0)?;
    let id = writer.commit()?;
    Ok(parent.child(id, name))
}

/// One selected item for a batch rename on a device or server folder.
#[derive(Clone, Debug)]
pub(crate) struct PortableRenameCandidate {
    pub item: PortableItemRef,
    pub is_folder: bool,
    pub mord: u64,
}

/// One planned rename on a device or server folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PortableRenameOp {
    pub item: PortableItemRef,
    pub is_folder: bool,
    pub from: String,
    pub to: String,
}

/// Dry-run result for a batch rename of device or server items.
#[derive(Clone, Debug, Default)]
pub(crate) struct PortableRenamePlan {
    pub ops: Vec<PortableRenameOp>,
    pub conflicts: Vec<(String, String)>,
    pub unchanged: usize,
    pub missing_dates: usize,
}

/// Build new names for selected device or server items without changing them.
/// `existing_names` lists each parent folder's children, keyed by parent key.
pub(crate) fn plan_rename(
    candidates: &[PortableRenameCandidate],
    existing_names: &HashMap<String, Vec<String>>,
    rule: &crate::rename::RenameRule,
) -> PortableRenamePlan {
    let mut plan = PortableRenamePlan::default();
    let existing: HashMap<String, HashSet<String>> = existing_names
        .iter()
        .map(|(parent, names)| {
            (
                parent.clone(),
                names.iter().map(|name| name.to_lowercase()).collect(),
            )
        })
        .collect();
    let mut targets: HashSet<(String, String)> = HashSet::new();
    let mut seq = 1u32;
    for candidate in candidates {
        let name = candidate.item.name.clone();
        let mut next = if candidate.is_folder {
            if rule.find.is_empty() {
                name.clone()
            } else {
                name.replace(rule.find.as_str(), rule.replace_with.as_str())
            }
        } else {
            let stem = fs::stem_of(&name);
            if rule.find.is_empty() {
                stem.to_string()
            } else {
                stem.replace(rule.find.as_str(), rule.replace_with.as_str())
            }
        };
        if rule.add_date {
            if candidate.mord == 0 {
                plan.missing_dates += 1;
                continue;
            }
            let modified = fs::format_modified(
                std::time::UNIX_EPOCH + std::time::Duration::from_secs(candidate.mord),
            )
            .0;
            let date = modified.split_whitespace().next().unwrap_or("");
            let mut parts = date.split('/');
            let (Some(day), Some(month), Some(year)) = (parts.next(), parts.next(), parts.next())
            else {
                plan.missing_dates += 1;
                continue;
            };
            if parts.next().is_some() {
                plan.missing_dates += 1;
                continue;
            }
            next.push_str(year);
            next.push_str(month);
            next.push_str(day);
        }
        if rule.add_id {
            next.push_str(&format!("-{seq:04}"));
            seq += 1;
        }
        let ext = if candidate.is_folder {
            ""
        } else {
            fs::ext_of(&name)
        };
        if !ext.is_empty() {
            next.push('.');
            next.push_str(ext);
        }
        if next == name {
            plan.unchanged += 1;
            continue;
        }
        let parent_key = candidate
            .item
            .parent()
            .map(|parent| parent.key())
            .unwrap_or_default();
        let target_key = next.to_lowercase();
        let same_item_case_change = next.eq_ignore_ascii_case(&name);
        let occupied = existing
            .get(&parent_key)
            .is_some_and(|names| names.contains(&target_key) && !same_item_case_change);
        if fs::validate_file_name(&next).is_err()
            || !targets.insert((parent_key, target_key))
            || occupied
        {
            plan.conflicts.push((name, next));
            continue;
        }
        plan.ops.push(PortableRenameOp {
            item: candidate.item.clone(),
            is_folder: candidate.is_folder,
            from: name,
            to: next,
        });
    }
    plan
}

/// Outcome of committing a portable batch rename.
pub(crate) struct PortableRenameCommit {
    pub report: crate::rename::RenameCommitReport,
    /// Renames that remain applied after any rollback attempt.
    pub applied: Vec<PortableRenameOp>,
}

/// Run the planned renames, rolling earlier ones back if a later one fails.
pub(crate) fn commit_rename_plan(
    backend: &dyn PortableBackend,
    plan: &PortableRenamePlan,
) -> PortableRenameCommit {
    let mut report = crate::rename::RenameCommitReport::default();
    let Some(first) = plan.ops.first() else {
        return PortableRenameCommit {
            report,
            applied: Vec::new(),
        };
    };
    let display = |op: &PortableRenameOp, name: &str| {
        op.item.parent().map_or_else(
            || PathBuf::from(name),
            |parent| PathBuf::from(parent.display_path()).join(name),
        )
    };
    let mut session = match backend.open(&first.item.device_id) {
        Ok(session) => session,
        Err(error) => {
            report.failures.push(error.message);
            report
                .not_attempted_paths
                .extend(plan.ops.iter().map(|op| display(op, &op.from)));
            return PortableRenameCommit {
                report,
                applied: Vec::new(),
            };
        }
    };
    let mut applied: Vec<(PortableRenameOp, String)> = Vec::new();
    for (index, op) in plan.ops.iter().enumerate() {
        match session.rename(&op.item.object_id, &op.to) {
            Ok(new_id) => applied.push((op.clone(), new_id)),
            Err(error) => {
                report.failures.push(format!(
                    "{}: {}",
                    display(op, &op.from).display(),
                    error.message
                ));
                report
                    .not_attempted_paths
                    .extend(plan.ops[index + 1..].iter().map(|op| display(op, &op.from)));
                break;
            }
        }
    }
    if report.failures.is_empty() {
        report.completed = applied.len();
        report
            .completed_paths
            .extend(applied.iter().map(|(op, _)| display(op, &op.to)));
        return PortableRenameCommit {
            report,
            applied: applied.into_iter().map(|(op, _)| op).collect(),
        };
    }
    let mut still_applied = Vec::new();
    for (op, new_id) in applied.into_iter().rev() {
        match session.rename(&new_id, &op.from) {
            Ok(_) => {
                report.rolled_back += 1;
                report.restored_paths.push(display(&op, &op.from));
            }
            Err(error) => {
                report.completed += 1;
                report.completed_paths.push(display(&op, &op.to));
                report.failures.push(format!(
                    "Could not roll back {} to {}: {}",
                    display(&op, &op.to).display(),
                    display(&op, &op.from).display(),
                    error.message
                ));
                still_applied.push(op);
            }
        }
    }
    still_applied.reverse();
    PortableRenameCommit {
        report,
        applied: still_applied,
    }
}

/// Move items to another folder on the same device or another device.
/// Moves between devices stream the copy to the destination and delete each
/// source only after its copy is complete. Same-device moves use the device's
/// move command; devices that lack it refuse rather than streaming.
/// Whether `folder` is `item` or lies below it on the same device.
fn is_same_or_inside(folder: &PortableItemRef, item: &PortableItemRef) -> bool {
    folder.device_id == item.device_id
        && (folder.object_id == item.object_id
            || folder
                .ancestors
                .iter()
                .any(|ancestor| ancestor.object_id == item.object_id))
}

pub(crate) fn move_within_device(
    backend: &dyn PortableBackend,
    items: &[PortableSource],
    destination: &PortableItemRef,
    resolution: Option<&ConflictResolution>,
    control: &Control<'_>,
) -> Outcome<TransferResult> {
    // A move between devices streams the copy to the destination and removes
    // each source only after its copy is complete.
    if items
        .iter()
        .any(|source| source.item.device_id != destination.device_id)
    {
        return transfer_within(
            backend,
            items,
            destination,
            fs::TransferMode::Move,
            resolution,
            control,
            false,
        );
    }
    let mut result = TransferResult::default();
    if let Some(source) = items
        .iter()
        .find(|source| is_same_or_inside(destination, &source.item))
    {
        result.report.operation_error = Some(format!(
            "{} cannot be moved into itself or one of its own folders",
            source.item.name
        ));
        return Outcome::Done(result);
    }
    let mut session = match backend.open(&destination.device_id) {
        Ok(session) => session,
        Err(error) => {
            result.report.operation_error = Some(error.message);
            return Outcome::Done(result);
        }
    };
    if !session.caps().move_objects {
        result.report.operation_error = Some(format!(
            "{} cannot move items. Copy them, then delete the originals",
            destination.device_name
        ));
        return Outcome::Done(result);
    }
    let children = match device_children(session.as_mut(), destination) {
        Ok(children) => children,
        Err(error) => {
            result.report.operation_error = Some(error.message);
            return Outcome::Done(result);
        }
    };
    // Clash keys are display paths below the device; they never reach the
    // filesystem.
    let clash_key = |source: &PortableSource| PathBuf::from(source.item.display_path());
    let moving = |source: &PortableSource| {
        source.item.parent().as_ref() != Some(destination)
            && find_child(&children, &source.item.name).is_some()
    };
    if resolution.is_none() {
        let clashes: Vec<NameClash> = items
            .iter()
            .filter(|source| moving(source))
            .map(|source| NameClash {
                source: clash_key(source),
                existing_is_folder: find_child(&children, &source.item.name)
                    .is_some_and(|(_, _, folder)| *folder),
            })
            .collect();
        if !clashes.is_empty() {
            return Outcome::Ask(clashes);
        }
    }
    let empty = ConflictResolution::new();
    let resolution = resolution.unwrap_or(&empty);
    let mut taken: HashSet<String> = children
        .iter()
        .map(|(name, _, _)| name.to_lowercase())
        .collect();
    result.changed.push(destination.clone());
    for (index, source) in items.iter().enumerate() {
        if control.is_cancelled() {
            result.report.cancelled = true;
            result.report.cancelled_items = items.len() - index;
            break;
        }
        if source.item.parent().as_ref() == Some(destination) {
            result.report.skipped += 1;
            continue;
        }
        let existing = find_child(&children, &source.item.name).cloned();
        let step = (|| -> Result<Option<String>, PortableError> {
            let mut rename_to = None;
            // A rename can change the object ID (servers use paths).
            let mut current_id = source.item.object_id.clone();
            if let Some((_, existing_id, existing_folder)) = existing {
                match resolution
                    .get(&clash_key(source))
                    .copied()
                    .unwrap_or(ConflictChoice::KeepBoth)
                {
                    ConflictChoice::Skip => return Ok(None),
                    ConflictChoice::Replace => {
                        delete_tree(
                            session.as_mut(),
                            &destination.child(existing_id, source.item.name.clone()),
                            existing_folder,
                        )?;
                    }
                    ConflictChoice::KeepBoth => {
                        let free =
                            keep_both_name(&source.item.name, source.is_folder, |candidate| {
                                taken.contains(&candidate.to_lowercase())
                            });
                        current_id = session.rename(&current_id, &free)?;
                        rename_to = Some(free);
                    }
                }
            }
            if let Err(error) = session.move_object(&current_id, &destination.object_id) {
                // Put the name back, so a failed move leaves nothing changed.
                if rename_to.is_some() {
                    let _ = session.rename(&current_id, &source.item.name);
                }
                return Err(error);
            }
            let final_name = rename_to.unwrap_or_else(|| source.item.name.clone());
            taken.insert(final_name.to_lowercase());
            Ok(Some(final_name))
        })();
        match step {
            Ok(Some(final_name)) => {
                result.report.completed += 1;
                if let Some(from) = source.item.parent() {
                    result.moved.push(PortableChange::Moved {
                        from,
                        to: destination.clone(),
                        name: final_name,
                        original: source.item.name.clone(),
                    });
                }
                if let Some(parent) = source.item.parent() {
                    if !result.changed.contains(&parent) {
                        result.changed.push(parent);
                    }
                }
            }
            Ok(None) => result.report.skipped += 1,
            Err(error) => {
                result
                    .report
                    .failures
                    .push(format!("{}: {}", source.item.name, error.message));
                if error.kind == PortableErrorKind::Disconnected {
                    break;
                }
            }
        }
        (control.progress)(index as u64 + 1, items.len() as u64);
    }
    Outcome::Done(result)
}

type SourceSessions = HashMap<String, Box<dyn PortableSession>>;

fn source_session<'a>(
    backend: &dyn PortableBackend,
    sessions: &'a mut SourceSessions,
    device_id: &str,
) -> Result<&'a mut dyn PortableSession, PortableError> {
    if !sessions.contains_key(device_id) {
        let session = backend.open(device_id)?;
        sessions.insert(device_id.to_string(), session);
    }
    let Some(session) = sessions.get_mut(device_id) else {
        return Err(PortableError::other("Could not open the source"));
    };
    Ok(session.as_mut())
}

fn free_temp_name(name: &str, taken: &HashSet<String>) -> String {
    let mut index = 0u32;
    loop {
        let candidate = if index == 0 {
            format!("{name}{PARTIAL_SUFFIX}")
        } else {
            format!("{name}{PARTIAL_SUFFIX}-{index}")
        };
        if !taken.contains(&candidate.to_lowercase()) {
            return candidate;
        }
        index += 1;
    }
}

fn stream_copy_file(
    source_session: &mut dyn PortableSession,
    destination_session: &mut dyn PortableSession,
    source: &PortableSource,
    parent: &str,
    name: &str,
    meter: &mut Meter<'_, '_>,
) -> Result<String, ItemError> {
    let mut reader = source_session.read(&source.item.object_id)?;
    let mut writer = destination_session.create_file(parent, name, source.size)?;
    let mut buffer = vec![0u8; reader.chunk_size().min(writer.chunk_size()).max(1)];
    loop {
        if meter.control.is_cancelled() {
            writer.revert();
            return Err(ItemError::Cancelled);
        }
        let count = match reader.read_chunk(&mut buffer) {
            Ok(count) => count,
            Err(error) => {
                writer.revert();
                return Err(error.into());
            }
        };
        if count == 0 {
            break;
        }
        if let Err(error) = writer.write_chunk(&buffer[..count]) {
            writer.revert();
            return Err(error.into());
        }
        meter.advance(count as u64);
    }
    Ok(writer.commit()?)
}

fn copy_tree_streamed(
    source_session: &mut dyn PortableSession,
    destination_session: &mut dyn PortableSession,
    node: &Node,
    parent: &PortableItemRef,
    name: &str,
    meter: &mut Meter<'_, '_>,
) -> Result<PortableItemRef, ItemError> {
    if !node.source.is_folder {
        let id = stream_copy_file(
            source_session,
            destination_session,
            &node.source,
            &parent.object_id,
            name,
            meter,
        )?;
        return Ok(parent.child(id, name.to_string()));
    }
    if meter.control.is_cancelled() {
        return Err(ItemError::Cancelled);
    }
    let folder_id = destination_session.create_folder(&parent.object_id, name)?;
    let folder = parent.child(folder_id, name.to_string());
    for child in &node.children {
        if let Err(error) = copy_tree_streamed(
            source_session,
            destination_session,
            child,
            &folder,
            &child.source.item.name,
            meter,
        ) {
            let _ = delete_tree(destination_session, &folder, true);
            return Err(error);
        }
    }
    Ok(folder)
}

#[allow(clippy::too_many_arguments)]
fn replace_streamed_child(
    source_session: &mut dyn PortableSession,
    destination_session: &mut dyn PortableSession,
    node: &Node,
    parent: &PortableItemRef,
    name: &str,
    existing: &(String, String, bool),
    taken: &mut HashSet<String>,
    meter: &mut Meter<'_, '_>,
) -> Result<(), ItemError> {
    let temp = free_temp_name(name, taken);
    let copied = copy_tree_streamed(
        source_session,
        destination_session,
        node,
        parent,
        &temp,
        meter,
    )?;
    let existing_ref = parent.child(existing.1.clone(), name.to_string());
    if let Err(error) = delete_tree(destination_session, &existing_ref, existing.2) {
        let cleanup = delete_tree(destination_session, &copied, node.source.is_folder);
        return Err(match cleanup {
            Ok(()) => error.into(),
            Err(cleanup_error) => ItemError::Failed(PortableError::new(
                error.kind,
                format!(
                    "{}; could not remove temporary copy {temp}: {}",
                    error.message, cleanup_error.message
                ),
            )),
        });
    }
    destination_session
        .rename(&copied.object_id, name)
        .map_err(|error| {
            ItemError::Failed(PortableError::new(
                error.kind,
                format!(
                    "{name} was copied as {temp} because the {} could not rename it: {}",
                    crate::portable_devices::place_word(&parent.device_id),
                    error.message
                ),
            ))
        })?;
    taken.insert(name.to_lowercase());
    Ok(())
}

/// Merge a source folder into an existing destination folder, replacing
/// matching files and merging matching subfolders while keeping other items.
fn merge_folder_streamed(
    source_session: &mut dyn PortableSession,
    destination_session: &mut dyn PortableSession,
    node: &Node,
    destination_folder: &PortableItemRef,
    meter: &mut Meter<'_, '_>,
) -> Result<(), ItemError> {
    if !node.source.is_folder {
        return Err(ItemError::Failed(PortableError::other(
            "Only a folder can be merged into another folder",
        )));
    }
    if meter.control.is_cancelled() {
        return Err(ItemError::Cancelled);
    }
    let children = device_children(destination_session, destination_folder)?;
    let mut taken: HashSet<String> = children
        .iter()
        .map(|(name, _, _)| name.to_lowercase())
        .collect();
    for child in &node.children {
        if meter.control.is_cancelled() {
            return Err(ItemError::Cancelled);
        }
        let name = child.source.item.name.clone();
        if let Some(existing) = find_child(&children, &name).cloned() {
            if existing.2 && child.source.is_folder {
                let existing_folder =
                    destination_folder.child(existing.1.clone(), existing.0.clone());
                merge_folder_streamed(
                    source_session,
                    destination_session,
                    child,
                    &existing_folder,
                    meter,
                )?;
                taken.insert(name.to_lowercase());
            } else {
                replace_streamed_child(
                    source_session,
                    destination_session,
                    child,
                    destination_folder,
                    &name,
                    &existing,
                    &mut taken,
                    meter,
                )?;
            }
        } else {
            copy_tree_streamed(
                source_session,
                destination_session,
                child,
                destination_folder,
                &name,
                meter,
            )?;
            taken.insert(name.to_lowercase());
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn streamed_copy_item(
    backend: &dyn PortableBackend,
    source_sessions: &mut SourceSessions,
    destination_session: &mut dyn PortableSession,
    destination: &PortableItemRef,
    source: &PortableSource,
    node: Option<Node>,
    target_name: &str,
    meter: &mut Meter<'_, '_>,
) -> Result<PortableItemRef, ItemError> {
    let node = match node {
        Some(node) => node,
        None => {
            let session = source_session(backend, source_sessions, &source.item.device_id)?;
            let walked = walk_source_device(session, source.clone(), meter.control)?;
            meter.total = meter.total.saturating_add(walked.bytes());
            walked
        }
    };
    let session = source_session(backend, source_sessions, &source.item.device_id)?;
    copy_tree_streamed(
        session,
        destination_session,
        &node,
        destination,
        target_name,
        meter,
    )
}

/// Copy items to another folder on the same device or another device.
/// Same-device backends with a native copy use it (WebDAV COPY); others
/// stream the bytes through the file operations layer.
pub(crate) fn copy_within_device(
    backend: &dyn PortableBackend,
    items: &[PortableSource],
    destination: &PortableItemRef,
    resolution: Option<&ConflictResolution>,
    control: &Control<'_>,
) -> Outcome<TransferResult> {
    transfer_within(
        backend,
        items,
        destination,
        fs::TransferMode::Copy,
        resolution,
        control,
        false,
    )
}

/// Duplicate items beside their originals, giving copies Explorer-style names.
pub(crate) fn duplicate_within_device(
    backend: &dyn PortableBackend,
    items: &[PortableSource],
    destination: &PortableItemRef,
    control: &Control<'_>,
) -> Outcome<TransferResult> {
    transfer_within(
        backend,
        items,
        destination,
        fs::TransferMode::Copy,
        None,
        control,
        true,
    )
}

/// Copy or move items between device folders. Cross-device moves stream the
/// destination copy and delete each source only after its copy completes.
fn transfer_within(
    backend: &dyn PortableBackend,
    items: &[PortableSource],
    destination: &PortableItemRef,
    mode: fs::TransferMode,
    resolution: Option<&ConflictResolution>,
    control: &Control<'_>,
    duplicate: bool,
) -> Outcome<TransferResult> {
    let mut result = TransferResult::default();
    if let Some(source) = items
        .iter()
        .find(|source| is_same_or_inside(destination, &source.item))
    {
        result.report.operation_error = Some(format!(
            "{} cannot be {} into itself or one of its own folders",
            source.item.name,
            match mode {
                fs::TransferMode::Copy => "copied",
                fs::TransferMode::Move => "moved",
            }
        ));
        return Outcome::Done(result);
    }
    let already_there = |source: &PortableSource| {
        mode == fs::TransferMode::Move
            && source.item.device_id == destination.device_id
            && source.item.parent().as_ref() == Some(destination)
    };
    let mut destination_session = match backend.open(&destination.device_id) {
        Ok(session) => session,
        Err(error) => {
            result.report.operation_error = Some(error.message);
            result.retry_items = items.to_vec();
            return Outcome::Done(result);
        }
    };
    let destination_caps = destination_session.caps();
    let children = match device_children(destination_session.as_mut(), destination) {
        Ok(children) => children,
        Err(error) => {
            result.report.operation_error = Some(error.message);
            result.retry_items = items.to_vec();
            return Outcome::Done(result);
        }
    };
    let clash_key = |source: &PortableSource| PathBuf::from(source.item.display_path());
    if !duplicate && resolution.is_none() {
        let clashes: Vec<NameClash> = items
            .iter()
            .filter(|source| !already_there(source))
            .filter_map(|source| {
                find_child(&children, &source.item.name).map(|(_, _, folder)| NameClash {
                    source: clash_key(source),
                    existing_is_folder: *folder,
                })
            })
            .collect();
        if !clashes.is_empty() {
            return Outcome::Ask(clashes);
        }
    }
    let empty = ConflictResolution::new();
    let resolution = resolution.unwrap_or(&empty);
    let mut taken: HashSet<String> = children
        .iter()
        .map(|(name, _, _)| name.to_lowercase())
        .collect();
    result.changed.push(destination.clone());
    let replace_choice = |source: &PortableSource| {
        resolution
            .get(&clash_key(source))
            .copied()
            .unwrap_or(ConflictChoice::KeepBoth)
    };
    let merges_existing = |source: &PortableSource| {
        if duplicate
            || mode != fs::TransferMode::Copy
            || !source.is_folder
            || replace_choice(source) != ConflictChoice::Replace
        {
            return false;
        }
        let Some((_, existing_id, existing_folder)) = find_child(&children, &source.item.name)
        else {
            return false;
        };
        if !*existing_folder {
            return false;
        }
        !(source.item.device_id == destination.device_id && existing_id == &source.item.object_id)
    };
    let mut source_sessions = SourceSessions::new();
    let mut stream_nodes: Vec<Option<Node>> = (0..items.len()).map(|_| None).collect();
    let mut prewalk_failures: Vec<Option<PortableError>> = (0..items.len()).map(|_| None).collect();
    let mut total_stream_bytes = 0u64;
    let mut native_copy_supported = destination_caps.copy_objects;
    for (index, source) in items.iter().enumerate() {
        let native = mode == fs::TransferMode::Copy
            && source.item.device_id == destination.device_id
            && native_copy_supported
            && !merges_existing(source);
        if native || already_there(source) {
            continue;
        }
        if control.is_cancelled() {
            result.report.cancelled = true;
            result.report.cancelled_items = items.len();
            result.retry_items = items.to_vec();
            return Outcome::Done(result);
        }
        let session = match source_session(backend, &mut source_sessions, &source.item.device_id) {
            Ok(session) => session,
            Err(error) => {
                let disconnected = error.kind == PortableErrorKind::Disconnected;
                prewalk_failures[index] = Some(error);
                if disconnected {
                    break;
                }
                continue;
            }
        };
        match walk_source_device(session, source.clone(), control) {
            Ok(node) => {
                total_stream_bytes = total_stream_bytes.saturating_add(node.bytes());
                stream_nodes[index] = Some(node);
            }
            Err(ItemError::Cancelled) => {
                result.report.cancelled = true;
                result.report.cancelled_items = items.len();
                result.retry_items = items.to_vec();
                return Outcome::Done(result);
            }
            Err(ItemError::Failed(error)) => {
                let disconnected = error.kind == PortableErrorKind::Disconnected;
                prewalk_failures[index] = Some(error);
                if disconnected {
                    break;
                }
            }
        }
    }
    let mut meter = Meter {
        control,
        done: 0,
        total: total_stream_bytes,
    };
    let mut replaced_existing: HashSet<String> = HashSet::new();
    for (index, source) in items.iter().enumerate() {
        if control.is_cancelled() {
            result.report.cancelled = true;
            result.report.cancelled_items += items.len() - index;
            result.retry_items.extend(items[index..].iter().cloned());
            break;
        }
        if already_there(source) {
            result.report.skipped += 1;
            continue;
        }
        if let Some(error) = prewalk_failures[index].take() {
            let disconnected = error.kind == PortableErrorKind::Disconnected;
            result
                .report
                .failures
                .push(format!("{}: {}", source.item.name, error.message));
            result.retry_items.push(source.clone());
            if disconnected {
                result
                    .retry_items
                    .extend(items[index + 1..].iter().cloned());
                break;
            }
            continue;
        }
        let existing = if duplicate {
            None
        } else {
            find_child(&children, &source.item.name).cloned()
        };
        let choice = existing.as_ref().map(|_| replace_choice(source));
        let mut final_name = if duplicate {
            duplicate_copy_name(&source.item.name, source.is_folder, &mut taken)
        } else {
            source.item.name.clone()
        };
        let mut replace_plan: Option<(String, String, bool)> = None;
        let mut merge_plan: Option<(String, String)> = None;
        if !duplicate {
            match choice {
                Some(ConflictChoice::Skip) => {
                    result.report.skipped += 1;
                    continue;
                }
                Some(ConflictChoice::Replace) => {
                    if let Some((existing_name, existing_id, existing_folder)) = existing.as_ref() {
                        if source.item.device_id == destination.device_id
                            && existing_id == &source.item.object_id
                        {
                            result.report.skipped += 1;
                            continue;
                        }
                        if replaced_existing.contains(existing_id) {
                            final_name =
                                keep_both_name(&source.item.name, source.is_folder, |candidate| {
                                    taken.contains(&candidate.to_lowercase())
                                });
                        } else if mode == fs::TransferMode::Copy
                            && *existing_folder
                            && source.is_folder
                        {
                            merge_plan = Some((existing_id.clone(), existing_name.clone()));
                        } else {
                            replace_plan = Some((
                                existing_name.clone(),
                                existing_id.clone(),
                                *existing_folder,
                            ));
                        }
                    }
                }
                Some(ConflictChoice::KeepBoth) => {
                    final_name = keep_both_name(&source.item.name, source.is_folder, |candidate| {
                        taken.contains(&candidate.to_lowercase())
                    });
                }
                None if taken.contains(&source.item.name.to_lowercase()) => {
                    final_name = keep_both_name(&source.item.name, source.is_folder, |candidate| {
                        taken.contains(&candidate.to_lowercase())
                    });
                }
                None => {}
            }
        }
        if let Some((existing_id, existing_name)) = merge_plan {
            let merge_result = (|| -> Result<(), ItemError> {
                let node = match stream_nodes[index].take() {
                    Some(node) => node,
                    None => {
                        let session =
                            source_session(backend, &mut source_sessions, &source.item.device_id)?;
                        let walked = walk_source_device(session, source.clone(), meter.control)?;
                        meter.total = meter.total.saturating_add(walked.bytes());
                        walked
                    }
                };
                let session =
                    source_session(backend, &mut source_sessions, &source.item.device_id)?;
                let existing_folder = destination.child(existing_id.clone(), existing_name.clone());
                merge_folder_streamed(
                    session,
                    destination_session.as_mut(),
                    &node,
                    &existing_folder,
                    &mut meter,
                )
            })();
            match merge_result {
                Ok(()) => {
                    replaced_existing.insert(existing_id);
                    result.report.completed += 1;
                    if meter.total == 0 {
                        (control.progress)(
                            result.report.completed as u64,
                            items.len().max(1) as u64,
                        );
                    }
                }
                Err(ItemError::Cancelled) => {
                    result.report.cancelled = true;
                    result.report.cancelled_items += items.len() - index;
                    result.retry_items.extend(items[index..].iter().cloned());
                    break;
                }
                Err(ItemError::Failed(error)) => {
                    let disconnected = error.kind == PortableErrorKind::Disconnected;
                    result
                        .report
                        .failures
                        .push(format!("{}: {}", source.item.name, error.message));
                    result.retry_items.push(source.clone());
                    if disconnected {
                        result
                            .retry_items
                            .extend(items[index + 1..].iter().cloned());
                        break;
                    }
                }
            }
            continue;
        }
        let temp_name = replace_plan
            .as_ref()
            .map(|_| free_temp_name(&source.item.name, &taken));
        let target_name = temp_name.clone().unwrap_or_else(|| final_name.clone());
        let same_device = source.item.device_id == destination.device_id;
        let native = mode == fs::TransferMode::Copy && same_device && native_copy_supported;
        let copied = if native {
            let copy_result = if target_name == source.item.name {
                destination_session.copy_object(&source.item.object_id, &destination.object_id)
            } else {
                destination_session.copy_object_as(
                    &source.item.object_id,
                    &destination.object_id,
                    &target_name,
                )
            };
            match copy_result {
                Ok(id) => Ok(destination.child(id, target_name.clone())),
                Err(error) if error.kind == PortableErrorKind::NotSupported => {
                    native_copy_supported = false;
                    let node = stream_nodes[index].take();
                    streamed_copy_item(
                        backend,
                        &mut source_sessions,
                        destination_session.as_mut(),
                        destination,
                        source,
                        node,
                        &target_name,
                        &mut meter,
                    )
                }
                Err(error) => Err(ItemError::from(error)),
            }
        } else {
            let node = stream_nodes[index].take();
            streamed_copy_item(
                backend,
                &mut source_sessions,
                destination_session.as_mut(),
                destination,
                source,
                node,
                &target_name,
                &mut meter,
            )
        };
        let copied = match copied {
            Ok(copied) => copied,
            Err(ItemError::Cancelled) => {
                result.report.cancelled = true;
                result.report.cancelled_items += items.len() - index;
                result.retry_items.extend(items[index..].iter().cloned());
                break;
            }
            Err(ItemError::Failed(error)) => {
                result
                    .report
                    .failures
                    .push(format!("{}: {}", source.item.name, error.message));
                result.retry_items.push(source.clone());
                if error.kind == PortableErrorKind::Disconnected {
                    result
                        .retry_items
                        .extend(items[index + 1..].iter().cloned());
                    break;
                }
                continue;
            }
        };
        if let Some((_, existing_id, existing_folder)) = replace_plan {
            let existing_ref = destination.child(existing_id.clone(), source.item.name.clone());
            if let Err(error) =
                delete_tree(destination_session.as_mut(), &existing_ref, existing_folder)
            {
                result
                    .report
                    .failures
                    .push(format!("{}: {}", source.item.name, error.message));
                match delete_tree(destination_session.as_mut(), &copied, source.is_folder) {
                    Ok(()) => {}
                    Err(cleanup_error) => {
                        result.report.failures.push(format!(
                            "{}: {target_name}: {}",
                            source.item.name, cleanup_error.message
                        ));
                        result
                            .created
                            .push((destination.clone(), target_name.clone()));
                        result.copied.push((
                            source.item.clone(),
                            destination.clone(),
                            target_name.clone(),
                        ));
                        taken.insert(target_name.to_lowercase());
                    }
                }
                result.retry_items.push(source.clone());
                if error.kind == PortableErrorKind::Disconnected {
                    result
                        .retry_items
                        .extend(items[index + 1..].iter().cloned());
                    break;
                }
                continue;
            }
            replaced_existing.insert(existing_id);
            if let Err(error) = destination_session.rename(&copied.object_id, &final_name) {
                result.report.failures.push(format!(
                    "{}: {final_name} was copied as {target_name} because the {} could not rename it: {}",
                    source.item.name,
                    crate::portable_devices::place_word(&destination.device_id),
                    error.message
                ));
                result
                    .created
                    .push((destination.clone(), target_name.clone()));
                result.copied.push((
                    source.item.clone(),
                    destination.clone(),
                    target_name.clone(),
                ));
                taken.insert(target_name.to_lowercase());
                result.retry_items.push(source.clone());
                if error.kind == PortableErrorKind::Disconnected {
                    result
                        .retry_items
                        .extend(items[index + 1..].iter().cloned());
                    break;
                }
                continue;
            }
        }
        result.report.completed += 1;
        if mode == fs::TransferMode::Move {
            match source_session(backend, &mut source_sessions, &source.item.device_id)
                .and_then(|session| delete_tree(session, &source.item, source.is_folder))
            {
                Ok(()) => {
                    if let Some(from) = source.item.parent() {
                        result.moved.push(PortableChange::Moved {
                            from: from.clone(),
                            to: destination.clone(),
                            name: final_name.clone(),
                            original: source.item.name.clone(),
                        });
                        if !result.changed.contains(&from) {
                            result.changed.push(from);
                        }
                    }
                }
                Err(error) => {
                    // The destination copy is complete. Leave it and the
                    // source as they are; a partially deleted source folder
                    // must not be paired with an undo that removes the copy.
                    result.report.failures.push(format!(
                        "{} was copied to the {} but could not be removed from the {}: {}",
                        source.item.name,
                        crate::portable_devices::place_word(&destination.device_id),
                        crate::portable_devices::place_word(&source.item.device_id),
                        error.message
                    ));
                }
            }
        } else {
            result
                .created
                .push((destination.clone(), final_name.clone()));
            result
                .copied
                .push((source.item.clone(), destination.clone(), final_name.clone()));
        }
        taken.insert(final_name.to_lowercase());
        if meter.total == 0 {
            (control.progress)(result.report.completed as u64, items.len().max(1) as u64);
        }
    }
    Outcome::Done(result)
}

/// A device change that undo can reverse. Items are found again by folder
/// and name, because object IDs can change when a phone reconnects.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PortableChange {
    Created {
        parent: PortableItemRef,
        name: String,
    },
    /// A copy within or between device folders. Undo removes the copy; redo
    /// copies `source` again into `destination` under `name`.
    Copied {
        source: PortableItemRef,
        destination: PortableItemRef,
        name: String,
    },
    Renamed {
        parent: PortableItemRef,
        from: String,
        to: String,
    },
    /// `original` became `name` when Keep both renamed it on the way.
    /// `from` and `to` may be on different devices.
    Moved {
        from: PortableItemRef,
        to: PortableItemRef,
        name: String,
        original: String,
    },
}

impl PortableChange {
    pub(crate) fn folders(&self) -> Vec<PortableItemRef> {
        match self {
            Self::Created { parent, .. } | Self::Renamed { parent, .. } => vec![parent.clone()],
            Self::Copied { destination, .. } => vec![destination.clone()],
            Self::Moved { from, to, .. } => vec![from.clone(), to.clone()],
        }
    }

    /// The server path this change moved when it was applied (`applied`)
    /// or undone. Server object IDs are paths, so every open location below
    /// a renamed or moved server folder has to follow it. Phones keep their
    /// object IDs and need nothing.
    pub(crate) fn server_path_move(&self, applied: bool) -> Option<crate::webdav::ServerPathMove> {
        let (device, old, new) = match self {
            Self::Created { .. } | Self::Copied { .. } => return None,
            Self::Renamed { parent, from, to } => (
                parent,
                crate::webdav::path::join(&parent.object_id, from),
                crate::webdav::path::join(&parent.object_id, to),
            ),
            Self::Moved { from, to, .. } if from.device_id != to.device_id => return None,
            Self::Moved {
                from,
                to,
                name,
                original,
            } => (
                from,
                crate::webdav::path::join(&from.object_id, original),
                crate::webdav::path::join(&to.object_id, name),
            ),
        };
        if !crate::webdav::is_server_device(&device.device_id) {
            return None;
        }
        let (from, to) = if applied { (old, new) } else { (new, old) };
        Some(crate::webdav::ServerPathMove {
            device_id: device.device_id.clone(),
            device_name: device.device_name.clone(),
            from,
            to,
        })
    }
}

fn find_named(
    session: &mut dyn PortableSession,
    parent: &PortableItemRef,
    name: &str,
) -> Result<(PortableItemRef, bool), PortableError> {
    let children = device_children(session, parent)?;
    let (found, id, folder) = children
        .into_iter()
        .find(|(existing, _, _)| existing == name)
        .ok_or_else(|| {
            PortableError::new(
                PortableErrorKind::NotFound,
                format!("{name} is no longer in {}", parent.name),
            )
        })?;
    Ok((parent.child(id, found), folder))
}

/// Undo (or redo) one device change.
fn redo_copy(
    backend: &dyn PortableBackend,
    source: &PortableItemRef,
    destination: &PortableItemRef,
    name: &str,
) -> Result<(), PortableError> {
    let parent = source.parent().ok_or_else(|| {
        PortableError::other(format!("{} has no folder to copy from", source.name))
    })?;
    let (resolved, is_folder) = {
        let mut source_session = backend.open(&source.device_id)?;
        find_named(source_session.as_mut(), &parent, &source.name)?
    };
    if source.device_id == destination.device_id {
        let mut session = backend.open(&destination.device_id)?;
        if session.caps().copy_objects {
            match session.copy_object_as(&resolved.object_id, &destination.object_id, name) {
                Ok(_) => return Ok(()),
                Err(error) if error.kind == PortableErrorKind::NotSupported => {}
                Err(error) => return Err(error),
            }
        }
    }
    let mut item = resolved;
    item.name = name.to_string();
    let portable_source = PortableSource {
        item,
        is_folder,
        size: 0,
        modified: None,
    };
    let never = || false;
    let ignore = |_: u64, _: u64| {};
    let control = Control {
        cancelled: &never,
        progress: &ignore,
    };
    match copy_within_device(backend, &[portable_source], destination, None, &control) {
        Outcome::Ask(_) => Err(PortableError::other(format!(
            "{name} already exists in {}",
            destination.name
        ))),
        Outcome::Done(result) => {
            if result.report.completed > 0
                && result.report.failures.is_empty()
                && result.report.operation_error.is_none()
                && !result.report.cancelled
            {
                Ok(())
            } else {
                let message = result
                    .report
                    .failures
                    .first()
                    .cloned()
                    .or(result.report.operation_error.clone())
                    .unwrap_or_else(|| format!("Could not copy {name} again"));
                Err(PortableError::other(message))
            }
        }
    }
}

pub(crate) fn apply_change(
    backend: &dyn PortableBackend,
    change: &PortableChange,
    redo: bool,
) -> Result<(), PortableError> {
    if let PortableChange::Copied {
        source,
        destination,
        name,
    } = change
    {
        if redo {
            return redo_copy(backend, source, destination, name);
        }
    }
    if let PortableChange::Moved {
        from,
        to,
        name,
        original,
    } = change
    {
        if from.device_id != to.device_id {
            return apply_moved_across_devices(backend, from, to, name, original, redo);
        }
    }
    let device = match change {
        PortableChange::Created { parent, .. } | PortableChange::Renamed { parent, .. } => {
            &parent.device_id
        }
        PortableChange::Copied { destination, .. } => &destination.device_id,
        PortableChange::Moved { from, .. } => &from.device_id,
    };
    let mut session = backend.open(device)?;
    let session = session.as_mut();
    let result = match (change, redo) {
        (PortableChange::Created { parent, name }, false) => find_named(session, parent, name)
            .and_then(|(item, folder)| delete_tree(session, &item, folder)),
        (PortableChange::Created { name, .. }, true) => Err(PortableError::other(format!(
            "{name} was deleted from the {} and cannot be created again",
            crate::portable_devices::place_word(device)
        ))),
        (
            PortableChange::Copied {
                destination, name, ..
            },
            false,
        ) => find_named(session, destination, name)
            .and_then(|(item, folder)| delete_tree(session, &item, folder)),
        (
            PortableChange::Copied {
                source,
                destination,
                name,
            },
            true,
        ) => session
            .copy_object_as(&source.object_id, &destination.object_id, name)
            .map(|_| ()),
        (PortableChange::Renamed { parent, from, to }, redo) => {
            let (current, wanted) = if redo { (from, to) } else { (to, from) };
            find_named(session, parent, current)
                .and_then(|(item, _)| session.rename(&item.object_id, wanted).map(|_| ()))
        }
        (
            PortableChange::Moved {
                from,
                to,
                name,
                original,
            },
            redo,
        ) => {
            let (source, target, current, wanted) = if redo {
                (from, to, original, name)
            } else {
                (to, from, name, original)
            };
            // Rename while the item is in a folder where the new name is free:
            // before moving on redo, after moving back on undo.
            // Each step returns the item's ID afterwards, which changes on
            // servers, where IDs are paths.
            find_named(session, source, current).and_then(|(item, _)| {
                let mut id = item.object_id;
                if redo && current != wanted {
                    id = session.rename(&id, wanted)?;
                }
                id = session.move_object(&id, &target.object_id)?;
                if !redo && current != wanted {
                    session.rename(&id, wanted)?;
                }
                Ok(())
            })
        }
    };
    result
}

/// Undo or redo a move between devices by streaming the copy back or forward
/// and deleting the old copy only after the new one is complete.
fn apply_moved_across_devices(
    backend: &dyn PortableBackend,
    from: &PortableItemRef,
    to: &PortableItemRef,
    name: &str,
    original: &str,
    redo: bool,
) -> Result<(), PortableError> {
    let (source, target, current, wanted) = if redo {
        (from, to, original, name)
    } else {
        (to, from, name, original)
    };
    let mut source_session = backend.open(&source.device_id)?;
    let mut target_session = backend.open(&target.device_id)?;
    let (found, source_is_folder) = find_named(source_session.as_mut(), source, current)?;
    let target_children = device_children(target_session.as_mut(), target)?;
    if let Some((existing, _, _)) = find_child(&target_children, wanted) {
        return Err(PortableError::other(format!(
            "{existing} already exists in {}",
            target.name
        )));
    }
    let never = || false;
    let ignore = |_, _| {};
    let control = Control {
        cancelled: &never,
        progress: &ignore,
    };
    let source_item = PortableSource {
        item: found.clone(),
        is_folder: source_is_folder,
        size: 0,
        modified: None,
    };
    let node = walk_source_device(source_session.as_mut(), source_item, &control)
        .map_err(into_portable_error)?;
    let mut meter = Meter {
        control: &control,
        done: 0,
        total: node.bytes(),
    };
    copy_tree_streamed(
        source_session.as_mut(),
        target_session.as_mut(),
        &node,
        target,
        wanted,
        &mut meter,
    )
    .map_err(into_portable_error)?;
    if let Err(error) = delete_tree(source_session.as_mut(), &found, source_is_folder) {
        // Keep the complete new copy: deleting it could lose items already
        // removed from a source folder that failed part-way through.
        return Err(PortableError::new(
            error.kind,
            format!(
                "{}; the complete copy is still in {}",
                error.message, target.name
            ),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::portable_devices::mock::MockBackend;
    use crate::portable_devices::{DeviceCaps, PortableDevice, StorageAccess};
    use std::cell::Cell;
    use std::collections::HashMap;

    struct TwoDevices {
        first: MockBackend,
        second: MockBackend,
    }

    impl PortableBackend for TwoDevices {
        fn discover(&self) -> Result<Vec<PortableDevice>, PortableError> {
            let mut devices = self.first.discover()?;
            devices.extend(self.second.discover()?);
            Ok(devices)
        }

        fn open(&self, device_id: &str) -> Result<Box<dyn PortableSession>, PortableError> {
            if self.first.device().id == device_id {
                self.first.open(device_id)
            } else {
                self.second.open(device_id)
            }
        }
    }

    fn quiet() -> (impl Fn() -> bool, impl Fn(u64, u64)) {
        (|| false, |_, _| {})
    }

    fn source(mock: &MockBackend, item: &PortableItemRef) -> PortableSource {
        let data = mock.data(item);
        PortableSource {
            item: item.clone(),
            is_folder: mock.is_folder(item),
            size: data.map_or(0, |data| data.len() as u64),
            modified: Some(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_600_000_000)),
        }
    }

    fn done<T>(outcome: Outcome<T>) -> T {
        match outcome {
            Outcome::Done(value) => value,
            Outcome::Ask(clashes) => panic!("unexpected question about {clashes:?}"),
        }
    }

    fn temp_dir(name: &str) -> crate::test_support::TestPath {
        let dir = crate::test_support::TestPath::new(std::env::temp_dir().join(format!(
            "drift-portable-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        )));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn device_names_are_made_safe_for_windows() {
        assert_eq!(windows_safe_name("a:b?.txt"), "a_b_.txt");
        assert_eq!(windows_safe_name("trailing. "), "trailing");
        assert_eq!(windows_safe_name("con.txt"), "_con.txt");
        assert_eq!(windows_safe_name("COM1"), "_COM1");
        assert_eq!(windows_safe_name("COM0"), "COM0");
        assert_eq!(windows_safe_name("相片.jpg"), "相片.jpg");
        assert_eq!(windows_safe_name("..."), "_");
        assert_eq!(
            keep_both_name("IMG.jpg", false, |name| name == "IMG (2).jpg"),
            "IMG (3).jpg"
        );
        assert_eq!(keep_both_name("Camera", true, |_| false), "Camera (2)");
    }

    #[test]
    fn copies_a_device_tree_with_byte_progress_and_timestamps() {
        let mock = MockBackend::phone();
        let storage = mock.storage_root();
        let dcim = mock.folder(&storage, "DCIM");
        let camera = mock.folder(&dcim, "Camera");
        mock.file(&camera, "IMG_1.jpg", b"0123456789");
        mock.file(&camera, "相片 2.jpg", b"abcdef");
        mock.file(&dcim, "notes:1.txt", b"hi");
        let destination = temp_dir("pull");
        let reported = Cell::new((0, 0));
        let (cancelled, _) = quiet();
        let progress = |done, total| reported.set((done, total));
        let result = done(device_to_pc(
            &mock,
            &[PortableSource {
                item: dcim.clone(),
                is_folder: true,
                size: 0,
                modified: None,
            }],
            &destination,
            fs::TransferMode::Copy,
            None,
            &Control {
                cancelled: &cancelled,
                progress: &progress,
            },
        ));
        assert_eq!(result.report.completed, 1);
        assert!(
            result.report.failures.is_empty(),
            "{:?}",
            result.report.failures
        );
        assert_eq!(reported.get(), (18, 18));
        let camera_dir = destination.join("DCIM").join("Camera");
        assert_eq!(
            std::fs::read(camera_dir.join("IMG_1.jpg")).unwrap(),
            b"0123456789"
        );
        assert_eq!(
            std::fs::read(camera_dir.join("相片 2.jpg")).unwrap(),
            b"abcdef"
        );
        assert_eq!(
            std::fs::read(destination.join("DCIM").join("notes_1.txt")).unwrap(),
            b"hi"
        );
        let modified = std::fs::metadata(camera_dir.join("IMG_1.jpg"))
            .unwrap()
            .modified()
            .unwrap();
        assert_eq!(
            modified,
            std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_600_000_000)
        );
        assert!(mock.exists(&dcim), "a copy keeps the device original");
    }

    #[test]
    fn name_clashes_are_asked_then_answered_per_item() {
        let mock = MockBackend::phone();
        let storage = mock.storage_root();
        let a = mock.file(&storage, "a.jpg", b"new-a");
        let b = mock.file(&storage, "b.jpg", b"new-b");
        let c = mock.file(&storage, "c.jpg", b"new-c");
        let destination = temp_dir("clash");
        for name in ["a.jpg", "b.jpg", "c.jpg"] {
            std::fs::write(destination.join(name), b"old").unwrap();
        }
        let sources: Vec<PortableSource> = [&a, &b, &c]
            .iter()
            .map(|item| source(&mock, item))
            .collect();
        let (cancelled, progress) = quiet();
        let control = Control {
            cancelled: &cancelled,
            progress: &progress,
        };
        let Outcome::Ask(clashes) = device_to_pc(
            &mock,
            &sources,
            &destination,
            fs::TransferMode::Copy,
            None,
            &control,
        ) else {
            panic!("clashes should be asked about first");
        };
        assert_eq!(clashes.len(), 3);
        assert_eq!(std::fs::read(destination.join("a.jpg")).unwrap(), b"old");

        let answers: ConflictResolution = HashMap::from([
            (destination.join("a.jpg"), ConflictChoice::Replace),
            (destination.join("b.jpg"), ConflictChoice::Skip),
            (destination.join("c.jpg"), ConflictChoice::KeepBoth),
        ]);
        let result = done(device_to_pc(
            &mock,
            &sources,
            &destination,
            fs::TransferMode::Copy,
            Some(&answers),
            &control,
        ));
        assert_eq!((result.report.completed, result.report.skipped), (2, 1));
        assert_eq!(std::fs::read(destination.join("a.jpg")).unwrap(), b"new-a");
        assert_eq!(std::fs::read(destination.join("b.jpg")).unwrap(), b"old");
        assert_eq!(std::fs::read(destination.join("c.jpg")).unwrap(), b"old");
        assert_eq!(
            std::fs::read(destination.join("c (2).jpg")).unwrap(),
            b"new-c"
        );
    }

    #[test]
    fn cancel_and_disconnect_leave_no_partial_file_and_keep_the_original() {
        let mock = MockBackend::phone();
        let storage = mock.storage_root();
        let video = mock.file(&storage, "video.mp4", &[7u8; 64]);
        let other = mock.file(&storage, "other.jpg", b"later");
        let destination = temp_dir("cancel");
        std::fs::write(destination.join("video.mp4"), b"keep me").unwrap();
        let sources = vec![source(&mock, &video), source(&mock, &other)];
        let answers = HashMap::from([(destination.join("video.mp4"), ConflictChoice::Replace)]);

        // Cancel after a few chunks.
        let moved = Cell::new(0u64);
        let cancelled = || moved.get() >= 12;
        let progress = |done, _| moved.set(done);
        let result = done(device_to_pc(
            &mock,
            &sources,
            &destination,
            fs::TransferMode::Move,
            Some(&answers),
            &Control {
                cancelled: &cancelled,
                progress: &progress,
            },
        ));
        assert!(result.report.cancelled);
        assert_eq!(result.retry_items.len(), 2);
        assert_eq!(
            std::fs::read(destination.join("video.mp4")).unwrap(),
            b"keep me"
        );
        assert!(!partial_path(&destination.join("video.mp4")).exists());
        assert!(
            mock.exists(&video),
            "a failed move never removes its source"
        );

        // Unplug mid-file.
        mock.disconnect_after_bytes(20);
        let (cancelled, progress) = quiet();
        let result = done(device_to_pc(
            &mock,
            &sources,
            &destination,
            fs::TransferMode::Move,
            Some(&answers),
            &Control {
                cancelled: &cancelled,
                progress: &progress,
            },
        ));
        assert_eq!(result.report.completed, 0);
        assert_eq!(
            result.retry_items.len(),
            2,
            "the unfinished file and the rest"
        );
        assert!(result.report.failures[0].contains("disconnected"));
        assert_eq!(
            std::fs::read(destination.join("video.mp4")).unwrap(),
            b"keep me"
        );
        assert!(!partial_path(&destination.join("video.mp4")).exists());
        mock.plug_in();
        assert!(mock.exists(&video));
    }

    #[test]
    fn a_move_off_the_device_removes_sources_only_after_their_copy() {
        let mock = MockBackend::phone();
        let storage = mock.storage_root();
        let a = mock.file(&storage, "a.jpg", b"aaaa");
        let destination = temp_dir("move");
        let (cancelled, progress) = quiet();
        let result = done(device_to_pc(
            &mock,
            &[source(&mock, &a)],
            &destination,
            fs::TransferMode::Move,
            None,
            &Control {
                cancelled: &cancelled,
                progress: &progress,
            },
        ));
        assert_eq!(result.report.completed, 1);
        assert_eq!(std::fs::read(destination.join("a.jpg")).unwrap(), b"aaaa");
        assert!(!mock.exists(&a));
    }

    #[test]
    fn copies_pc_folders_to_the_device_and_reverts_cancelled_files() {
        let mock = MockBackend::phone();
        let storage = mock.storage_root();
        let download = mock.folder(&storage, "Download");
        let source_dir = temp_dir("push");
        let album = source_dir.join("Album");
        std::fs::create_dir_all(album.join("Inner")).unwrap();
        std::fs::write(album.join("one.jpg"), b"11111111").unwrap();
        std::fs::write(album.join("Inner").join("two.jpg"), b"22").unwrap();
        let reported = Cell::new((0, 0));
        let cancelled = || false;
        let progress = |done, total| reported.set((done, total));
        let control = Control {
            cancelled: &cancelled,
            progress: &progress,
        };
        let result = done(pc_to_device(
            &mock,
            std::slice::from_ref(&album),
            &download,
            fs::TransferMode::Copy,
            None,
            &control,
        ));
        assert_eq!(result.report.completed, 1);
        assert_eq!(reported.get(), (10, 10));
        assert_eq!(
            result.created,
            vec![(download.clone(), "Album".to_string())]
        );
        let album_ref = mock.child(&download, "Album").unwrap();
        assert_eq!(mock.names(&album_ref), ["Inner", "one.jpg"]);
        let one = mock.child(&album_ref, "one.jpg").unwrap();
        assert_eq!(mock.data(&one).unwrap(), b"11111111");

        // Again: the name clashes, and Keep both makes "Album (2)". Cancel
        // part-way through its first file: nothing half-written remains.
        let Outcome::Ask(clashes) = pc_to_device(
            &mock,
            std::slice::from_ref(&album),
            &download,
            fs::TransferMode::Copy,
            None,
            &control,
        ) else {
            panic!("expected a clash");
        };
        assert!(clashes[0].existing_is_folder);
        let moved = Cell::new(0u64);
        let cancelled = || moved.get() >= 4;
        let progress = |done, _| moved.set(done);
        let answers = HashMap::from([(album.clone(), ConflictChoice::KeepBoth)]);
        let result = done(pc_to_device(
            &mock,
            std::slice::from_ref(&album),
            &download,
            fs::TransferMode::Copy,
            Some(&answers),
            &Control {
                cancelled: &cancelled,
                progress: &progress,
            },
        ));
        assert!(result.report.cancelled);
        assert_eq!(mock.reverted(), 1);
        assert_eq!(result.report.retry_paths, vec![album.clone()]);
        let second = mock.child(&download, "Album (2)").unwrap();
        assert!(mock.child(&second, "one.jpg").is_none());
    }

    #[test]
    fn space_size_and_read_only_checks_refuse_before_writing() {
        let mock = MockBackend::phone();
        let storage = mock.storage_root();
        let source_dir = temp_dir("checks");
        let big = source_dir.join("big.bin");
        std::fs::write(&big, vec![0u8; 100]).unwrap();
        let (cancelled, progress) = quiet();
        let control = Control {
            cancelled: &cancelled,
            progress: &progress,
        };
        let run = |mock: &MockBackend| {
            done(pc_to_device(
                mock,
                std::slice::from_ref(&big),
                &storage,
                fs::TransferMode::Copy,
                None,
                &control,
            ))
        };

        mock.set_capacity(50);
        let result = run(&mock);
        assert!(result
            .report
            .operation_error
            .as_deref()
            .unwrap()
            .contains("Not enough space"));
        mock.set_capacity(1_000_000);

        mock.set_max_object_size(Some(10));
        let result = run(&mock);
        assert!(result
            .report
            .operation_error
            .as_deref()
            .unwrap()
            .contains("larger than"));
        mock.set_max_object_size(None);

        mock.set_access(StorageAccess::ReadOnly);
        let result = run(&mock);
        assert!(result
            .report
            .operation_error
            .as_deref()
            .unwrap()
            .contains("read-only"));
        assert_eq!(result.report.retry_paths, vec![big.clone()]);
        assert!(mock.names(&storage).is_empty());
    }

    #[test]
    fn replacing_a_device_file_swaps_it_only_after_the_new_one_is_complete() {
        let mock = MockBackend::phone();
        let storage = mock.storage_root();
        mock.file(&storage, "song.mp3", b"old");
        let source_dir = temp_dir("replace");
        let song = source_dir.join("song.mp3");
        std::fs::write(&song, b"new song").unwrap();
        let (cancelled, progress) = quiet();
        let answers = HashMap::from([(song.clone(), ConflictChoice::Replace)]);
        let result = done(pc_to_device(
            &mock,
            std::slice::from_ref(&song),
            &storage,
            fs::TransferMode::Copy,
            Some(&answers),
            &Control {
                cancelled: &cancelled,
                progress: &progress,
            },
        ));
        assert_eq!(result.report.completed, 1);
        assert_eq!(mock.names(&storage), ["song.mp3"]);
        let replaced = mock.child(&storage, "song.mp3").unwrap();
        assert_eq!(mock.data(&replaced).unwrap(), b"new song");
    }

    #[test]
    fn replacing_a_pc_folder_merges_and_undo_leaves_the_merged_folder_alone() {
        let mock = MockBackend::phone();
        let storage = mock.storage_root();
        let dcim = mock.folder(&storage, "DCIM");
        mock.file(&dcim, "new.jpg", b"new");
        let notes = mock.file(&storage, "notes", b"device file");
        let destination = temp_dir("merge");
        std::fs::create_dir(destination.join("DCIM")).unwrap();
        std::fs::write(destination.join("DCIM").join("mine.jpg"), b"mine").unwrap();
        std::fs::create_dir(destination.join("notes")).unwrap();
        let sources = vec![
            PortableSource {
                item: dcim.clone(),
                is_folder: true,
                size: 0,
                modified: None,
            },
            source(&mock, &notes),
        ];
        let answers = HashMap::from([
            (destination.join("DCIM"), ConflictChoice::Replace),
            (destination.join("notes"), ConflictChoice::Replace),
        ]);
        let (cancelled, progress) = quiet();
        let result = done(device_to_pc(
            &mock,
            &sources,
            &destination,
            fs::TransferMode::Copy,
            Some(&answers),
            &Control {
                cancelled: &cancelled,
                progress: &progress,
            },
        ));
        assert_eq!(result.report.completed, 1);
        assert!(
            result.report.completed_items.is_empty(),
            "undo must not recycle a folder that already held the user's files"
        );
        assert_eq!(
            std::fs::read(destination.join("DCIM").join("new.jpg")).unwrap(),
            b"new"
        );
        assert_eq!(
            std::fs::read(destination.join("DCIM").join("mine.jpg")).unwrap(),
            b"mine"
        );
        assert!(result.report.failures[0].contains("cannot be replaced"));
        assert!(destination.join("notes").is_dir());
    }

    #[test]
    fn replacing_on_the_device_lists_each_folder_once_and_handles_type_changes() {
        let mock = MockBackend::phone();
        let storage = mock.storage_root();
        let album = mock.folder(&storage, "Album");
        for index in 0..20 {
            mock.file(&album, &format!("{index:02}.jpg"), b"old");
        }
        let notes_folder = mock.folder(&storage, "notes");
        mock.file(&notes_folder, "inside.txt", b"x");
        mock.file(&storage, "todo", b"old file");
        let source_dir = temp_dir("merge-device");
        let pc_album = source_dir.join("Album");
        std::fs::create_dir(&pc_album).unwrap();
        for index in 0..20 {
            std::fs::write(pc_album.join(format!("{index:02}.jpg")), b"new").unwrap();
        }
        std::fs::write(source_dir.join("notes"), b"now a file").unwrap();
        std::fs::create_dir(source_dir.join("todo")).unwrap();
        std::fs::write(source_dir.join("todo").join("a.txt"), b"a").unwrap();
        let sources = vec![
            pc_album.clone(),
            source_dir.join("notes"),
            source_dir.join("todo"),
        ];
        let answers: ConflictResolution = sources
            .iter()
            .map(|source| (source.clone(), ConflictChoice::Replace))
            .collect();
        let (cancelled, progress) = quiet();
        let before = mock.listings();
        let result = done(pc_to_device(
            &mock,
            &sources,
            &storage,
            fs::TransferMode::Copy,
            Some(&answers),
            &Control {
                cancelled: &cancelled,
                progress: &progress,
            },
        ));
        assert_eq!(result.report.completed, 3, "{:?}", result.report.failures);
        let listings = mock.listings() - before;
        assert!(listings <= 3, "{listings} listings for one merge");
        let album = mock.child(&storage, "Album").unwrap();
        assert_eq!(mock.names(&album).len(), 20);
        assert_eq!(
            mock.data(&mock.child(&album, "05.jpg").unwrap()).unwrap(),
            b"new"
        );
        assert_eq!(mock.names(&storage), ["Album", "notes", "todo"]);
        let notes = mock.child(&storage, "notes").unwrap();
        assert_eq!(mock.data(&notes).unwrap(), b"now a file");
        let todo = mock.child(&storage, "todo").unwrap();
        assert!(mock.is_folder(&todo));
        assert_eq!(mock.names(&todo), ["a.txt"]);
    }

    #[test]
    fn two_pc_sources_with_one_name_get_distinct_device_names() {
        let mock = MockBackend::phone();
        let storage = mock.storage_root();
        let source_dir = temp_dir("same-name");
        for folder in ["a", "b"] {
            std::fs::create_dir(source_dir.join(folder)).unwrap();
            std::fs::write(source_dir.join(folder).join("IMG_1.jpg"), folder).unwrap();
        }
        let (cancelled, progress) = quiet();
        let result = done(pc_to_device(
            &mock,
            &[
                source_dir.join("a").join("IMG_1.jpg"),
                source_dir.join("b").join("IMG_1.jpg"),
            ],
            &storage,
            fs::TransferMode::Copy,
            None,
            &Control {
                cancelled: &cancelled,
                progress: &progress,
            },
        ));
        assert_eq!(result.report.completed, 2);
        assert_eq!(mock.names(&storage), ["IMG_1 (2).jpg", "IMG_1.jpg"]);
    }

    #[test]
    fn names_with_edge_spaces_are_trimmed_before_checking() {
        let mock = MockBackend::phone();
        let storage = mock.storage_root();
        mock.folder(&storage, "Photos");
        let a = mock.file(&storage, "a.txt", b"a");
        assert!(create_folder(&mock, &storage, "Photos ")
            .unwrap_err()
            .message
            .contains("already exists"));
        assert!(rename_item(&mock, &a, " Photos").is_err());
        let renamed = rename_item(&mock, &a, " b.txt ").unwrap();
        assert_eq!(renamed.name, "b.txt");
        assert_eq!(mock.names(&storage), ["Photos", "b.txt"]);
    }

    #[test]
    fn deletes_folders_bottom_up_when_the_device_cannot_recurse() {
        let mock = MockBackend::phone();
        mock.set_caps(DeviceCaps {
            move_objects: false,
            copy_objects: false,
            recursive_delete: false,
        });
        let storage = mock.storage_root();
        let folder = mock.folder(&storage, "Old");
        let inner = mock.folder(&folder, "Inner");
        mock.file(&inner, "x.txt", b"x");
        let keep = mock.file(&storage, "keep.txt", b"k");
        let (cancelled, progress) = quiet();
        let result = delete_items(
            &mock,
            &[PortableSource {
                item: folder.clone(),
                is_folder: true,
                size: 0,
                modified: None,
            }],
            &Control {
                cancelled: &cancelled,
                progress: &progress,
            },
        );
        assert_eq!(result.report.completed, 1);
        assert!(!mock.exists(&folder));
        assert!(mock.exists(&keep));
        assert_eq!(result.changed, vec![storage]);
    }

    #[test]
    fn rename_refuses_taken_names_and_undo_renames_back() {
        let mock = MockBackend::phone();
        let storage = mock.storage_root();
        let a = mock.file(&storage, "a.txt", b"a");
        mock.file(&storage, "b.txt", b"b");
        let error = rename_item(&mock, &a, "B.txt").unwrap_err();
        assert!(error.message.contains("already exists"));
        let renamed = rename_item(&mock, &a, "c.txt").unwrap();
        assert_eq!(renamed.name, "c.txt");
        assert_eq!(mock.names(&storage), ["b.txt", "c.txt"]);

        let change = PortableChange::Renamed {
            parent: storage.clone(),
            from: "a.txt".into(),
            to: "c.txt".into(),
        };
        apply_change(&mock, &change, false).unwrap();
        assert_eq!(mock.names(&storage), ["a.txt", "b.txt"]);
        apply_change(&mock, &change, true).unwrap();
        assert_eq!(mock.names(&storage), ["b.txt", "c.txt"]);

        mock.set_rename_supported(false);
        assert!(rename_item(&mock, &renamed, "d.txt").is_err());
    }

    #[test]
    fn new_folders_and_undo_of_created_items() {
        let mock = MockBackend::phone();
        let storage = mock.storage_root();
        let created = create_folder(&mock, &storage, "Trips").unwrap();
        assert_eq!(created.name, "Trips");
        assert!(create_folder(&mock, &storage, "trips").is_err());
        let change = PortableChange::Created {
            parent: storage.clone(),
            name: "Trips".into(),
        };
        apply_change(&mock, &change, false).unwrap();
        assert!(mock.names(&storage).is_empty());
        assert!(apply_change(&mock, &change, true).is_err());
        mock.set_access(StorageAccess::ReadOnly);
        assert!(create_folder(&mock, &storage, "X")
            .unwrap_err()
            .message
            .contains("read-only"));
    }

    #[test]
    fn moves_within_a_device_or_refuses_when_unsupported() {
        let mock = MockBackend::phone();
        let storage = mock.storage_root();
        let from = mock.folder(&storage, "Download");
        let to = mock.folder(&storage, "Pictures");
        let photo = mock.file(&from, "p.jpg", b"p");
        mock.file(&to, "p.jpg", b"existing");
        let sources = vec![PortableSource {
            item: photo.clone(),
            is_folder: false,
            size: 1,
            modified: None,
        }];
        let (cancelled, progress) = quiet();
        let control = Control {
            cancelled: &cancelled,
            progress: &progress,
        };
        let Outcome::Ask(clashes) = move_within_device(&mock, &sources, &to, None, &control) else {
            panic!("expected a clash");
        };
        let answers = HashMap::from([(clashes[0].source.clone(), ConflictChoice::KeepBoth)]);
        let result = done(move_within_device(
            &mock,
            &sources,
            &to,
            Some(&answers),
            &control,
        ));
        assert_eq!(result.report.completed, 1, "{:?}", result.report.failures);
        assert_eq!(mock.names(&to), ["p (2).jpg", "p.jpg"]);
        assert!(mock.names(&from).is_empty());

        assert_eq!(result.moved.len(), 1);
        let change = result.moved[0].clone();
        assert_eq!(
            change,
            PortableChange::Moved {
                from: from.clone(),
                to: to.clone(),
                name: "p (2).jpg".into(),
                original: "p.jpg".into(),
            }
        );
        apply_change(&mock, &change, false).unwrap();
        assert_eq!(mock.names(&from), ["p.jpg"], "undo restores the name too");
        assert_eq!(mock.names(&to), ["p.jpg"], "the item already there stays");
        assert_eq!(
            mock.data(&mock.child(&to, "p.jpg").unwrap()).unwrap(),
            b"existing"
        );
        apply_change(&mock, &change, true).unwrap();
        assert_eq!(mock.names(&to), ["p (2).jpg", "p.jpg"]);
        apply_change(&mock, &change, false).unwrap();

        mock.set_caps(DeviceCaps {
            move_objects: false,
            copy_objects: false,
            recursive_delete: true,
        });
        let result = done(move_within_device(&mock, &sources, &to, None, &control));
        assert!(result
            .report
            .operation_error
            .as_deref()
            .unwrap()
            .contains("cannot move"));
    }

    #[test]
    fn copies_within_a_device_keep_the_source_and_record_undo() {
        let mock = MockBackend::phone();
        let storage = mock.storage_root();
        let from = mock.folder(&storage, "Download");
        let to = mock.folder(&storage, "Pictures");
        let album = mock.folder(&from, "Album");
        mock.file(&album, "p.jpg", b"photo");
        mock.file(&from, "notes.txt", b"notes");
        let sources = vec![
            source(&mock, &album),
            source(&mock, &mock.child(&from, "notes.txt").unwrap()),
        ];
        let reported = Cell::new((0, 0));
        let (cancelled, _) = quiet();
        let progress = |done, total| reported.set((done, total));
        let result = done(copy_within_device(
            &mock,
            &sources,
            &to,
            None,
            &Control {
                cancelled: &cancelled,
                progress: &progress,
            },
        ));
        assert_eq!(result.report.completed, 2, "{:?}", result.report.failures);
        assert_eq!(reported.get(), (10, 10));
        assert_eq!(mock.names(&to), ["Album", "notes.txt"]);
        let copied_album = mock.child(&to, "Album").unwrap();
        let copied_photo = mock.child(&copied_album, "p.jpg").unwrap();
        assert_eq!(mock.data(&copied_photo).unwrap(), b"photo");
        assert_eq!(
            mock.data(&mock.child(&album, "p.jpg").unwrap()).unwrap(),
            b"photo"
        );
        assert_eq!(
            result.created,
            vec![
                (to.clone(), "Album".to_string()),
                (to.clone(), "notes.txt".to_string())
            ]
        );

        for (parent, name) in result.created {
            apply_change(&mock, &PortableChange::Created { parent, name }, false).unwrap();
        }
        assert!(mock.names(&to).is_empty());
        assert_eq!(mock.names(&from), ["Album", "notes.txt"]);
        assert_eq!(mock.names(&album), ["p.jpg"]);
    }

    #[test]
    fn copy_clashes_skip_replace_or_keep_both() {
        let mock = MockBackend::phone();
        let storage = mock.storage_root();
        let from = mock.folder(&storage, "Download");
        let to = mock.folder(&storage, "Pictures");
        let photo = mock.file(&from, "p.jpg", b"new");
        mock.file(&to, "p.jpg", b"old");
        let sources = vec![source(&mock, &photo)];
        let (cancelled, progress) = quiet();
        let control = Control {
            cancelled: &cancelled,
            progress: &progress,
        };
        let Outcome::Ask(clashes) = copy_within_device(&mock, &sources, &to, None, &control) else {
            panic!("expected a clash");
        };
        assert_eq!(clashes.len(), 1);
        assert_eq!(
            mock.data(&mock.child(&to, "p.jpg").unwrap()).unwrap(),
            b"old"
        );

        let keep_both = HashMap::from([(clashes[0].source.clone(), ConflictChoice::KeepBoth)]);
        let result = done(copy_within_device(
            &mock,
            &sources,
            &to,
            Some(&keep_both),
            &control,
        ));
        assert_eq!(result.report.completed, 1);
        assert_eq!(mock.names(&to), ["p (2).jpg", "p.jpg"]);
        assert_eq!(
            mock.data(&mock.child(&to, "p.jpg").unwrap()).unwrap(),
            b"old"
        );
        assert_eq!(
            mock.data(&mock.child(&to, "p (2).jpg").unwrap()).unwrap(),
            b"new"
        );
        assert!(mock.exists(&photo), "a copy keeps the source");

        let skip = HashMap::from([(clashes[0].source.clone(), ConflictChoice::Skip)]);
        let result = done(copy_within_device(
            &mock,
            &sources,
            &to,
            Some(&skip),
            &control,
        ));
        assert_eq!(result.report.skipped, 1);
        assert_eq!(result.report.completed, 0);

        let replace = HashMap::from([(clashes[0].source.clone(), ConflictChoice::Replace)]);
        let result = done(copy_within_device(
            &mock,
            &sources,
            &to,
            Some(&replace),
            &control,
        ));
        assert_eq!(result.report.completed, 1, "{:?}", result.report.failures);
        assert_eq!(mock.names(&to), ["p (2).jpg", "p.jpg"]);
        assert_eq!(
            mock.data(&mock.child(&to, "p.jpg").unwrap()).unwrap(),
            b"new"
        );
        assert!(mock.exists(&photo));
    }

    #[test]
    fn cancelling_a_copy_leaves_no_partial_file_and_keeps_the_source() {
        let mock = MockBackend::phone();
        let storage = mock.storage_root();
        let from = mock.folder(&storage, "Download");
        let to = mock.folder(&storage, "Pictures");
        let video = mock.file(&from, "video.mp4", &[7u8; 64]);
        let sources = vec![source(&mock, &video)];
        let moved = Cell::new(0u64);
        let cancelled = || moved.get() >= 8;
        let progress = |done, _| moved.set(done);
        let result = done(copy_within_device(
            &mock,
            &sources,
            &to,
            None,
            &Control {
                cancelled: &cancelled,
                progress: &progress,
            },
        ));
        assert!(result.report.cancelled);
        assert_eq!(result.report.completed, 0);
        assert_eq!(
            mock.reverted(),
            1,
            "the unfinished destination was reverted"
        );
        assert!(mock.names(&to).is_empty());
        assert!(mock.exists(&video));
        assert_eq!(mock.data(&video).unwrap(), vec![7u8; 64]);
    }

    #[test]
    fn native_copy_paths_are_used_when_the_backend_supports_them() {
        let mock = MockBackend::nextcloud();
        mock.set_caps(DeviceCaps {
            move_objects: true,
            copy_objects: true,
            recursive_delete: true,
        });
        let storage = mock.storage_root();
        let from = mock.folder(&storage, "Source");
        let to = mock.folder(&storage, "Destination");
        let album = mock.folder(&from, "Album");
        mock.file(&album, "a.txt", b"alpha");
        mock.file(&from, "b.txt", b"beta");
        let sources = vec![
            source(&mock, &album),
            source(&mock, &mock.child(&from, "b.txt").unwrap()),
        ];
        let (cancelled, progress) = quiet();
        let result = done(copy_within_device(
            &mock,
            &sources,
            &to,
            None,
            &Control {
                cancelled: &cancelled,
                progress: &progress,
            },
        ));
        assert_eq!(result.report.completed, 2, "{:?}", result.report.failures);
        assert_eq!(mock.names(&to), ["Album", "b.txt"]);
        assert_eq!(mock.names(&from), ["Album", "b.txt"]);
        assert_eq!(
            mock.data(
                &mock
                    .child(&mock.child(&to, "Album").unwrap(), "a.txt")
                    .unwrap()
            )
            .unwrap(),
            b"alpha"
        );
    }

    #[test]
    fn copies_between_different_devices_stream_to_the_destination() {
        let first = MockBackend::phone();
        let second = MockBackend::nextcloud();
        let source_storage = first.storage_root();
        let destination_storage = second.storage_root();
        let from = first.folder(&source_storage, "Source");
        let to = second.folder(&destination_storage, "Destination");
        let album = first.folder(&from, "Album");
        first.file(&album, "a.txt", b"alpha");
        let backend = TwoDevices { first, second };
        let sources = vec![source(&backend.first, &album)];
        let (cancelled, progress) = quiet();
        let result = done(copy_within_device(
            &backend,
            &sources,
            &to,
            None,
            &Control {
                cancelled: &cancelled,
                progress: &progress,
            },
        ));
        assert_eq!(result.report.completed, 1, "{:?}", result.report.failures);
        assert_eq!(backend.second.names(&to), ["Album"]);
        let copied = backend.second.child(&to, "Album").unwrap();
        let copied_file = backend.second.child(&copied, "a.txt").unwrap();
        assert_eq!(backend.second.data(&copied_file).unwrap(), b"alpha");
        assert_eq!(backend.first.names(&from), ["Album"], "the source stays");
    }

    #[test]
    fn moves_between_devices_stream_then_delete_only_after_copying() {
        let first = MockBackend::nextcloud_named("dav:one", "One");
        let second = MockBackend::nextcloud_named("dav:two", "Two");
        let source_storage = first.storage_root();
        let destination_storage = second.storage_root();
        let from = first.folder(&source_storage, "Source");
        let to = second.folder(&destination_storage, "Destination");
        let album = first.folder(&from, "Album");
        first.file(&album, "a.txt", b"alpha");
        let note = first.file(&from, "note.txt", b"beta");
        let backend = TwoDevices { first, second };
        let sources = vec![
            source(&backend.first, &album),
            source(&backend.first, &note),
        ];
        let (cancelled, progress) = quiet();
        let control = Control {
            cancelled: &cancelled,
            progress: &progress,
        };
        let result = done(move_within_device(&backend, &sources, &to, None, &control));
        assert_eq!(result.report.completed, 2, "{:?}", result.report.failures);
        assert!(result.report.failures.is_empty());
        assert_eq!(backend.second.names(&to), ["Album", "note.txt"]);
        assert!(
            backend.first.names(&from).is_empty(),
            "moved sources leave the source server"
        );
        let copied_album = backend.second.child(&to, "Album").unwrap();
        let copied_file = backend.second.child(&copied_album, "a.txt").unwrap();
        assert_eq!(backend.second.data(&copied_file).unwrap(), b"alpha");
        assert_eq!(
            backend
                .second
                .data(&backend.second.child(&to, "note.txt").unwrap())
                .unwrap(),
            b"beta"
        );
        assert!(result.created.is_empty());
        assert_eq!(result.moved.len(), 2);
        let change = result
            .moved
            .iter()
            .find(|change| {
                matches!(change, PortableChange::Moved { original, .. } if original == "Album")
            })
            .cloned()
            .unwrap();
        assert_eq!(
            change,
            PortableChange::Moved {
                from: from.clone(),
                to: to.clone(),
                name: "Album".into(),
                original: "Album".into(),
            }
        );
        assert!(
            change.server_path_move(true).is_none(),
            "a move between servers must not remap paths on the source server"
        );

        for change in result.moved.iter().rev() {
            apply_change(&backend, change, false).unwrap();
        }
        assert_eq!(backend.first.names(&from), ["Album", "note.txt"]);
        assert!(backend.second.names(&to).is_empty());
        let restored_album = backend.first.child(&from, "Album").unwrap();
        assert_eq!(
            backend
                .first
                .data(&backend.first.child(&restored_album, "a.txt").unwrap())
                .unwrap(),
            b"alpha"
        );
        for change in result.moved.iter().rev() {
            apply_change(&backend, change, true).unwrap();
        }
        assert!(backend.first.names(&from).is_empty());
        assert_eq!(backend.second.names(&to), ["Album", "note.txt"]);
        let copied_album = backend.second.child(&to, "Album").unwrap();
        assert_eq!(
            backend
                .second
                .data(&backend.second.child(&copied_album, "a.txt").unwrap())
                .unwrap(),
            b"alpha"
        );
    }

    #[test]
    fn cross_device_move_keep_both_undo_restores_the_original_name() {
        let first = MockBackend::nextcloud_named("dav:one", "One");
        let second = MockBackend::nextcloud_named("dav:two", "Two");
        let source_storage = first.storage_root();
        let destination_storage = second.storage_root();
        let from = first.folder(&source_storage, "Source");
        let to = second.folder(&destination_storage, "Destination");
        let photo = first.file(&from, "p.jpg", b"new");
        second.file(&to, "p.jpg", b"existing");
        let backend = TwoDevices { first, second };
        let sources = vec![source(&backend.first, &photo)];
        let (cancelled, progress) = quiet();
        let control = Control {
            cancelled: &cancelled,
            progress: &progress,
        };
        let Outcome::Ask(clashes) = move_within_device(&backend, &sources, &to, None, &control)
        else {
            panic!("expected a clash");
        };
        let answers = HashMap::from([(clashes[0].source.clone(), ConflictChoice::KeepBoth)]);
        let result = done(move_within_device(
            &backend,
            &sources,
            &to,
            Some(&answers),
            &control,
        ));
        assert_eq!(result.report.completed, 1, "{:?}", result.report.failures);
        assert_eq!(backend.second.names(&to), ["p (2).jpg", "p.jpg"]);
        assert_eq!(
            backend
                .second
                .data(&backend.second.child(&to, "p (2).jpg").unwrap())
                .unwrap(),
            b"new"
        );
        assert!(backend.first.names(&from).is_empty());
        assert_eq!(
            result.moved,
            vec![PortableChange::Moved {
                from: from.clone(),
                to: to.clone(),
                name: "p (2).jpg".into(),
                original: "p.jpg".into(),
            }]
        );
        let change = &result.moved[0];
        apply_change(&backend, change, false).unwrap();
        assert_eq!(backend.first.names(&from), ["p.jpg"]);
        assert_eq!(backend.second.names(&to), ["p.jpg"]);
        assert_eq!(
            backend
                .second
                .data(&backend.second.child(&to, "p.jpg").unwrap())
                .unwrap(),
            b"existing"
        );
        apply_change(&backend, change, true).unwrap();
        assert!(backend.first.names(&from).is_empty());
        assert_eq!(backend.second.names(&to), ["p (2).jpg", "p.jpg"]);
    }

    #[test]
    fn cross_device_move_replaces_a_folder_instead_of_merging() {
        let first = MockBackend::nextcloud_named("dav:one", "One");
        let second = MockBackend::nextcloud_named("dav:two", "Two");
        let source_storage = first.storage_root();
        let destination_storage = second.storage_root();
        let from = first.folder(&source_storage, "Source");
        let to = second.folder(&destination_storage, "Destination");
        let source_album = first.folder(&from, "Album");
        first.file(&source_album, "shared.txt", b"new");
        first.file(&source_album, "added.txt", b"added");
        let existing_album = second.folder(&to, "Album");
        second.file(&existing_album, "shared.txt", b"old");
        second.file(&existing_album, "keep.txt", b"keep");
        let backend = TwoDevices { first, second };
        let sources = vec![source(&backend.first, &source_album)];
        let (cancelled, progress) = quiet();
        let control = Control {
            cancelled: &cancelled,
            progress: &progress,
        };
        let Outcome::Ask(clashes) = move_within_device(&backend, &sources, &to, None, &control)
        else {
            panic!("expected a clash");
        };
        assert!(clashes[0].existing_is_folder);
        let answers = HashMap::from([(clashes[0].source.clone(), ConflictChoice::Replace)]);
        let result = done(move_within_device(
            &backend,
            &sources,
            &to,
            Some(&answers),
            &control,
        ));
        assert_eq!(result.report.completed, 1, "{:?}", result.report.failures);
        assert!(result.report.failures.is_empty());
        assert_eq!(backend.second.names(&to), ["Album"]);
        let moved_album = backend.second.child(&to, "Album").unwrap();
        assert_eq!(
            backend.second.names(&moved_album),
            ["added.txt", "shared.txt"],
            "replace moves the source folder instead of merging into the old one"
        );
        assert_eq!(
            backend
                .second
                .data(&backend.second.child(&moved_album, "shared.txt").unwrap())
                .unwrap(),
            b"new"
        );
        assert!(backend.first.names(&from).is_empty());
        assert_eq!(
            result.moved,
            vec![PortableChange::Moved {
                from: from.clone(),
                to: to.clone(),
                name: "Album".into(),
                original: "Album".into(),
            }]
        );
        apply_change(&backend, &result.moved[0], false).unwrap();
        assert_eq!(backend.first.names(&from), ["Album"]);
        assert!(backend.second.names(&to).is_empty());
    }

    #[test]
    fn cross_device_move_skip_leaves_both_sides_untouched() {
        let first = MockBackend::nextcloud_named("dav:one", "One");
        let second = MockBackend::nextcloud_named("dav:two", "Two");
        let source_storage = first.storage_root();
        let destination_storage = second.storage_root();
        let from = first.folder(&source_storage, "Source");
        let to = second.folder(&destination_storage, "Destination");
        let photo = first.file(&from, "p.jpg", b"new");
        second.file(&to, "p.jpg", b"old");
        let backend = TwoDevices { first, second };
        let sources = vec![source(&backend.first, &photo)];
        let (cancelled, progress) = quiet();
        let control = Control {
            cancelled: &cancelled,
            progress: &progress,
        };
        let Outcome::Ask(clashes) = move_within_device(&backend, &sources, &to, None, &control)
        else {
            panic!("expected a clash");
        };
        let answers = HashMap::from([(clashes[0].source.clone(), ConflictChoice::Skip)]);
        let result = done(move_within_device(
            &backend,
            &sources,
            &to,
            Some(&answers),
            &control,
        ));
        assert_eq!(result.report.skipped, 1);
        assert_eq!(result.report.completed, 0);
        assert_eq!(backend.first.names(&from), ["p.jpg"]);
        assert_eq!(backend.second.names(&to), ["p.jpg"]);
        assert_eq!(
            backend
                .second
                .data(&backend.second.child(&to, "p.jpg").unwrap())
                .unwrap(),
            b"old"
        );
        assert!(result.moved.is_empty() && result.created.is_empty());
    }

    #[test]
    fn a_cross_device_move_keeps_the_source_when_delete_fails() {
        let first = MockBackend::nextcloud_named("dav:one", "One");
        let second = MockBackend::nextcloud_named("dav:two", "Two");
        let source_storage = first.storage_root();
        let destination_storage = second.storage_root();
        let from = first.folder(&source_storage, "Source");
        let to = second.folder(&destination_storage, "Destination");
        let note = first.file(&from, "note.txt", b"beta");
        first.set_access(StorageAccess::ReadOnly);
        let backend = TwoDevices { first, second };
        let sources = vec![source(&backend.first, &note)];
        let (cancelled, progress) = quiet();
        let result = done(move_within_device(
            &backend,
            &sources,
            &to,
            None,
            &Control {
                cancelled: &cancelled,
                progress: &progress,
            },
        ));
        assert_eq!(result.report.completed, 1);
        assert!(
            result.report.failures[0].contains("could not be removed"),
            "{:?}",
            result.report.failures
        );
        assert_eq!(backend.second.names(&to), ["note.txt"]);
        assert_eq!(backend.first.names(&from), ["note.txt"], "the source stays");
        assert!(
            result.moved.is_empty() && result.created.is_empty(),
            "a failed move is left out of undo so it cannot remove the copy"
        );
    }

    #[test]
    fn cancelling_a_cross_device_move_leaves_the_source_and_no_partial_copy() {
        let first = MockBackend::nextcloud_named("dav:one", "One");
        let second = MockBackend::nextcloud_named("dav:two", "Two");
        let source_storage = first.storage_root();
        let destination_storage = second.storage_root();
        let from = first.folder(&source_storage, "Source");
        let to = second.folder(&destination_storage, "Destination");
        let video = first.file(&from, "video.mp4", &[7u8; 64]);
        let backend = TwoDevices { first, second };
        let sources = vec![source(&backend.first, &video)];
        let moved = Cell::new(0u64);
        let cancelled = || moved.get() >= 8;
        let progress = |done, _| moved.set(done);
        let result = done(move_within_device(
            &backend,
            &sources,
            &to,
            None,
            &Control {
                cancelled: &cancelled,
                progress: &progress,
            },
        ));
        assert!(result.report.cancelled);
        assert_eq!(result.report.completed, 0);
        assert_eq!(backend.second.reverted(), 1);
        assert!(backend.second.names(&to).is_empty());
        assert_eq!(backend.first.names(&from), ["video.mp4"]);
        assert_eq!(backend.first.data(&video).unwrap(), vec![7u8; 64]);
        assert!(result.moved.is_empty());
        assert!(result.created.is_empty());
    }

    #[test]
    fn copy_falls_back_to_streaming_when_native_copy_is_not_supported() {
        let mock = MockBackend::nextcloud();
        mock.set_caps(DeviceCaps {
            move_objects: true,
            copy_objects: true,
            recursive_delete: true,
        });
        mock.set_copy_not_supported(true);
        let storage = mock.storage_root();
        let from = mock.folder(&storage, "Source");
        let to = mock.folder(&storage, "Destination");
        let album = mock.folder(&from, "Album");
        mock.file(&album, "a.txt", b"alpha");
        let note = mock.file(&from, "b.txt", b"beta");
        let sources = vec![source(&mock, &album), source(&mock, &note)];
        let reported = Cell::new((0, 0));
        let (cancelled, _) = quiet();
        let progress = |done, total| reported.set((done, total));
        let result = done(copy_within_device(
            &mock,
            &sources,
            &to,
            None,
            &Control {
                cancelled: &cancelled,
                progress: &progress,
            },
        ));
        assert_eq!(result.report.completed, 2, "{:?}", result.report.failures);
        assert_eq!(reported.get(), (9, 9));
        assert_eq!(mock.names(&to), ["Album", "b.txt"]);
        assert_eq!(mock.names(&from), ["Album", "b.txt"]);
        let copied = mock.child(&to, "Album").unwrap();
        assert_eq!(
            mock.data(&mock.child(&copied, "a.txt").unwrap()).unwrap(),
            b"alpha"
        );
    }

    #[test]
    fn replacing_a_folder_with_a_copy_merges_and_keeps_existing_items() {
        let mock = MockBackend::nextcloud();
        let storage = mock.storage_root();
        let from = mock.folder(&storage, "Source");
        let to = mock.folder(&storage, "Destination");
        let source_album = mock.folder(&from, "Album");
        mock.file(&source_album, "shared.txt", b"new");
        mock.file(&source_album, "added.txt", b"added");
        let existing_album = mock.folder(&to, "Album");
        mock.file(&existing_album, "shared.txt", b"old");
        mock.file(&existing_album, "keep.txt", b"keep");
        let sources = vec![source(&mock, &source_album)];
        let (cancelled, progress) = quiet();
        let control = Control {
            cancelled: &cancelled,
            progress: &progress,
        };
        let Outcome::Ask(clashes) = copy_within_device(&mock, &sources, &to, None, &control) else {
            panic!("expected a clash");
        };
        assert!(clashes[0].existing_is_folder);
        let answers = HashMap::from([(clashes[0].source.clone(), ConflictChoice::Replace)]);
        let result = done(copy_within_device(
            &mock,
            &sources,
            &to,
            Some(&answers),
            &control,
        ));
        assert_eq!(result.report.completed, 1, "{:?}", result.report.failures);
        assert_eq!(mock.names(&to), ["Album"]);
        let merged = mock.child(&to, "Album").unwrap();
        assert_eq!(mock.names(&merged), ["added.txt", "keep.txt", "shared.txt"]);
        assert_eq!(
            mock.data(&mock.child(&merged, "shared.txt").unwrap())
                .unwrap(),
            b"new"
        );
        assert_eq!(
            mock.data(&mock.child(&merged, "keep.txt").unwrap())
                .unwrap(),
            b"keep"
        );
        assert_eq!(mock.names(&source_album), ["added.txt", "shared.txt"]);
        assert!(
            result.created.is_empty(),
            "undo must not delete a folder that already held the user's files"
        );
    }

    #[test]
    fn failed_replace_rename_records_the_leftover_temp_copy_for_undo() {
        let mock = MockBackend::phone();
        mock.set_rename_supported(false);
        let storage = mock.storage_root();
        let from = mock.folder(&storage, "Source");
        let to = mock.folder(&storage, "Destination");
        let photo = mock.file(&from, "p.jpg", b"new");
        mock.file(&to, "p.jpg", b"old");
        let sources = vec![source(&mock, &photo)];
        let (cancelled, progress) = quiet();
        let control = Control {
            cancelled: &cancelled,
            progress: &progress,
        };
        let answers =
            HashMap::from([(PathBuf::from(photo.display_path()), ConflictChoice::Replace)]);
        let result = done(copy_within_device(
            &mock,
            &sources,
            &to,
            Some(&answers),
            &control,
        ));
        assert_eq!(result.report.completed, 0);
        assert!(
            result.report.failures[0].contains("could not rename"),
            "{:?}",
            result.report.failures
        );
        assert_eq!(mock.names(&to), ["p.jpg.drift-partial"]);
        assert_eq!(
            result.created,
            vec![(to.clone(), "p.jpg.drift-partial".to_string())]
        );
        for (parent, name) in result.created {
            apply_change(&mock, &PortableChange::Created { parent, name }, false).unwrap();
        }
        assert!(mock.names(&to).is_empty(), "undo removes the leftover copy");
    }

    #[test]
    fn copying_into_the_same_folder_with_keep_both_makes_a_numbered_copy() {
        let mock = MockBackend::phone();
        let storage = mock.storage_root();
        let photo = mock.file(&storage, "p.jpg", b"photo");
        let sources = vec![source(&mock, &photo)];
        let (cancelled, progress) = quiet();
        let control = Control {
            cancelled: &cancelled,
            progress: &progress,
        };
        let Outcome::Ask(clashes) = copy_within_device(&mock, &sources, &storage, None, &control)
        else {
            panic!("expected a clash with the source itself");
        };
        let answers = HashMap::from([(clashes[0].source.clone(), ConflictChoice::KeepBoth)]);
        let result = done(copy_within_device(
            &mock,
            &sources,
            &storage,
            Some(&answers),
            &control,
        ));
        assert_eq!(result.report.completed, 1, "{:?}", result.report.failures);
        assert_eq!(mock.names(&storage), ["p (2).jpg", "p.jpg"]);
        assert_eq!(mock.data(&photo).unwrap(), b"photo");
    }

    #[test]
    fn a_folder_is_not_moved_into_itself_or_below_itself() {
        let mock = MockBackend::phone();
        let storage = mock.storage_root();
        let outer = mock.folder(&storage, "Outer");
        let inner = mock.folder(&outer, "Inner");
        let sources = vec![PortableSource {
            item: outer.clone(),
            is_folder: true,
            size: 0,
            modified: None,
        }];
        let (cancelled, progress) = quiet();
        let control = Control {
            cancelled: &cancelled,
            progress: &progress,
        };
        for destination in [&outer, &inner] {
            let result = done(move_within_device(
                &mock,
                &sources,
                destination,
                None,
                &control,
            ));
            assert_eq!(
                result.report.operation_error.as_deref(),
                Some("Outer cannot be moved into itself or one of its own folders")
            );
        }
        assert_eq!(mock.names(&outer), ["Inner"]);
        assert_eq!(mock.names(&storage), ["Outer"]);
    }

    #[test]
    fn batch_rename_plans_and_commits_each_parent_folder_separately() {
        let mock = MockBackend::nextcloud();
        let storage = mock.storage_root();
        let first = mock.folder(&storage, "First");
        let second = mock.folder(&storage, "Second");
        let first_file = mock.file(&first, "one.txt", b"first");
        let second_file = mock.file(&second, "one.txt", b"second");
        mock.file(&second, "taken.txt", b"taken");
        let candidate = |item: &PortableItemRef| PortableRenameCandidate {
            item: item.clone(),
            is_folder: false,
            mord: 0,
        };
        let candidates = vec![candidate(&first_file), candidate(&second_file)];
        let existing = HashMap::from([
            (first.key(), vec!["one.txt".to_string()]),
            (
                second.key(),
                vec!["one.txt".to_string(), "taken.txt".to_string()],
            ),
        ]);
        let plan = plan_rename(
            &candidates,
            &existing,
            &crate::rename::RenameRule {
                find: "one".into(),
                replace_with: "renamed".into(),
                add_date: false,
                add_id: false,
            },
        );
        assert!(plan.conflicts.is_empty());
        assert_eq!(
            plan.ops.len(),
            2,
            "same target in different folders is fine"
        );
        let blocked = plan_rename(
            &candidates,
            &existing,
            &crate::rename::RenameRule {
                find: "one".into(),
                replace_with: "taken".into(),
                add_date: false,
                add_id: false,
            },
        );
        assert_eq!(blocked.ops.len(), 1);
        assert_eq!(blocked.conflicts.len(), 1);
        assert_eq!(blocked.conflicts[0].0, "one.txt");
        assert_eq!(blocked.conflicts[0].1, "taken.txt");

        let committed = commit_rename_plan(&mock, &plan);
        assert_eq!(committed.report.completed, 2);
        assert_eq!(committed.applied.len(), 2);
        assert_eq!(first_file.name, "one.txt");
        assert_eq!(second_file.name, "one.txt");
        assert_eq!(mock.names(&first), ["renamed.txt"]);
        assert_eq!(mock.names(&second), ["renamed.txt", "taken.txt"]);
        for op in committed.applied {
            let change = PortableChange::Renamed {
                parent: op.item.parent().unwrap(),
                from: op.from,
                to: op.to,
            };
            apply_change(&mock, &change, false).unwrap();
        }
        assert_eq!(mock.names(&first), ["one.txt"]);
        assert_eq!(mock.names(&second), ["one.txt", "taken.txt"]);
    }
}

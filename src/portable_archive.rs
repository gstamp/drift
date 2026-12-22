//! Zip compression and extraction on portable devices and server accounts.
//!
//! Archives are built in a local temporary file and uploaded through the
//! portable session, and downloaded archives are extracted through the same
//! session, so no server or device needs a filesystem path.

use crate::portable_devices::{
    PortableBackend, PortableError, PortableErrorKind, PortableItemRef, PortableSession,
};
use crate::portable_transfer::{Control, Outcome, PortableSource, TransferResult};
use crate::zip_create::{dos_time, is_precompressed};
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufWriter, Read, Seek, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

const COPY_BUFFER: usize = 256 * 1024;
static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

struct TempFile {
    path: PathBuf,
}

impl TempFile {
    fn new(tag: &str) -> Result<Self, PortableError> {
        let root = std::env::temp_dir().join("Drift").join("portable-archives");
        std::fs::create_dir_all(&root).map_err(|error| {
            PortableError::other(format!("Could not prepare a temporary folder: {error}"))
        })?;
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos());
        let serial = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        let path = root.join(format!("{}-{nanos}-{serial}-{tag}.tmp", std::process::id()));
        Ok(Self { path })
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn cancelled() -> PortableError {
    PortableError::new(PortableErrorKind::Cancelled, "The operation was cancelled")
}

fn io_error(error: std::io::Error, context: impl std::fmt::Display) -> PortableError {
    PortableError::new(PortableErrorKind::Other, format!("{context}: {error}"))
}

struct ZipNode {
    item: PortableItemRef,
    is_folder: bool,
    size: u64,
    modified: Option<SystemTime>,
    children: Vec<ZipNode>,
}

impl ZipNode {
    fn bytes(&self) -> u64 {
        if self.is_folder {
            self.children.iter().map(ZipNode::bytes).sum()
        } else {
            self.size
        }
    }
}

fn walk(
    session: &mut dyn PortableSession,
    source: PortableSource,
    control: &Control<'_>,
) -> Result<ZipNode, PortableError> {
    if !source.is_folder {
        return Ok(ZipNode {
            item: source.item,
            is_folder: false,
            size: source.size,
            modified: source.modified,
            children: Vec::new(),
        });
    }
    if control.is_cancelled() {
        return Err(cancelled());
    }
    let mut entries = Vec::new();
    session.list(&source.item.object_id, &mut |chunk| entries.extend(chunk))?;
    entries.sort_by(|left, right| left.name.cmp(&right.name));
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
        children.push(walk(session, child, control)?);
    }
    Ok(ZipNode {
        item: source.item,
        is_folder: true,
        size: 0,
        modified: source.modified,
        children,
    })
}

fn walk_source(
    session: &mut dyn PortableSession,
    mut source: PortableSource,
    control: &Control<'_>,
) -> Result<ZipNode, PortableError> {
    if !source.is_folder {
        if let Some(size) = session.file_size(&source.item.object_id)? {
            source.size = size;
        }
    }
    walk(session, source, control)
}

fn unique_top_name(name: &str, is_dir: bool, used: &mut HashSet<String>) -> String {
    if used.insert(name.to_lowercase()) {
        return name.to_string();
    }
    let stem = if is_dir {
        name
    } else {
        crate::fs::stem_of(name)
    };
    let extension = if is_dir { "" } else { crate::fs::ext_of(name) };
    let suffix = if extension.is_empty() {
        String::new()
    } else {
        format!(".{extension}")
    };
    (2u32..)
        .map(|index| format!("{stem} ({index}){suffix}"))
        .find(|candidate| used.insert(candidate.to_lowercase()))
        .unwrap_or_else(|| name.to_string())
}

fn archive_base_name(sources: &[PortableSource], destination: &PortableItemRef) -> String {
    let base = if let [only] = sources {
        if only.is_folder {
            only.item.name.clone()
        } else {
            let name = &only.item.name;
            match name.rfind('.') {
                Some(dot) if dot > 0 => name[..dot].to_string(),
                _ => name.clone(),
            }
        }
    } else {
        destination.name.clone()
    };
    if base.trim().is_empty() {
        "Archive".to_string()
    } else {
        base
    }
}

fn unique_archive_name(base: &str, taken: &HashSet<String>) -> String {
    let first = format!("{base}.zip");
    if !taken.contains(&first.to_lowercase()) {
        return first;
    }
    (2u32..)
        .map(|index| format!("{base} ({index}).zip"))
        .find(|candidate| !taken.contains(&candidate.to_lowercase()))
        .unwrap_or(first)
}

fn child_names(
    session: &mut dyn PortableSession,
    parent: &PortableItemRef,
) -> Result<Vec<String>, PortableError> {
    let mut entries = Vec::new();
    session.list(&parent.object_id, &mut |chunk| entries.extend(chunk))?;
    Ok(entries.into_iter().map(|entry| entry.name).collect())
}

struct ArchiveMeter<'a, 'b> {
    control: &'a Control<'b>,
    done: u64,
    total: u64,
}

impl ArchiveMeter<'_, '_> {
    fn advance(&mut self, bytes: u64) {
        self.done += bytes;
        (self.control.progress)(self.done.min(self.total), self.total.max(1));
    }
}

fn write_zip_node<W: Write + Seek>(
    zip: &mut ZipWriter<W>,
    session: &mut dyn PortableSession,
    node: &ZipNode,
    entry_name: &str,
    meter: &mut ArchiveMeter<'_, '_>,
    files: &mut usize,
) -> Result<(), PortableError> {
    let options = SimpleFileOptions::default()
        .last_modified_time(dos_time(node.modified))
        .large_file(!node.is_folder && node.size >= u64::from(u32::MAX));
    if node.is_folder {
        let directory = format!("{entry_name}/");
        zip.add_directory(directory.as_str(), options)
            .map_err(|error| {
                PortableError::other(format!("Could not add {entry_name}: {error}"))
            })?;
        for child in &node.children {
            if meter.control.is_cancelled() {
                return Err(cancelled());
            }
            let child_name = format!("{entry_name}/{}", child.item.name);
            write_zip_node(zip, session, child, &child_name, meter, files)?;
        }
        return Ok(());
    }
    let method = if is_precompressed(entry_name) || node.size == 0 {
        CompressionMethod::Stored
    } else {
        CompressionMethod::Deflated
    };
    zip.start_file(entry_name, options.compression_method(method))
        .map_err(|error| PortableError::other(format!("Could not add {entry_name}: {error}")))?;
    let mut reader = session.read(&node.item.object_id)?;
    let mut buffer = vec![0u8; reader.chunk_size().clamp(1, COPY_BUFFER)];
    loop {
        if meter.control.is_cancelled() {
            return Err(cancelled());
        }
        let count = reader.read_chunk(&mut buffer)?;
        if count == 0 {
            break;
        }
        zip.write_all(&buffer[..count]).map_err(|error| {
            PortableError::other(format!("Could not write {entry_name}: {error}"))
        })?;
        meter.advance(count as u64);
    }
    *files += 1;
    Ok(())
}

/// Compress selected device or server items into a new zip in `destination`.
pub(crate) fn compress(
    backend: &dyn PortableBackend,
    sources: &[PortableSource],
    destination: &PortableItemRef,
    control: &Control<'_>,
) -> Outcome<TransferResult> {
    let mut result = TransferResult::default();
    if sources.is_empty() {
        result.report.operation_error = Some("Select files or folders to compress".into());
        return Outcome::Done(result);
    }
    let mut session = match backend.open(&destination.device_id) {
        Ok(session) => session,
        Err(error) => {
            result.report.operation_error = Some(error.message);
            return Outcome::Done(result);
        }
    };
    let existing = match child_names(session.as_mut(), destination) {
        Ok(names) => names,
        Err(error) => {
            result.report.operation_error = Some(error.message);
            return Outcome::Done(result);
        }
    };
    let taken: HashSet<String> = existing.iter().map(|name| name.to_lowercase()).collect();
    let base = archive_base_name(sources, destination);
    let archive_name = unique_archive_name(&base, &taken);

    let mut nodes = Vec::with_capacity(sources.len());
    for source in sources {
        match walk_source(session.as_mut(), source.clone(), control) {
            Ok(node) => nodes.push(node),
            Err(error) if error.kind == PortableErrorKind::Cancelled => {
                result.report.cancelled = true;
                result.report.cancelled_items = 1;
                return Outcome::Done(result);
            }
            Err(error) => {
                result.report.operation_error = Some(error.message);
                return Outcome::Done(result);
            }
        }
    }
    let total_sources = nodes.iter().map(ZipNode::bytes).sum::<u64>();
    let mut files = 0usize;

    let temp = match TempFile::new("compress") {
        Ok(temp) => temp,
        Err(error) => {
            result.report.operation_error = Some(error.message);
            return Outcome::Done(result);
        }
    };
    let build = (|| -> Result<u64, PortableError> {
        let file = File::create(&temp.path)
            .map_err(|error| io_error(error, "Could not create the archive"))?;
        let mut zip = ZipWriter::new(BufWriter::with_capacity(1 << 20, file));
        let mut meter = ArchiveMeter {
            control,
            done: 0,
            total: total_sources,
        };
        (control.progress)(0, total_sources.max(1));
        let mut used_top = HashSet::new();
        for node in &nodes {
            if control.is_cancelled() {
                return Err(cancelled());
            }
            let top_name = unique_top_name(&node.item.name, node.is_folder, &mut used_top);
            write_zip_node(
                &mut zip,
                session.as_mut(),
                node,
                &top_name,
                &mut meter,
                &mut files,
            )?;
        }
        let mut writer = zip.finish().map_err(|error| {
            PortableError::other(format!("Could not finish the archive: {error}"))
        })?;
        writer
            .flush()
            .map_err(|error| io_error(error, "Could not finish the archive"))?;
        drop(writer);
        std::fs::metadata(&temp.path)
            .map(|metadata| metadata.len())
            .map_err(|error| io_error(error, "Could not read the archive"))
    })();
    let archive_size = match build {
        Ok(size) => size,
        Err(error) if error.kind == PortableErrorKind::Cancelled => {
            result.report.cancelled = true;
            result.report.cancelled_items = 1;
            return Outcome::Done(result);
        }
        Err(error) => {
            result.report.operation_error = Some(error.message);
            return Outcome::Done(result);
        }
    };

    let upload = (|| -> Result<(), PortableError> {
        let mut file = File::open(&temp.path)
            .map_err(|error| io_error(error, "Could not open the archive"))?;
        let mut writer =
            session.create_file(&destination.object_id, &archive_name, archive_size)?;
        let mut buffer = vec![0u8; COPY_BUFFER];
        let mut done = total_sources;
        let total = total_sources.saturating_add(archive_size).max(1);
        loop {
            if control.is_cancelled() {
                writer.revert();
                return Err(cancelled());
            }
            let count = match file.read(&mut buffer) {
                Ok(count) => count,
                Err(error) => {
                    writer.revert();
                    return Err(io_error(error, "Could not read the archive"));
                }
            };
            if count == 0 {
                break;
            }
            if let Err(error) = writer.write_chunk(&buffer[..count]) {
                writer.revert();
                return Err(error);
            }
            done = done.saturating_add(count as u64);
            (control.progress)(done.min(total), total);
        }
        writer.commit()?;
        Ok(())
    })();
    match upload {
        Ok(()) => {
            let total = total_sources.saturating_add(archive_size).max(1);
            (control.progress)(total, total);
            result.report.completed = 1;
            result.changed.push(destination.clone());
            result
                .created
                .push((destination.clone(), archive_name.clone()));
            result.archive_name = Some(archive_name);
            result.archive_files = files;
        }
        Err(error) if error.kind == PortableErrorKind::Cancelled => {
            result.report.cancelled = true;
            result.report.cancelled_items = 1;
        }
        Err(error) => {
            result.report.operation_error = Some(error.message);
        }
    }
    Outcome::Done(result)
}

fn download_archive(
    session: &mut dyn PortableSession,
    archive: &PortableSource,
    temp: &TempFile,
    control: &Control<'_>,
) -> Result<u64, PortableError> {
    let mut reader = session.read(&archive.item.object_id)?;
    let mut file = File::create(&temp.path)
        .map_err(|error| io_error(error, format!("Could not save {}", archive.item.name)))?;
    let mut buffer = vec![0u8; reader.chunk_size().clamp(1, COPY_BUFFER)];
    let mut total = 0u64;
    loop {
        if control.is_cancelled() {
            return Err(cancelled());
        }
        let count = reader.read_chunk(&mut buffer)?;
        if count == 0 {
            break;
        }
        file.write_all(&buffer[..count])
            .map_err(|error| io_error(error, format!("Could not save {}", archive.item.name)))?;
        total += count as u64;
    }
    file.flush()
        .map_err(|error| io_error(error, format!("Could not save {}", archive.item.name)))?;
    Ok(total)
}

fn ensure_folder(
    session: &mut dyn PortableSession,
    root_id: &str,
    folders: &mut HashMap<Vec<String>, String>,
    parts: &[String],
) -> Result<String, PortableError> {
    let mut prefix = Vec::new();
    let mut parent = root_id.to_string();
    for part in parts {
        prefix.push(part.clone());
        if let Some(id) = folders.get(&prefix) {
            parent = id.clone();
            continue;
        }
        let id = session.create_folder(&parent, part)?;
        folders.insert(prefix.clone(), id.clone());
        parent = id;
    }
    Ok(parent)
}

/// Explorer-style `name - Copy` allocation for an extracted top-level item.
fn copy_name(name: &str, is_folder: bool, taken: &mut HashSet<String>) -> String {
    if taken.insert(name.to_lowercase()) {
        return name.to_string();
    }
    let stem = if is_folder {
        name
    } else {
        crate::fs::stem_of(name)
    };
    let extension = if is_folder {
        ""
    } else {
        crate::fs::ext_of(name)
    };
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

fn archive_stem(name: &str) -> String {
    match name.rfind('.') {
        Some(dot) if dot > 0 => name[..dot].to_string(),
        _ => name.to_string(),
    }
}

struct ZipEntryPlan {
    index: usize,
    parts: Vec<String>,
    is_dir: bool,
}

/// Extract selected zip archives from a device or server folder.
pub(crate) fn extract(
    backend: &dyn PortableBackend,
    archives: &[PortableSource],
    destination: &PortableItemRef,
    into_folder: bool,
    control: &Control<'_>,
) -> Outcome<TransferResult> {
    let mut result = TransferResult::default();
    if archives.is_empty() {
        result.report.operation_error = Some("Select one or more zip archives first".into());
        return Outcome::Done(result);
    }
    let mut session = match backend.open(&destination.device_id) {
        Ok(session) => session,
        Err(error) => {
            result.report.operation_error = Some(error.message);
            return Outcome::Done(result);
        }
    };
    let mut taken: HashSet<String> = match child_names(session.as_mut(), destination) {
        Ok(names) => names.into_iter().map(|name| name.to_lowercase()).collect(),
        Err(error) => {
            result.report.operation_error = Some(error.message);
            return Outcome::Done(result);
        }
    };
    let mut downloaded = 0u64;
    let total_estimate = archives
        .iter()
        .map(|archive| archive.size)
        .sum::<u64>()
        .max(1);

    'archives: for (archive_index, archive) in archives.iter().enumerate() {
        if control.is_cancelled() {
            result.report.cancelled = true;
            result.report.cancelled_items += archives.len() - archive_index;
            break;
        }
        if archive.is_folder || !crate::archives::is_archive_name(&archive.item.name) {
            result
                .report
                .failures
                .push(format!("{}: not a zip archive", archive.item.name));
            continue;
        }
        let temp = match TempFile::new("extract") {
            Ok(temp) => temp,
            Err(error) => {
                result.report.failures.push(error.message);
                continue;
            }
        };
        match download_archive(session.as_mut(), archive, &temp, control) {
            Ok(bytes) => {
                downloaded = downloaded.saturating_add(bytes);
                (control.progress)(downloaded.min(total_estimate), total_estimate);
            }
            Err(error) if error.kind == PortableErrorKind::Cancelled => {
                result.report.cancelled = true;
                result.report.cancelled_items += archives.len() - archive_index;
                break;
            }
            Err(error) => {
                result
                    .report
                    .failures
                    .push(format!("{}: {}", archive.item.name, error.message));
                continue;
            }
        }
        let file = match File::open(&temp.path) {
            Ok(file) => file,
            Err(error) => {
                result
                    .report
                    .failures
                    .push(format!("{}: {error}", archive.item.name));
                continue;
            }
        };
        let mut zip = match ZipArchive::new(file) {
            Ok(zip) => zip,
            Err(error) => {
                result.report.failures.push(format!(
                    "{}: could not read the zip archive: {error}",
                    archive.item.name
                ));
                continue;
            }
        };
        let mut entries = Vec::new();
        let mut skipped_unsafe = 0usize;
        for index in 0..zip.len() {
            let Ok(file) = zip.by_index_raw(index) else {
                skipped_unsafe += 1;
                continue;
            };
            let is_dir = file.is_dir();
            let name = file.name().to_string();
            drop(file);
            let Some(parts) = crate::archives::safe_components(&name) else {
                skipped_unsafe += 1;
                continue;
            };
            entries.push(ZipEntryPlan {
                index,
                parts,
                is_dir,
            });
        }
        if skipped_unsafe > 0 {
            let unit = if skipped_unsafe == 1 {
                "entry"
            } else {
                "entries"
            };
            result.report.failures.push(format!(
                "{}: skipped {skipped_unsafe} rejected archive {unit}",
                archive.item.name
            ));
        }
        let mut top_order: Vec<String> = Vec::new();
        let mut top_folder: HashMap<String, bool> = HashMap::new();
        for entry in &entries {
            let top = &entry.parts[0];
            let folder = entry.is_dir || entry.parts.len() > 1;
            if let Some(existing) = top_folder.get_mut(top) {
                *existing |= folder;
            } else {
                top_order.push(top.clone());
                top_folder.insert(top.clone(), folder);
            }
        }
        if top_order.is_empty() {
            continue;
        }
        let single_folder =
            top_order.len() == 1 && top_folder.get(&top_order[0]).copied().unwrap_or(false);
        let mut top_final = HashMap::new();
        let mut synthesized_folder = None;
        if !into_folder || single_folder {
            for top in &top_order {
                let is_folder = top_folder.get(top).copied().unwrap_or(false);
                let final_name = copy_name(top, is_folder, &mut taken);
                top_final.insert(top.clone(), final_name);
            }
        } else {
            let base = archive_stem(&archive.item.name);
            synthesized_folder = Some(copy_name(&base, true, &mut taken));
        }

        let mut folders: HashMap<Vec<String>, String> = HashMap::new();
        let mut created_here: Vec<String> = Vec::new();
        let mut completed_here = 0usize;
        if let Some(folder) = &synthesized_folder {
            match ensure_folder(
                session.as_mut(),
                &destination.object_id,
                &mut folders,
                std::slice::from_ref(folder),
            ) {
                Ok(_) => {
                    created_here.push(folder.clone());
                    completed_here += 1;
                }
                Err(error) => {
                    result
                        .report
                        .failures
                        .push(format!("{}: {}", archive.item.name, error.message));
                    continue;
                }
            }
        }
        if synthesized_folder.is_none() {
            let mut failed_setup = false;
            for top in &top_order {
                if !top_folder.get(top).copied().unwrap_or(false) {
                    continue;
                }
                let final_name = top_final[top].clone();
                match ensure_folder(
                    session.as_mut(),
                    &destination.object_id,
                    &mut folders,
                    std::slice::from_ref(&final_name),
                ) {
                    Ok(_) => {
                        created_here.push(final_name);
                        completed_here += 1;
                    }
                    Err(error) => {
                        result
                            .report
                            .failures
                            .push(format!("{}: {}", archive.item.name, error.message));
                        failed_setup = true;
                        break;
                    }
                }
            }
            if failed_setup {
                for name in created_here {
                    result.created.push((destination.clone(), name));
                }
                continue;
            }
        }

        let mut cancelled_search = false;
        for entry in &entries {
            if control.is_cancelled() {
                cancelled_search = true;
                break;
            }
            let server_parts: Vec<String> = if let Some(folder) = &synthesized_folder {
                let mut parts = vec![folder.clone()];
                parts.extend(entry.parts.iter().cloned());
                parts
            } else {
                let mut parts = vec![top_final[&entry.parts[0]].clone()];
                parts.extend(entry.parts[1..].iter().cloned());
                parts
            };
            if entry.is_dir {
                if let Err(error) = ensure_folder(
                    session.as_mut(),
                    &destination.object_id,
                    &mut folders,
                    &server_parts,
                ) {
                    result
                        .report
                        .failures
                        .push(format!("{}: {}", archive.item.name, error.message));
                    break;
                }
                continue;
            }
            let parent_parts = &server_parts[..server_parts.len() - 1];
            let file_name = server_parts[server_parts.len() - 1].clone();
            let parent_id = match ensure_folder(
                session.as_mut(),
                &destination.object_id,
                &mut folders,
                parent_parts,
            ) {
                Ok(id) => id,
                Err(error) => {
                    result
                        .report
                        .failures
                        .push(format!("{}: {}", archive.item.name, error.message));
                    break;
                }
            };
            let top_file = synthesized_folder.is_none() && entry.parts.len() == 1;
            let mut zip_file = match zip.by_index(entry.index) {
                Ok(file) => file,
                Err(error) => {
                    result.report.failures.push(format!(
                        "{}: could not read {}: {error}",
                        archive.item.name, file_name
                    ));
                    continue;
                }
            };
            let size = zip_file.size();
            let mut writer = Some(match session.create_file(&parent_id, &file_name, size) {
                Ok(writer) => writer,
                Err(error) => {
                    result.report.failures.push(format!(
                        "{}: {}: {}",
                        archive.item.name, file_name, error.message
                    ));
                    continue;
                }
            });
            let mut buffer = vec![0u8; COPY_BUFFER];
            let mut failed = false;
            loop {
                if control.is_cancelled() {
                    if let Some(writer) = writer.take() {
                        writer.revert();
                    }
                    cancelled_search = true;
                    break;
                }
                let count = match zip_file.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(count) => count,
                    Err(error) => {
                        if let Some(writer) = writer.take() {
                            writer.revert();
                        }
                        result
                            .report
                            .failures
                            .push(format!("{}: {}: {error}", archive.item.name, file_name));
                        failed = true;
                        break;
                    }
                };
                if let Some(writer) = writer.as_mut() {
                    if let Err(error) = writer.write_chunk(&buffer[..count]) {
                        result.report.failures.push(format!(
                            "{}: {}: {}",
                            archive.item.name, file_name, error.message
                        ));
                        failed = true;
                        break;
                    }
                }
            }
            if failed {
                if let Some(writer) = writer.take() {
                    writer.revert();
                }
            }
            if cancelled_search {
                break;
            }
            if failed {
                continue;
            }
            let Some(writer) = writer.take() else {
                continue;
            };
            match writer.commit() {
                Ok(_) => {
                    if top_file {
                        created_here.push(file_name);
                        completed_here += 1;
                    }
                }
                Err(error) => {
                    result.report.failures.push(format!(
                        "{}: {}: {}",
                        archive.item.name, file_name, error.message
                    ));
                }
            }
        }
        for name in created_here {
            result.created.push((destination.clone(), name));
        }
        result.report.completed += completed_here;
        if !result.changed.contains(destination) {
            result.changed.push(destination.clone());
        }
        if cancelled_search || control.is_cancelled() {
            result.report.cancelled = true;
            result.report.cancelled_items += archives.len() - archive_index;
            break 'archives;
        }
    }
    (control.progress)(total_estimate, total_estimate);
    Outcome::Done(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::portable_devices::mock::MockBackend;

    fn source(mock: &MockBackend, item: &PortableItemRef) -> PortableSource {
        PortableSource {
            item: item.clone(),
            is_folder: mock.is_folder(item),
            size: mock.data(item).map_or(0, |data| data.len() as u64),
            modified: Some(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_600_000_000)),
        }
    }

    fn done<T>(outcome: Outcome<T>) -> T {
        match outcome {
            Outcome::Done(value) => value,
            Outcome::Ask(_) => panic!("unexpected clash question"),
        }
    }

    fn quiet() -> (impl Fn() -> bool, impl Fn(u64, u64)) {
        (|| false, |_, _| {})
    }

    #[test]
    fn compress_uploads_a_zip_built_from_the_session() {
        let mock = MockBackend::nextcloud();
        let storage = mock.storage_root();
        let source_dir = mock.folder(&storage, "Source");
        let folder = mock.folder(&source_dir, "Album");
        mock.file(&folder, "one.txt", b"hello");
        mock.file(&source_dir, "note.md", b"note");
        let (cancelled, progress) = quiet();
        let control = Control {
            cancelled: &cancelled,
            progress: &progress,
        };
        let result = done(compress(
            &mock,
            &[
                PortableSource {
                    item: folder.clone(),
                    is_folder: true,
                    size: 0,
                    modified: None,
                },
                source(&mock, &mock.child(&source_dir, "note.md").unwrap()),
            ],
            &source_dir,
            &control,
        ));
        assert_eq!(result.report.completed, 1);
        assert_eq!(result.archive_name.as_deref(), Some("Source.zip"));
        assert_eq!(result.archive_files, 2);
        let created = mock.child(&source_dir, "Source.zip").unwrap();
        let bytes = mock.data(&created).unwrap();
        let archive = ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
        let mut names: Vec<_> = archive.file_names().map(str::to_string).collect();
        names.sort();
        assert_eq!(
            names,
            ["Album/", "Album/one.txt", "note.md"],
            "the archive keeps the selected tree"
        );
    }

    #[test]
    fn extract_writes_files_into_the_session_folder() {
        let mock = MockBackend::nextcloud();
        let storage = mock.storage_root();
        let source_dir = mock.folder(&storage, "Source");
        let dir = std::env::temp_dir().join(format!(
            "drift-portable-extract-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let zip_path = dir.join("pack.zip");
        {
            let file = File::create(&zip_path).unwrap();
            let mut zip = ZipWriter::new(file);
            zip.start_file("hello.txt", SimpleFileOptions::default())
                .unwrap();
            zip.write_all(b"hi").unwrap();
            zip.add_directory("folder/", SimpleFileOptions::default())
                .unwrap();
            zip.start_file("folder/inner.txt", SimpleFileOptions::default())
                .unwrap();
            zip.write_all(b"inside").unwrap();
            zip.finish().unwrap();
        }
        let bytes = std::fs::read(&zip_path).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        mock.file(&source_dir, "pack.zip", &bytes);
        let archive = mock.child(&source_dir, "pack.zip").unwrap();
        let (cancelled, progress) = quiet();
        let control = Control {
            cancelled: &cancelled,
            progress: &progress,
        };
        let result = done(extract(
            &mock,
            &[source(&mock, &archive)],
            &source_dir,
            false,
            &control,
        ));
        assert_eq!(result.report.completed, 2);
        assert_eq!(mock.names(&source_dir), ["folder", "hello.txt", "pack.zip"]);
        let hello = mock.child(&source_dir, "hello.txt").unwrap();
        assert_eq!(mock.data(&hello).unwrap(), b"hi");
        let folder = mock.child(&source_dir, "folder").unwrap();
        let inner = mock.child(&folder, "inner.txt").unwrap();
        assert_eq!(mock.data(&inner).unwrap(), b"inside");

        // Extracting again does not replace anything.
        let again = done(extract(
            &mock,
            &[source(&mock, &archive)],
            &source_dir,
            false,
            &control,
        ));
        assert_eq!(again.report.completed, 2);
        assert!(mock.child(&source_dir, "hello - Copy.txt").is_some());
        assert!(mock.child(&source_dir, "folder - Copy").is_some());
    }

    #[test]
    fn extract_skips_unsafe_entries_and_reports_them() {
        let mock = MockBackend::nextcloud();
        let storage = mock.storage_root();
        let source_dir = mock.folder(&storage, "Source");
        let mut bytes = Vec::new();
        {
            let mut zip = ZipWriter::new(std::io::Cursor::new(&mut bytes));
            zip.start_file("safe.txt", SimpleFileOptions::default())
                .unwrap();
            zip.write_all(b"safe").unwrap();
            zip.start_file("../escape.txt", SimpleFileOptions::default())
                .unwrap();
            zip.write_all(b"escape").unwrap();
            zip.finish().unwrap();
        }
        mock.file(&source_dir, "pack.zip", &bytes);
        let archive = mock.child(&source_dir, "pack.zip").unwrap();
        let (cancelled, progress) = quiet();
        let control = Control {
            cancelled: &cancelled,
            progress: &progress,
        };
        let result = done(extract(
            &mock,
            &[source(&mock, &archive)],
            &source_dir,
            false,
            &control,
        ));
        assert_eq!(result.report.completed, 1);
        assert!(mock.child(&source_dir, "safe.txt").is_some());
        assert_eq!(
            result.report.failures,
            ["pack.zip: skipped 1 rejected archive entry"]
        );
        assert!(mock.child(&storage, "escape.txt").is_none());
    }

    #[test]
    fn extract_into_folder_uses_a_new_folder_for_mixed_contents() {
        let mock = MockBackend::nextcloud();
        let storage = mock.storage_root();
        let source_dir = mock.folder(&storage, "Source");
        let dir = std::env::temp_dir().join(format!(
            "drift-portable-extract-folder-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let zip_path = dir.join("pack.zip");
        {
            let file = File::create(&zip_path).unwrap();
            let mut zip = ZipWriter::new(file);
            zip.start_file("a.txt", SimpleFileOptions::default())
                .unwrap();
            zip.write_all(b"a").unwrap();
            zip.start_file("b.txt", SimpleFileOptions::default())
                .unwrap();
            zip.write_all(b"b").unwrap();
            zip.finish().unwrap();
        }
        let bytes = std::fs::read(&zip_path).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        mock.file(&source_dir, "pack.zip", &bytes);
        let archive = mock.child(&source_dir, "pack.zip").unwrap();
        let (cancelled, progress) = quiet();
        let control = Control {
            cancelled: &cancelled,
            progress: &progress,
        };
        let result = done(extract(
            &mock,
            &[source(&mock, &archive)],
            &source_dir,
            true,
            &control,
        ));
        assert_eq!(result.report.completed, 1);
        assert_eq!(mock.names(&source_dir), ["pack", "pack.zip"]);
        let folder = mock.child(&source_dir, "pack").unwrap();
        assert_eq!(mock.names(&folder), ["a.txt", "b.txt"]);
    }
}

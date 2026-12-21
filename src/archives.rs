//! Zip archives browsed as read-only folders.
//!
//! An archive location is the archive file's path followed by the folders
//! inside it, e.g. `C:\Downloads\release.zip\bin`. The filesystem cannot open
//! such a path, so every read goes through this module and every mutation is
//! refused (see [`refuse_mutation`]).
//!
//! The first visit reads only the zip central directory and builds an
//! in-memory folder index. Moving between folders inside the archive is then a
//! hash lookup. Indexes are cached by `(path, length, modified time)`, so a
//! rewritten archive is indexed again on its next read. Drift never holds an
//! archive file open between reads, so other programs can replace or delete it.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufReader, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::fs::DirectoryReadResult;
use crate::FileEntry;

/// Extensions Drift opens as browsable archives.
/// Why archive failed. The message is the text the UI shows, kept as written.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct ArchiveError {
    pub kind: ArchiveErrorKind,
    message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ArchiveErrorKind {
    /// The operation failed, or the platform or a helper reported an error.
    Failed,
}

impl ArchiveError {
    pub fn new(kind: ArchiveErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    pub fn failed(message: impl Into<String>) -> Self {
        Self::new(ArchiveErrorKind::Failed, message)
    }

    /// The user-facing text.
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl From<String> for ArchiveError {
    fn from(message: String) -> Self {
        Self::failed(message)
    }
}

impl From<&str> for ArchiveError {
    fn from(message: &str) -> Self {
        Self::failed(message)
    }
}

const ARCHIVE_EXTENSIONS: &[&str] = &["zip"];
/// Parsed archives kept in memory. Each index costs roughly 100 bytes per entry.
const MAX_CACHED_ARCHIVES: usize = 8;
/// Known archive files remembered by `locate` before the set is cleared.
const MAX_KNOWN_ARCHIVES: usize = 4096;

pub const READ_ONLY_MESSAGE: &str = "Archives are read-only in Drift";

/// Whether a file name has an extension Drift browses as an archive.
pub fn is_archive_name(name: &str) -> bool {
    Path::new(name)
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            ARCHIVE_EXTENSIONS
                .iter()
                .any(|known| extension.eq_ignore_ascii_case(known))
        })
}

/// A location at or below an archive file on disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArchiveLocation {
    /// The outermost archive, which is a real file.
    pub archive: PathBuf,
    /// Components below the archive root. Nested archives appear as ordinary
    /// components, e.g. `["inner.zip", "docs"]`.
    pub inner: Vec<String>,
}

impl ArchiveLocation {
    pub fn is_root(&self) -> bool {
        self.inner.is_empty()
    }
}

static KNOWN_ARCHIVES: LazyLock<Mutex<std::collections::HashSet<String>>> =
    LazyLock::new(Default::default);

fn known_key(path: &Path) -> String {
    path.to_string_lossy().replace('/', "\\").to_lowercase()
}

fn is_archive_file(path: &Path) -> bool {
    let key = known_key(path);
    if KNOWN_ARCHIVES
        .lock()
        .map(|known| known.contains(&key))
        .unwrap_or(false)
    {
        return true;
    }
    let is_file = std::fs::metadata(path).is_ok_and(|metadata| metadata.is_file());
    if is_file {
        if let Ok(mut known) = KNOWN_ARCHIVES.lock() {
            if known.len() >= MAX_KNOWN_ARCHIVES {
                known.clear();
            }
            known.insert(key);
        }
    }
    is_file
}

/// Find the archive that contains `path`, if any. Paths without an archive
/// extension in any component return immediately without disk access.
pub fn locate(path: &Path) -> Option<ArchiveLocation> {
    let components: Vec<Component> = path.components().collect();
    let first_candidate = components.iter().position(|component| {
        matches!(component, Component::Normal(name) if is_archive_name(&name.to_string_lossy()))
    })?;
    let mut prefix = PathBuf::new();
    for (index, component) in components.iter().enumerate() {
        prefix.push(component.as_os_str());
        if index < first_candidate {
            continue;
        }
        let Component::Normal(name) = component else {
            continue;
        };
        if is_archive_name(&name.to_string_lossy()) && is_archive_file(&prefix) {
            let inner = components[index + 1..]
                .iter()
                .filter_map(|component| match component {
                    Component::Normal(name) => Some(name.to_string_lossy().into_owned()),
                    _ => None,
                })
                .collect();
            return Some(ArchiveLocation {
                archive: prefix,
                inner,
            });
        }
    }
    None
}

/// Whether `path` is an archive root or a folder inside one.
pub fn is_location(path: &Path) -> bool {
    locate(path).is_some()
}

/// Whether `path` names an item inside an archive (not the archive file itself).
pub fn is_member(path: &Path) -> bool {
    locate(path).is_some_and(|location| !location.is_root())
}

/// A user-facing refusal when any path is inside an archive. Pass
/// destinations as `containers`: an archive root counts there, because writing
/// into it would change the archive.
pub fn refuse_mutation(items: &[PathBuf], containers: &[&Path]) -> Option<String> {
    (items.iter().any(|path| is_member(path)) || containers.iter().any(|path| is_location(path)))
        .then(|| READ_ONLY_MESSAGE.to_string())
}

#[derive(Clone, Debug)]
struct IndexEntry {
    name: String,
    /// Lowercase `/`-joined path below the archive root.
    key: String,
    is_dir: bool,
    size: u64,
    modified: Option<SystemTime>,
    /// Where the entry's bytes live; `None` for folders the archive lists only
    /// implicitly.
    data: Option<DataLocation>,
    encrypted: bool,
}

/// What is needed to decompress one entry without the zip crate's own parse.
#[derive(Clone, Copy, Debug)]
struct DataLocation {
    method: u16,
    flags: u16,
    crc: u32,
    compressed: u64,
    local_header: u64,
}

#[derive(Clone, Debug, Default)]
struct DirNode {
    entry: Option<usize>,
    children: Vec<usize>,
    files: u64,
    folders: u64,
    bytes: u64,
}

/// Folder structure of one archive, built from its central directory.
#[derive(Debug, Default)]
pub struct ArchiveIndex {
    entries: Vec<IndexEntry>,
    by_key: HashMap<String, usize>,
    dirs: HashMap<String, DirNode>,
    /// Entries left out because their names would escape the archive or are
    /// not valid Windows names.
    pub skipped_unsafe: usize,
    pub compressed_bytes: u64,
}

/// Archive totals for the Inspector summary.
#[derive(Clone, Debug)]
pub struct ArchiveSummary {
    pub files: u64,
    pub folders: u64,
    pub bytes: u64,
    pub compressed_bytes: u64,
    pub skipped_unsafe: usize,
    pub encrypted: u64,
    /// Top-level items: name and whether each is a folder.
    pub top_level: Vec<(String, bool)>,
}

fn is_reserved_windows_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim_end();
    let upper = stem.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || ((upper.starts_with("COM") || upper.starts_with("LPT"))
        && upper.len() == 4
        && upper.as_bytes()[3].is_ascii_digit()
        && upper.as_bytes()[3] != b'0')
}

/// Split a zip entry name into safe path components. `None` means the name
/// would leave the archive root or cannot exist on Windows.
pub(crate) fn safe_components(name: &str) -> Option<Vec<String>> {
    let normalized = name.replace('\\', "/");
    if normalized.starts_with('/') {
        return None;
    }
    let mut parts = Vec::new();
    for part in normalized.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".."
            || part.ends_with('.')
            || part.ends_with(' ')
            || part
                .chars()
                .any(|c| c.is_control() || "<>:\"|?*".contains(c))
            || is_reserved_windows_name(part)
        {
            return None;
        }
        parts.push(part.to_string());
    }
    (!parts.is_empty()).then_some(parts)
}

/// Seconds east of UTC for local wall-clock times on one DOS date. Zip DOS
/// timestamps carry no time zone and are read as local time, like Explorer.
/// One conversion per distinct date keeps large archives fast.
fn local_offset_for_date(
    year: i64,
    month: u32,
    day: u32,
    offsets: &mut HashMap<(i64, u32, u32), i64>,
) -> i64 {
    *offsets.entry((year, month, day)).or_insert_with(|| {
        #[cfg(windows)]
        {
            use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
            use windows_sys::Win32::System::Time::{
                SystemTimeToFileTime, TzSpecificLocalTimeToSystemTime,
            };
            let local = SYSTEMTIME {
                wYear: year as u16,
                wMonth: month as u16,
                wDayOfWeek: 0,
                wDay: day as u16,
                wHour: 12,
                wMinute: 0,
                wSecond: 0,
                wMilliseconds: 0,
            };
            let mut utc = SYSTEMTIME::default();
            let mut local_ft = FILETIME::default();
            let mut utc_ft = FILETIME::default();
            // SAFETY: TzSpecificLocalTimeToSystemTime and SystemTimeToFileTime read the two stack SYSTEMTIME values and write the two FILETIME outputs, all alive for the call. A null time zone argument means the local zone.
            let converted = unsafe {
                TzSpecificLocalTimeToSystemTime(std::ptr::null(), &local, &mut utc) != 0
                    && SystemTimeToFileTime(&local, &mut local_ft) != 0
                    && SystemTimeToFileTime(&utc, &mut utc_ft) != 0
            };
            if !converted {
                return 0;
            }
            let ticks = |ft: FILETIME| {
                ((u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime)) as i64
            };
            (ticks(local_ft) - ticks(utc_ft)) / 10_000_000
        }
        #[cfg(not(windows))]
        {
            let _ = (year, month, day);
            0
        }
    })
}

fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let yoe = year - era * 400;
    let month = i64::from(month);
    let doy = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn dos_time(
    date: u16,
    time: u16,
    offsets: &mut HashMap<(i64, u32, u32), i64>,
) -> Option<SystemTime> {
    let year = 1980 + i64::from(date >> 9);
    let month = u32::from((date >> 5) & 0x0f);
    let day = u32::from(date & 0x1f);
    let hour = i64::from(time >> 11);
    let minute = i64::from((time >> 5) & 0x3f);
    let second = i64::from((time & 0x1f) * 2).min(59);
    if !(1..=12).contains(&month) || day == 0 || hour > 23 || minute > 59 {
        return None;
    }
    let local = days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second;
    let utc = local - local_offset_for_date(year, month, day, offsets);
    u64::try_from(utc)
        .ok()
        .map(|secs| UNIX_EPOCH + Duration::from_secs(secs))
}

/// Windows FILETIME ticks (100 ns since 1601) to `SystemTime`.
fn filetime_ticks(ticks: u64) -> Option<SystemTime> {
    const UNIX_EPOCH_TICKS: u64 = 116_444_736_000_000_000;
    let since_unix = ticks.checked_sub(UNIX_EPOCH_TICKS)?;
    Some(UNIX_EPOCH + Duration::from_nanos(since_unix.saturating_mul(100)))
}

/// Decode a name stored without the zip UTF-8 flag. Windows tools write these
/// in the OEM code page, which is also how Explorer reads them.
fn decode_legacy_name(bytes: &[u8]) -> String {
    if bytes.is_ascii() {
        return String::from_utf8_lossy(bytes).into_owned();
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Globalization::{MultiByteToWideChar, CP_OEMCP};
        let length = i32::try_from(bytes.len()).unwrap_or(i32::MAX);
        // SAFETY: The input is the slice bytes, read for length bytes (length is clamped to i32::MAX, which never exceeds the slice). A null output with size 0 only asks for the required length.
        let needed = unsafe {
            MultiByteToWideChar(CP_OEMCP, 0, bytes.as_ptr(), length, std::ptr::null_mut(), 0)
        };
        if needed > 0 {
            let mut wide = vec![0u16; needed as usize];
            // SAFETY: wide has exactly needed u16 slots, the length the previous call returned for the same input, so the converter writes within it.
            let written = unsafe {
                MultiByteToWideChar(
                    CP_OEMCP,
                    0,
                    bytes.as_ptr(),
                    length,
                    wide.as_mut_ptr(),
                    needed,
                )
            };
            if written > 0 {
                return String::from_utf16_lossy(&wide[..written as usize]);
            }
        }
    }
    String::from_utf8_lossy(bytes).into_owned()
}

fn le16(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

fn le32(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

fn le64(bytes: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(bytes.get(at..at + 8)?.try_into().ok()?))
}

const NOT_A_ZIP: &str = "This file is not a valid zip archive or is damaged.";
/// Central directories larger than this are refused rather than read into memory.
const MAX_CENTRAL_DIRECTORY: u64 = 512 * 1_048_576;

/// Read the central directory with one sequential read. Parsing it directly
/// avoids touching every entry's local header, which made large archives slow.
fn read_central_directory(file: &mut File, length: u64) -> Result<(Vec<u8>, u64), ArchiveError> {
    use std::io::Seek;
    let tail_len = length.min(65_557 + 20);
    let tail_start = length - tail_len;
    let mut tail = vec![0; tail_len as usize];
    file.seek(io::SeekFrom::Start(tail_start))
        .map_err(|error| error.to_string())?;
    file.read_exact(&mut tail)
        .map_err(|error| error.to_string())?;
    let eocd = (0..tail.len().saturating_sub(21))
        .rev()
        .find(|&at| le32(&tail, at) == Some(0x0605_4b50))
        .ok_or(NOT_A_ZIP)?;
    let eocd_position = tail_start + eocd as u64;
    let mut size = u64::from(le32(&tail, eocd + 12).ok_or(NOT_A_ZIP)?);
    let mut offset = u64::from(le32(&tail, eocd + 16).ok_or(NOT_A_ZIP)?);
    let mut record_end = eocd_position;
    // ZIP64 archives keep the real size and offset in a second record.
    if (size == 0xffff_ffff || offset == 0xffff_ffff || le16(&tail, eocd + 10) == Some(0xffff))
        && eocd >= 20
        && le32(&tail, eocd - 20) == Some(0x0706_4b50)
    {
        let record_at = le64(&tail, eocd - 20 + 8).ok_or(NOT_A_ZIP)?;
        let mut record = [0u8; 56];
        file.seek(io::SeekFrom::Start(record_at))
            .map_err(|error| error.to_string())?;
        file.read_exact(&mut record)
            .map_err(|_| NOT_A_ZIP.to_string())?;
        if le32(&record, 0) != Some(0x0606_4b50) {
            return Err(NOT_A_ZIP.into());
        }
        size = le64(&record, 40).ok_or(NOT_A_ZIP)?;
        offset = le64(&record, 48).ok_or(NOT_A_ZIP)?;
        record_end = record_at;
    }
    if size > MAX_CENTRAL_DIRECTORY || size > record_end {
        return Err(NOT_A_ZIP.into());
    }
    // Self-extracting archives prepend data, shifting every recorded offset.
    let start = if offset.checked_add(size) == Some(record_end) {
        offset
    } else {
        record_end - size
    };
    let mut directory = vec![0; size as usize];
    file.seek(io::SeekFrom::Start(start))
        .map_err(|error| error.to_string())?;
    file.read_exact(&mut directory)
        .map_err(|_| NOT_A_ZIP.to_string())?;
    // Recorded entry offsets move by the same amount as the directory.
    Ok((directory, start - offset.min(start)))
}

impl ArchiveIndex {
    fn build(directory: &[u8], shift: u64) -> Result<Self, ArchiveError> {
        let mut index = Self::default();
        index.dirs.insert(String::new(), DirNode::default());
        let mut offsets = HashMap::new();
        let mut at = 0;
        while at + 46 <= directory.len() {
            if le32(directory, at) != Some(0x0201_4b50) {
                return Err(NOT_A_ZIP.into());
            }
            let field16 = |offset| le16(directory, at + offset).ok_or(NOT_A_ZIP);
            let field32 = |offset| le32(directory, at + offset).ok_or(NOT_A_ZIP);
            let flags = field16(8)?;
            let method = field16(10)?;
            let crc = field32(16)?;
            let mut local_header = u64::from(field32(42)?);
            let time = field16(12)?;
            let date = field16(14)?;
            let mut compressed = u64::from(field32(20)?);
            let mut size = u64::from(field32(24)?);
            let name_len = usize::from(field16(28)?);
            let extra_len = usize::from(field16(30)?);
            let comment_len = usize::from(field16(32)?);
            let name_at = at + 46;
            let extra_at = name_at + name_len;
            let next = extra_at + extra_len + comment_len;
            let raw_name = directory.get(name_at..extra_at).ok_or(NOT_A_ZIP)?;
            let extra = directory
                .get(extra_at..extra_at + extra_len)
                .ok_or(NOT_A_ZIP)?;
            let mut name = if flags & 0x0800 != 0 {
                String::from_utf8_lossy(raw_name).into_owned()
            } else {
                decode_legacy_name(raw_name)
            };
            let mut modified = None;
            let mut field = 0;
            while field + 4 <= extra.len() {
                let id = le16(extra, field).unwrap_or(0);
                let len = usize::from(le16(extra, field + 2).unwrap_or(0));
                let Some(data) = extra.get(field + 4..field + 4 + len) else {
                    break;
                };
                match id {
                    // ZIP64 sizes appear only for fields saturated above.
                    0x0001 => {
                        let mut cursor = 0;
                        if size == 0xffff_ffff {
                            size = le64(data, cursor).unwrap_or(size);
                            cursor += 8;
                        }
                        if compressed == 0xffff_ffff {
                            compressed = le64(data, cursor).unwrap_or(compressed);
                            cursor += 8;
                        }
                        if local_header == 0xffff_ffff {
                            local_header = le64(data, cursor).unwrap_or(local_header);
                        }
                    }
                    // NTFS times: reserved, then tag 1 holding the modified time.
                    0x000a => {
                        if le16(data, 4) == Some(1) {
                            modified = le64(data, 8)
                                .filter(|&ticks| ticks != 0)
                                .and_then(filetime_ticks);
                        }
                    }
                    // Extended timestamp: flags, then modified seconds.
                    0x5455 if modified.is_none() => {
                        if data.first().is_some_and(|flags| flags & 1 != 0) {
                            modified = le32(data, 1)
                                .map(|secs| UNIX_EPOCH + Duration::from_secs(u64::from(secs)));
                        }
                    }
                    // Info-ZIP Unicode path: a UTF-8 name for a legacy entry.
                    0x7075 if flags & 0x0800 == 0 && data.first() == Some(&1) && data.len() > 5 => {
                        if let Ok(unicode) = std::str::from_utf8(&data[5..]) {
                            name = unicode.to_string();
                        }
                    }
                    _ => {}
                }
                field += 4 + len;
            }
            at = next;
            let Some(parts) = safe_components(&name) else {
                index.skipped_unsafe += 1;
                continue;
            };
            let is_dir = name.ends_with('/') || name.ends_with('\\');
            index.compressed_bytes = index.compressed_bytes.saturating_add(compressed);
            let entry = IndexEntry {
                name: parts.last().cloned().unwrap_or_default(),
                key: parts.join("/").to_lowercase(),
                is_dir,
                size: if is_dir { 0 } else { size },
                modified: modified.or_else(|| dos_time(date, time, &mut offsets)),
                data: Some(DataLocation {
                    method,
                    flags,
                    crc,
                    compressed,
                    local_header: local_header.saturating_add(shift),
                }),
                encrypted: flags & 1 != 0,
            };
            index.insert(&parts, entry);
        }
        index.compute_totals();
        Ok(index)
    }

    /// Add an entry, creating any parent folders the archive omits. Parents
    /// are checked from the deepest up, so siblings share one lookup.
    fn insert(&mut self, parts: &[String], entry: IndexEntry) {
        let mut missing = 0;
        let mut key = entry.key.as_str();
        while let Some((parent, _)) = key.rsplit_once('/') {
            if self.by_key.contains_key(parent) {
                break;
            }
            missing += 1;
            key = parent;
        }
        for depth in parts.len() - missing..parts.len() {
            let implicit = IndexEntry {
                name: parts[depth - 1].clone(),
                key: parts[..depth].join("/").to_lowercase(),
                is_dir: true,
                size: 0,
                modified: None,
                data: None,
                encrypted: false,
            };
            self.add(implicit);
        }
        match self.by_key.get(&entry.key).copied() {
            // A folder first created implicitly gains the archive's own record.
            Some(existing) if self.entries[existing].data.is_none() && entry.is_dir => {
                let entry_key = entry.key.clone();
                self.entries[existing] = entry;
                if let Some(dir) = self.dirs.get_mut(&entry_key) {
                    dir.entry = Some(existing);
                }
            }
            // Duplicate names keep the first entry, like Explorer.
            Some(_) => {}
            None => self.add(entry),
        }
    }

    fn add(&mut self, entry: IndexEntry) {
        let id = self.entries.len();
        let parent = entry
            .key
            .rsplit_once('/')
            .map_or(String::new(), |(parent, _)| parent.to_string());
        if entry.is_dir {
            self.dirs.entry(entry.key.clone()).or_default().entry = Some(id);
        }
        self.by_key.insert(entry.key.clone(), id);
        self.dirs.entry(parent).or_default().children.push(id);
        self.entries.push(entry);
    }

    fn compute_totals(&mut self) {
        let mut keys: Vec<String> = self.dirs.keys().cloned().collect();
        keys.sort_by_key(|key| {
            std::cmp::Reverse(key.matches('/').count() + usize::from(!key.is_empty()))
        });
        for key in keys {
            let node = &self.dirs[&key];
            let (mut files, mut folders, mut bytes) = (0u64, 0u64, 0u64);
            for &child in &node.children {
                let entry = &self.entries[child];
                if entry.is_dir {
                    let (child_folders, child_files, child_bytes) = self
                        .dirs
                        .get(&entry.key)
                        .map_or((0, 0, 0), |child| (child.folders, child.files, child.bytes));
                    folders += 1 + child_folders;
                    files += child_files;
                    bytes = bytes.saturating_add(child_bytes);
                } else {
                    files += 1;
                    bytes = bytes.saturating_add(entry.size);
                }
            }
            if let Some(node) = self.dirs.get_mut(&key) {
                node.files = files;
                node.folders = folders;
                node.bytes = bytes;
            }
        }
    }

    fn lookup(&self, inner: &[String]) -> Option<&IndexEntry> {
        self.by_key
            .get(&inner.join("/").to_lowercase())
            .map(|&id| &self.entries[id])
    }

    fn dir(&self, inner: &[String]) -> Option<&DirNode> {
        self.dirs.get(&inner.join("/").to_lowercase())
    }

    fn summary(&self) -> ArchiveSummary {
        let root = &self.dirs[""];
        let mut top_level: Vec<(String, bool)> = root
            .children
            .iter()
            .map(|&id| (self.entries[id].name.clone(), self.entries[id].is_dir))
            .collect();
        top_level.sort_by(|a, b| {
            b.1.cmp(&a.1)
                .then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase()))
        });
        ArchiveSummary {
            files: root.files,
            folders: root.folders,
            bytes: root.bytes,
            compressed_bytes: self.compressed_bytes,
            skipped_unsafe: self.skipped_unsafe,
            encrypted: self
                .entries
                .iter()
                .filter(|entry| entry.encrypted && !entry.is_dir)
                .count() as u64,
            top_level,
        }
    }

    /// Every file below `inner` (or `inner` itself when it is a file), with
    /// its path relative to `inner`'s parent.
    fn files_below(&self, inner: &[String]) -> Vec<(usize, Vec<String>)> {
        let Some(entry) = self.lookup(inner) else {
            return Vec::new();
        };
        if !entry.is_dir {
            return vec![(self.by_key[&entry.key], vec![entry.name.clone()])];
        }
        let mut out = Vec::new();
        let mut stack = vec![(entry.key.clone(), vec![entry.name.clone()])];
        out.push((self.by_key[&entry.key], vec![entry.name.clone()]));
        while let Some((key, relative)) = stack.pop() {
            let Some(node) = self.dirs.get(&key) else {
                continue;
            };
            for &child in &node.children {
                let child_entry = &self.entries[child];
                let mut child_relative = relative.clone();
                child_relative.push(child_entry.name.clone());
                out.push((child, child_relative.clone()));
                if child_entry.is_dir {
                    stack.push((child_entry.key.clone(), child_relative));
                }
            }
        }
        out
    }
}

type Stamp = (u64, Option<SystemTime>);

fn file_stamp(path: &Path) -> io::Result<Stamp> {
    let metadata = std::fs::metadata(path)?;
    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "archive is not a file",
        ));
    }
    Ok((metadata.len(), metadata.modified().ok()))
}

struct OpenedArchive {
    path: PathBuf,
    stamp: Stamp,
    index: ArchiveIndex,
}

impl OpenedArchive {
    /// A reader over the archive's file. Entry locations are only trusted
    /// while the file still has the stamp the index was built from.
    fn reader(&self) -> Result<ArchiveReader, ArchiveError> {
        if file_stamp(&self.path).ok() != Some(self.stamp) {
            return Err(
                "The archive changed while it was being read. Refresh and try again.".into(),
            );
        }
        let file = File::open(&self.path).map_err(|error| error.to_string())?;
        Ok(ArchiveReader {
            file: BufReader::new(file),
        })
    }
}

/// Reads entry contents using the locations from Drift's own index.
struct ArchiveReader {
    file: BufReader<File>,
}

/// A reader that ends early once its consumer is done. The zip crate drains
/// the rest of a streamed entry when it is dropped; stopping here means a
/// 1 MB preview of a large file reads only what it needs.
struct Stoppable<'a, R> {
    inner: R,
    stopped: &'a std::cell::Cell<bool>,
}

impl<R: Read> Read for Stoppable<'_, R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.stopped.get() {
            Ok(0)
        } else {
            self.inner.read(buffer)
        }
    }
}

impl ArchiveReader {
    /// Decompress one entry into `consume`. The entry's local header gives
    /// where its data starts; a synthetic header carrying the central
    /// directory's method, sizes and CRC lets the zip crate decode every
    /// supported method, including entries written with data descriptors.
    fn read_entry<T>(
        &mut self,
        entry: &IndexEntry,
        consume: impl FnOnce(&mut dyn Read) -> io::Result<T>,
    ) -> Result<T, ArchiveError> {
        use std::io::Seek;
        let data = entry
            .data
            .ok_or_else(|| ArchiveError::failed(format!("{} has no data", entry.name)))?;
        if entry.encrypted {
            return Err(ArchiveError::failed(format!(
                "{} is encrypted. Password-protected archives are not supported yet.",
                entry.name
            )));
        }
        let damaged = |_| ArchiveError::failed(format!("{}: {NOT_A_ZIP}", entry.name));
        self.file
            .seek(io::SeekFrom::Start(data.local_header))
            .map_err(damaged)?;
        let mut local = [0u8; 30];
        self.file.read_exact(&mut local).map_err(damaged)?;
        if le32(&local, 0) != Some(0x0403_4b50) {
            return Err(ArchiveError::failed(format!("{}: {NOT_A_ZIP}", entry.name)));
        }
        let skip =
            u64::from(le16(&local, 26).unwrap_or(0)) + u64::from(le16(&local, 28).unwrap_or(0));
        self.file
            .seek(io::SeekFrom::Current(skip as i64))
            .map_err(damaged)?;

        let zip64 = data.compressed >= 0xffff_ffff || entry.size >= 0xffff_ffff;
        let mut header = Vec::with_capacity(51);
        header.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        header.extend_from_slice(&45u16.to_le_bytes());
        // No data descriptor or encryption: the sizes below are final.
        header.extend_from_slice(&(data.flags & !0x0009).to_le_bytes());
        header.extend_from_slice(&data.method.to_le_bytes());
        header.extend_from_slice(&[0; 4]);
        header.extend_from_slice(&data.crc.to_le_bytes());
        let small = |value: u64| if zip64 { 0xffff_ffff } else { value as u32 };
        header.extend_from_slice(&small(data.compressed).to_le_bytes());
        header.extend_from_slice(&small(entry.size).to_le_bytes());
        header.extend_from_slice(&1u16.to_le_bytes());
        header.extend_from_slice(&(if zip64 { 20u16 } else { 0 }).to_le_bytes());
        header.push(b'x');
        if zip64 {
            header.extend_from_slice(&1u16.to_le_bytes());
            header.extend_from_slice(&16u16.to_le_bytes());
            header.extend_from_slice(&entry.size.to_le_bytes());
            header.extend_from_slice(&data.compressed.to_le_bytes());
        }

        let stopped = std::cell::Cell::new(false);
        let mut stream = Stoppable {
            inner: io::Cursor::new(header).chain((&mut self.file).take(data.compressed)),
            stopped: &stopped,
        };
        let mut file = zip::read::read_zipfile_from_stream(&mut stream)
            .map_err(zip_error)?
            .ok_or_else(|| ArchiveError::failed(format!("{}: {NOT_A_ZIP}", entry.name)))?;
        let result = consume(&mut file)
            .map_err(|error| ArchiveError::failed(format!("{}: {error}", entry.name)));
        stopped.set(true);
        drop(file);
        result
    }
}

static CACHE: LazyLock<Mutex<Vec<Arc<OpenedArchive>>>> = LazyLock::new(Default::default);

fn zip_error(error: zip::result::ZipError) -> ArchiveError {
    match error {
        zip::result::ZipError::InvalidArchive(_) => {
            "This file is not a valid zip archive or is damaged.".into()
        }
        zip::result::ZipError::UnsupportedArchive(detail) => {
            format!("This archive uses an unsupported feature ({detail}).").into()
        }
        other => other.to_string().into(),
    }
}

fn open(path: &Path) -> Result<Arc<OpenedArchive>, ArchiveError> {
    let stamp = file_stamp(path).map_err(|error| error.to_string())?;
    let key = known_key(path);
    if let Ok(mut cache) = CACHE.lock() {
        if let Some(position) = cache
            .iter()
            .position(|cached| known_key(&cached.path) == key && cached.stamp == stamp)
        {
            let cached = cache.remove(position);
            cache.insert(0, Arc::clone(&cached));
            return Ok(cached);
        }
    }
    let mut file = File::open(path).map_err(|error| error.to_string())?;
    let (directory, shift) = read_central_directory(&mut file, stamp.0)?;
    drop(file);
    let index = ArchiveIndex::build(&directory, shift)?;
    let opened = Arc::new(OpenedArchive {
        path: path.to_path_buf(),
        stamp,
        index,
    });
    if let Ok(mut cache) = CACHE.lock() {
        cache.retain(|cached| known_key(&cached.path) != key);
        cache.insert(0, Arc::clone(&opened));
        cache.truncate(MAX_CACHED_ARCHIVES);
    }
    Ok(opened)
}

/// Root folder for files Drift extracts to open, preview, drag, or copy.
pub fn cache_root() -> PathBuf {
    std::env::temp_dir().join("Drift").join("archive-cache")
}

/// Remove extracted files left by earlier sessions. Files younger than a day
/// are kept, because another Drift window or an opened app may still use them.
pub fn cleanup_cache() {
    let Ok(entries) = std::fs::read_dir(cache_root()) else {
        return;
    };
    let cutoff = SystemTime::now()
        .checked_sub(Duration::from_secs(24 * 60 * 60))
        .unwrap_or(UNIX_EPOCH);
    for entry in entries.flatten() {
        let old = entry
            .metadata()
            .and_then(|metadata| metadata.modified())
            .is_ok_and(|modified| modified < cutoff);
        if old {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

fn stable_hash(parts: &[&str]) -> String {
    // FNV-1a: stable across runs, unlike `DefaultHasher`.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for part in parts {
        for byte in part.to_lowercase().bytes().chain(Some(0)) {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    }
    format!("{hash:016x}")
}

fn stamp_text(stamp: Stamp) -> String {
    let modified = stamp
        .1
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |duration| duration.as_nanos());
    format!("{}-{modified}", stamp.0)
}

/// Copy one entry's bytes into `target`, refusing output beyond the size
/// recorded in the central directory (a zip-bomb guard).
fn extract_entry(
    reader: &mut ArchiveReader,
    entry: &IndexEntry,
    target: &Path,
) -> Result<(), ArchiveError> {
    // Several workers can extract the same entry at once (listing, preview,
    // change detection), so each writes its own partial file.
    static NEXT_PARTIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let partial = target.with_file_name(format!(
        ".{}.{}-{}.drift-partial",
        entry.name,
        std::process::id(),
        NEXT_PARTIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let result = reader.read_entry(entry, |file| {
        let mut output = io::BufWriter::new(File::create(&partial)?);
        let copied = io::copy(&mut file.take(entry.size.saturating_add(1)), &mut output)?;
        if copied > entry.size {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "entry is larger than the archive says",
            ));
        }
        output.flush()?;
        Ok(())
    });
    let result = result.and_then(|()| {
        if let Some(modified) = entry.modified {
            if let Ok(handle) = File::options().write(true).open(&partial) {
                let _ = handle.set_modified(modified);
            }
        }
        match std::fs::rename(&partial, target) {
            Ok(()) => Ok(()),
            // Another worker finished the same extraction first.
            Err(_)
                if target.is_file()
                    && target
                        .parent()
                        .is_some_and(|parent| parent.starts_with(cache_root())) =>
            {
                let _ = std::fs::remove_file(&partial);
                Ok(())
            }
            Err(error) => Err(ArchiveError::failed(format!("{}: {error}", entry.name))),
        }
    });
    if result.is_err() {
        let _ = std::fs::remove_file(&partial);
    }
    result
}

/// Resolve nested archives so the remaining components address one archive
/// file on disk.
struct Resolved {
    archive: Arc<OpenedArchive>,
    inner: Vec<String>,
}

fn resolve(location: &ArchiveLocation) -> Result<Resolved, ArchiveError> {
    let mut archive = open(&location.archive)?;
    let mut rest = location.inner.clone();
    loop {
        let nested = (0..rest.len()).find_map(|depth| {
            let entry = archive.index.lookup(&rest[..=depth])?;
            (!entry.is_dir && is_archive_name(&entry.name)).then_some(depth)
        });
        let Some(depth) = nested else {
            return Ok(Resolved {
                archive,
                inner: rest,
            });
        };
        let path = materialize_in(&archive, &rest[..=depth])?;
        archive = open(&path)?;
        rest.drain(..=depth);
    }
}

/// Extract one file entry into the cache and return its path. Repeated calls
/// for an unchanged archive reuse the earlier extraction.
fn materialize_in(archive: &OpenedArchive, inner: &[String]) -> Result<PathBuf, ArchiveError> {
    let entry = archive
        .index
        .lookup(inner)
        .ok_or_else(|| "The item was not found in the archive".to_string())?
        .clone();
    if entry.is_dir {
        return Err("Folders inside archives cannot be opened this way".into());
    }
    let folder = cache_root().join(stable_hash(&[
        &archive.path.to_string_lossy(),
        &stamp_text(archive.stamp),
        &entry.key,
    ]));
    let target = folder.join(&entry.name);
    if target.is_file() {
        return Ok(target);
    }
    std::fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
    let mut reader = archive.reader()?;
    extract_entry(&mut reader, &entry, &target)?;
    Ok(target)
}

/// Extract the file at an archive path into Drift's cache, for opening with
/// another app, shell previews, or dragging out.
pub fn materialize(path: &Path) -> Result<PathBuf, ArchiveError> {
    let location = locate(path).ok_or_else(|| "Not inside an archive".to_string())?;
    if location.is_root() {
        return Ok(location.archive);
    }
    let resolved = resolve(&location)?;
    materialize_in(&resolved.archive, &resolved.inner)
}

fn rows_for(index: &ArchiveIndex, dir: &DirNode) -> Vec<FileEntry> {
    dir.children
        .iter()
        .map(|&id| {
            let entry = &index.entries[id];
            let mut row = crate::fs::entry_for_parts(
                &entry.name,
                entry.is_dir,
                entry.size,
                None,
                None,
                entry.modified,
                crate::cloud_sync::CloudFileStatus::default(),
            );
            if entry.is_dir {
                if let Some(node) = index.dirs.get(&entry.key) {
                    crate::fs::apply_folder_totals(&mut row, node.files, node.folders, node.bytes);
                }
            }
            row
        })
        .collect()
}

/// List a folder inside an archive. Called from `fs::read_directory_snapshot`.
pub fn read_directory(location: &ArchiveLocation) -> DirectoryReadResult {
    let failed = |error: ArchiveError| DirectoryReadResult {
        rows: Vec::new(),
        error: Some(error.message().to_string()),
    };
    let resolved = match resolve(location) {
        Ok(resolved) => resolved,
        Err(error) => return failed(error),
    };
    match resolved.archive.index.dir(&resolved.inner) {
        Some(dir) => DirectoryReadResult {
            rows: rows_for(&resolved.archive.index, dir),
            error: None,
        },
        None if resolved.archive.index.lookup(&resolved.inner).is_some() => {
            failed("This item is a file, not a folder".into())
        }
        None => failed("The folder was not found in the archive".into()),
    }
}

/// Whether an archive path names a folder (or the archive root).
pub fn folder_exists(path: &Path) -> bool {
    locate(path)
        .and_then(|location| resolve(&location).ok())
        .is_some_and(|resolved| resolved.archive.index.dir(&resolved.inner).is_some())
}

/// Uncompressed size of a file inside an archive.
pub fn member_size(path: &Path) -> Option<u64> {
    let resolved = resolve(&locate(path)?).ok()?;
    resolved
        .archive
        .index
        .lookup(&resolved.inner)
        .filter(|entry| !entry.is_dir)
        .map(|entry| entry.size)
}

/// Read up to `max_bytes` of a file inside an archive. Returns the bytes and
/// whether the file was longer.
pub fn read_bytes(path: &Path, max_bytes: usize) -> Result<(Vec<u8>, bool), ArchiveError> {
    let location = locate(path).ok_or_else(|| "Not inside an archive".to_string())?;
    let resolved = resolve(&location)?;
    let entry = resolved
        .archive
        .index
        .lookup(&resolved.inner)
        .ok_or_else(|| "The item was not found in the archive".to_string())?
        .clone();
    if entry.is_dir {
        return Err("This item is a folder".into());
    }
    let mut reader = resolved.archive.reader()?;
    let bytes = reader.read_entry(&entry, |file| {
        let mut bytes = Vec::with_capacity((entry.size as usize).min(max_bytes));
        file.take(max_bytes as u64).read_to_end(&mut bytes)?;
        Ok(bytes)
    })?;
    Ok((bytes, entry.size > max_bytes as u64))
}

/// Contents summary for an archive file.
pub fn summary(path: &Path) -> Result<ArchiveSummary, ArchiveError> {
    let location = locate(path).ok_or_else(|| "Not an archive".to_string())?;
    let resolved = resolve(&location)?;
    match resolved.archive.index.lookup(&resolved.inner) {
        None if resolved.inner.is_empty() => Ok(resolved.archive.index.summary()),
        Some(entry) if !entry.is_dir && is_archive_name(&entry.name) => {
            let path = materialize_in(&resolved.archive, &resolved.inner)?;
            Ok(open(&path)?.index.summary())
        }
        _ => Err("Not an archive".into()),
    }
}

/// The folder "Extract to folder" creates for an archive: its single top-level
/// folder when it has exactly one, otherwise a folder named after the archive.
pub fn extract_folder_name(path: &Path) -> String {
    let stem = path
        .file_stem()
        .map_or_else(String::new, |stem| stem.to_string_lossy().into_owned());
    match summary(path) {
        Ok(summary) if summary.top_level.len() == 1 && summary.top_level[0].1 => {
            summary.top_level[0].0.clone()
        }
        _ => stem,
    }
}

/// The items at an archive's root as archive paths, with whether each is a folder.
pub fn top_level_members(path: &Path) -> Result<Vec<(PathBuf, bool)>, ArchiveError> {
    Ok(summary(path)?
        .top_level
        .into_iter()
        .map(|(name, is_folder)| (path.join(name), is_folder))
        .collect())
}

/// Size and timestamp of an archive's file on disk, used as its change stamp.
pub fn archive_stamp(location: &ArchiveLocation) -> io::Result<(u64, Option<SystemTime>)> {
    file_stamp(&location.archive)
}

/// The outcome of extracting archive items to a real folder.
#[derive(Debug, Default)]
pub struct ExtractReport {
    /// Each source path with the top-level path it produced.
    pub completed: Vec<(PathBuf, PathBuf)>,
    pub failures: Vec<ArchiveError>,
    pub cancelled: bool,
}

/// Extract archive items (files or folders) into `destination`, keeping each
/// item's name. Existing targets are never replaced: `name_for` chooses the
/// top-level name for each source.
pub fn extract_items(
    sources: &[PathBuf],
    destination: &Path,
    mut name_for: impl FnMut(&Path, &str, bool) -> String,
    cancelled: &dyn Fn() -> bool,
) -> ExtractReport {
    let mut report = ExtractReport::default();
    for source in sources {
        if cancelled() {
            report.cancelled = true;
            break;
        }
        let resolved = match locate(source)
            .ok_or_else(|| {
                ArchiveError::failed(format!("{} is not inside an archive", source.display()))
            })
            .and_then(|location| {
                if location.is_root() {
                    // Extracting the whole archive: its root's children go into
                    // a folder named after the archive.
                    let resolved = resolve(&location)?;
                    Ok((resolved, true))
                } else {
                    resolve(&location).map(|resolved| (resolved, false))
                }
            }) {
            Ok(resolved) => resolved,
            Err(error) => {
                report.failures.push(error);
                continue;
            }
        };
        let (resolved, whole_archive) = resolved;
        let index = &resolved.archive.index;
        let (top_name, is_dir, files) = if whole_archive || resolved.inner.is_empty() {
            let name = source.file_stem().map_or_else(
                || "Archive".to_string(),
                |stem| stem.to_string_lossy().into_owned(),
            );
            let root = &index.dirs[""];
            let mut files = Vec::new();
            for &child in &root.children {
                let child_entry = &index.entries[child];
                files.extend(index.files_below(std::slice::from_ref(&child_entry.name)));
            }
            (name, true, files)
        } else {
            let Some(entry) = index.lookup(&resolved.inner) else {
                report
                    .failures
                    .push(format!("{} was not found in the archive", source.display()).into());
                continue;
            };
            let files = index.files_below(&resolved.inner);
            // Strip the item's own name; it is replaced by the chosen top name.
            let files = files
                .into_iter()
                .map(|(id, relative)| (id, relative[1..].to_vec()))
                .collect();
            (entry.name.clone(), entry.is_dir, files)
        };
        let top = destination.join(name_for(destination, &top_name, is_dir));
        let mut reader = match resolved.archive.reader() {
            Ok(reader) => reader,
            Err(error) => {
                report.failures.push(error);
                continue;
            }
        };
        let mut failed = false;
        if is_dir {
            if let Err(error) = std::fs::create_dir(&top) {
                report
                    .failures
                    .push(ArchiveError::failed(format!("{}: {error}", top.display())));
                continue;
            }
        }
        for (id, relative) in files {
            if cancelled() {
                report.cancelled = true;
                break;
            }
            let entry = &index.entries[id];
            let target = if is_dir {
                relative
                    .iter()
                    .fold(top.clone(), |path, part| path.join(part))
            } else {
                top.clone()
            };
            let result = if entry.is_dir {
                std::fs::create_dir_all(&target)
                    .map_err(|error| ArchiveError::failed(format!("{}: {error}", target.display())))
            } else {
                if let Some(parent) = target.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                extract_entry(&mut reader, entry, &target)
            };
            if let Err(error) = result {
                report.failures.push(error);
                failed = true;
            }
        }
        if !failed || top.exists() {
            report.completed.push((source.clone(), top));
        }
        if report.cancelled {
            break;
        }
    }
    report
}

/// Extract archive items into a fresh staging folder in Drift's cache and
/// return the staged top-level paths in source order.
pub fn stage(sources: &[PathBuf]) -> Result<(PathBuf, Vec<(PathBuf, PathBuf)>), ArchiveError> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    let folder = cache_root().join(format!("stage-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
    let mut used = std::collections::HashSet::new();
    let report = extract_items(
        sources,
        &folder,
        |_, name, _| {
            // Two sources with one name cannot share a staging folder level.
            let mut candidate = name.to_string();
            let mut counter = 2;
            while !used.insert(candidate.to_lowercase()) {
                candidate = format!("{name} ({counter})");
                counter += 1;
            }
            candidate
        },
        &|| false,
    );
    if let Some(error) = report.failures.first() {
        let _ = std::fs::remove_dir_all(&folder);
        return Err(error.clone());
    }
    Ok((folder, report.completed))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn write_zip(path: &Path, entries: &[(&str, &[u8])]) {
        let file = File::create(path).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        for (name, data) in entries {
            if name.ends_with('/') {
                writer
                    .add_directory(*name, zip::write::SimpleFileOptions::default())
                    .unwrap();
            } else {
                writer
                    .start_file(*name, zip::write::SimpleFileOptions::default())
                    .unwrap();
                writer.write_all(data).unwrap();
            }
        }
        writer.finish().unwrap();
    }

    fn fixture(tag: &str) -> crate::test_support::TestPath {
        let dir = crate::test_support::TestPath::new(
            std::env::temp_dir().join(format!("drift-archive-{}-{tag}", std::process::id())),
        );
        std::fs::create_dir_all(&dir).unwrap();
        dir.into_long_path()
    }

    fn names(rows: &[FileEntry]) -> Vec<String> {
        let mut names: Vec<String> = rows.iter().map(|row| row.view.name.to_string()).collect();
        names.sort();
        names
    }

    #[test]
    fn locate_finds_the_archive_file_and_inner_components() {
        let dir = fixture("locate");
        let archive = dir.join("pack.zip");
        write_zip(&archive, &[("a.txt", b"a")]);
        std::fs::create_dir_all(dir.join("folder.zip").join("x")).unwrap();

        let located = locate(&archive.join("bin").join("tools")).unwrap();
        assert_eq!(located.archive, archive);
        assert_eq!(located.inner, vec!["bin".to_string(), "tools".to_string()]);
        assert!(locate(&archive).unwrap().is_root());
        assert!(is_member(&archive.join("a.txt")));
        assert!(!is_member(&archive));
        // A real folder named like an archive is an ordinary folder.
        assert!(locate(&dir.join("folder.zip").join("x")).is_none());
        assert!(locate(&dir.join("plain.txt")).is_none());
    }

    #[test]
    fn index_synthesizes_implicit_folders_and_recursive_totals() {
        let dir = fixture("index");
        let archive = dir.join("pack.zip");
        write_zip(
            &archive,
            &[
                ("readme.txt", b"hello"),
                ("bin/tools/run.exe", b"12345678"),
                ("bin/lib.dll", b"123"),
                ("empty/", b""),
            ],
        );
        let root = read_directory(&locate(&archive).unwrap());
        assert_eq!(root.error, None);
        assert_eq!(names(&root.rows), vec!["bin", "empty", "readme.txt"]);
        let bin = root
            .rows
            .iter()
            .find(|row| row.view.name.as_ref() == "bin")
            .unwrap();
        assert!(bin.is_folder);
        let totals = bin.folder_totals.as_ref().unwrap();
        assert_eq!((totals.files, totals.folders, totals.bytes), (2, 1, 11));

        let tools = read_directory(&locate(&archive.join("BIN").join("tools")).unwrap());
        assert_eq!(names(&tools.rows), vec!["run.exe"]);
        assert_eq!(tools.rows[0].size_bytes, Some(8));

        let missing = read_directory(&locate(&archive.join("nope")).unwrap());
        assert!(missing.error.is_some());
        let file = read_directory(&locate(&archive.join("readme.txt")).unwrap());
        assert!(file.error.is_some());
    }

    #[test]
    fn unsafe_entry_names_are_skipped() {
        let dir = fixture("unsafe");
        let archive = dir.join("evil.zip");
        write_zip(
            &archive,
            &[
                ("../escape.txt", b"x"),
                ("ok/../../escape2.txt", b"x"),
                ("C:/abs.txt", b"x"),
                ("con.txt", b"x"),
                ("fine.txt", b"x"),
            ],
        );
        let rows = read_directory(&locate(&archive).unwrap());
        assert_eq!(names(&rows.rows), vec!["fine.txt"]);
        assert_eq!(summary(&archive).unwrap().skipped_unsafe, 4);
    }

    #[test]
    fn reads_entry_bytes_with_a_cap() {
        let dir = fixture("bytes");
        let archive = dir.join("pack.zip");
        write_zip(&archive, &[("docs/notes.txt", b"0123456789")]);
        let path = archive.join("docs").join("notes.txt");
        assert_eq!(
            read_bytes(&path, 100).unwrap(),
            (b"0123456789".to_vec(), false)
        );
        assert_eq!(read_bytes(&path, 4).unwrap(), (b"0123".to_vec(), true));
        assert!(read_bytes(&archive.join("docs"), 4).is_err());
    }

    #[test]
    fn file_operations_copy_out_of_archives_and_never_write_into_them() {
        let dir = fixture("operations");
        let archive = dir.join("pack.zip");
        write_zip(&archive, &[("bin/a.txt", b"a"), ("top.txt", b"top")]);
        let before = std::fs::read(&archive).unwrap();
        let out = dir.join("out");
        std::fs::create_dir(&out).unwrap();

        // A move out of an archive copies; the archive keeps its items.
        let report = crate::fs::transfer_paths(
            &[archive.join("bin"), archive.join("top.txt")],
            &out,
            crate::fs::TransferMode::Move,
        );
        assert!(report.failures.is_empty(), "{:?}", report.failures);
        assert_eq!(report.completed, 2);
        assert_eq!(std::fs::read(out.join("bin").join("a.txt")).unwrap(), b"a");
        assert_eq!(std::fs::read(out.join("top.txt")).unwrap(), b"top");
        assert!(report
            .completed_items
            .iter()
            .any(|(source, _)| source == &archive.join("top.txt")));

        // A second copy gets Drift's usual non-replacing name.
        let again = crate::fs::transfer_paths(
            &[archive.join("top.txt")],
            &out,
            crate::fs::TransferMode::Copy,
        );
        assert!(again.failures.is_empty(), "{:?}", again.failures);
        assert!(out.join("top - Copy.txt").is_file());

        let plain = dir.join("plain.txt");
        std::fs::write(&plain, "plain").unwrap();
        for report in [
            crate::fs::transfer_paths(
                std::slice::from_ref(&plain),
                &archive,
                crate::fs::TransferMode::Copy,
            ),
            crate::fs::transfer_paths(
                std::slice::from_ref(&plain),
                &archive.join("bin"),
                crate::fs::TransferMode::Move,
            ),
            crate::fs::delete_to_recycle_bin(&[archive.join("top.txt")]),
            crate::fs::permanently_delete_counted(&[archive.join("bin")], None),
            crate::fs::duplicate_paths(&[archive.join("top.txt")]),
        ] {
            assert_eq!(report.completed, 0);
            assert!(!report.failures.is_empty());
        }
        assert!(
            crate::fs::rename_no_replace(&archive.join("top.txt"), &archive.join("x.txt")).is_err()
        );
        assert!(plain.is_file());
        assert_eq!(std::fs::read(&archive).unwrap(), before);
    }

    #[test]
    fn extract_archives_beside_themselves() {
        let dir = fixture("extract-commands");
        let release = dir.join("release.zip");
        write_zip(&release, &[("bin/a.txt", b"a"), ("readme.txt", b"r")]);
        let single = dir.join("single.zip");
        write_zip(&single, &[("project-1.0/src/main.rs", b"fn main() {}")]);

        let report = crate::fs::extract_archives(&[release.clone(), single.clone()], true);
        assert!(report.failures.is_empty(), "{:?}", report.failures);
        assert_eq!(
            std::fs::read(dir.join("release").join("bin").join("a.txt")).unwrap(),
            b"a"
        );
        // A lone top-level folder is extracted as it is, not wrapped again.
        assert!(dir
            .join("project-1.0")
            .join("src")
            .join("main.rs")
            .is_file());
        assert!(!dir.join("single").exists());
        assert_eq!(extract_folder_name(&single), "project-1.0");
        assert_eq!(extract_folder_name(&release), "release");

        // Extracting again never replaces what is there.
        let again = crate::fs::extract_archives(std::slice::from_ref(&release), true);
        assert!(again.failures.is_empty(), "{:?}", again.failures);
        assert!(dir.join("release - Copy").is_dir());

        let here = dir.join("here");
        std::fs::create_dir(&here).unwrap();
        let nested = here.join("release.zip");
        std::fs::copy(&release, &nested).unwrap();
        let report = crate::fs::extract_archives(std::slice::from_ref(&nested), false);
        assert!(report.failures.is_empty(), "{:?}", report.failures);
        assert!(here.join("bin").join("a.txt").is_file());
        assert!(here.join("readme.txt").is_file());
    }

    #[test]
    fn concurrent_reads_of_a_nested_archive_all_succeed() {
        let dir = fixture("concurrent");
        let inner = dir.join("inner.zip");
        write_zip(&inner, &[("deep/file.txt", b"nested")]);
        let inner_bytes = std::fs::read(&inner).unwrap();
        // A unique outer name gives this run a cold extraction cache entry.
        let outer = dir.join(format!(
            "outer-{}.zip",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        write_zip(&outer, &[("pkg/inner.zip", &inner_bytes)]);
        let nested = outer.join("pkg").join("inner.zip");
        let barrier = Arc::new(std::sync::Barrier::new(8));
        let workers: Vec<_> = (0..8)
            .map(|_| {
                let nested = nested.clone();
                let barrier = Arc::clone(&barrier);
                std::thread::spawn(move || {
                    barrier.wait();
                    read_directory(&locate(&nested).unwrap()).error
                })
            })
            .collect();
        for worker in workers {
            assert_eq!(worker.join().unwrap(), None);
        }
    }

    #[test]
    fn reads_streamed_entries_and_other_compression_methods() {
        let dir = fixture("methods");
        let archive = dir.join("streamed.zip");
        // A non-seekable writer stores sizes in data descriptors after each
        // entry, so the local headers carry no sizes or CRC.
        let mut writer = zip::ZipWriter::new_stream(File::create(&archive).unwrap());
        let text = "streamed entry text\n".repeat(200);
        for (name, method) in [
            ("deflated.txt", zip::CompressionMethod::Deflated),
            ("bzip2.txt", zip::CompressionMethod::Bzip2),
            ("zstd.txt", zip::CompressionMethod::Zstd),
            ("stored.txt", zip::CompressionMethod::Stored),
        ] {
            writer
                .start_file(
                    name,
                    zip::write::SimpleFileOptions::default().compression_method(method),
                )
                .unwrap();
            writer.write_all(text.as_bytes()).unwrap();
        }
        writer.finish().unwrap();
        for name in ["deflated.txt", "bzip2.txt", "zstd.txt", "stored.txt"] {
            let (bytes, truncated) = read_bytes(&archive.join(name), 1 << 20).unwrap();
            assert_eq!(bytes, text.as_bytes(), "{name}");
            assert!(!truncated);
        }
        let (prefix, truncated) = read_bytes(&archive.join("zstd.txt"), 10).unwrap();
        assert_eq!(prefix, &text.as_bytes()[..10]);
        assert!(truncated);
    }

    #[test]
    fn nested_archives_resolve_through_the_cache() {
        let dir = fixture("nested");
        let inner = dir.join("inner.zip");
        write_zip(&inner, &[("deep/file.txt", b"nested")]);
        let inner_bytes = std::fs::read(&inner).unwrap();
        let outer = dir.join("outer.zip");
        write_zip(&outer, &[("pkg/inner.zip", &inner_bytes)]);

        let listing = read_directory(&locate(&outer.join("pkg").join("inner.zip")).unwrap());
        assert_eq!(names(&listing.rows), vec!["deep"]);
        let path = outer
            .join("pkg")
            .join("inner.zip")
            .join("deep")
            .join("file.txt");
        assert_eq!(read_bytes(&path, 100).unwrap().0, b"nested");
    }

    #[test]
    fn changed_archives_are_indexed_again() {
        let dir = fixture("changed");
        let archive = dir.join("pack.zip");
        write_zip(&archive, &[("one.txt", b"1")]);
        assert_eq!(
            names(&read_directory(&locate(&archive).unwrap()).rows),
            vec!["one.txt"]
        );
        std::thread::sleep(Duration::from_millis(20));
        write_zip(&archive, &[("one.txt", b"1"), ("two.txt", b"22")]);
        assert_eq!(
            names(&read_directory(&locate(&archive).unwrap()).rows),
            vec!["one.txt", "two.txt"]
        );
    }

    #[test]
    fn extracts_files_folders_and_whole_archives() {
        let dir = fixture("extract");
        let archive = dir.join("pack.zip");
        write_zip(
            &archive,
            &[
                ("top.txt", b"top"),
                ("bin/a.txt", b"a"),
                ("bin/sub/b.txt", b"bb"),
                ("bin/empty/", b""),
            ],
        );
        let out = dir.join("out");
        std::fs::create_dir(&out).unwrap();
        let report = extract_items(
            &[archive.join("top.txt"), archive.join("bin")],
            &out,
            |_, name, _| name.to_string(),
            &|| false,
        );
        assert!(report.failures.is_empty(), "{:?}", report.failures);
        assert_eq!(std::fs::read(out.join("top.txt")).unwrap(), b"top");
        assert_eq!(
            std::fs::read(out.join("bin").join("sub").join("b.txt")).unwrap(),
            b"bb"
        );
        assert!(out.join("bin").join("empty").is_dir());

        let whole = dir.join("whole");
        std::fs::create_dir(&whole).unwrap();
        let report = extract_items(
            std::slice::from_ref(&archive),
            &whole,
            |_, name, _| name.to_string(),
            &|| false,
        );
        assert!(report.failures.is_empty(), "{:?}", report.failures);
        assert_eq!(report.completed[0].1, whole.join("pack"));
        assert_eq!(
            std::fs::read(whole.join("pack").join("bin").join("a.txt")).unwrap(),
            b"a"
        );
    }

    #[test]
    fn materialize_reuses_one_extraction_per_archive_version() {
        let dir = fixture("materialize");
        let archive = dir.join("pack.zip");
        write_zip(&archive, &[("img/photo.txt", b"pixels")]);
        let first = materialize(&archive.join("img").join("photo.txt")).unwrap();
        assert_eq!(std::fs::read(&first).unwrap(), b"pixels");
        assert_eq!(first.file_name().unwrap(), "photo.txt");
        let second = materialize(&archive.join("img").join("photo.txt")).unwrap();
        assert_eq!(first, second);
    }

    #[test]
    fn refuses_mutations_inside_archives_but_not_on_the_archive_file() {
        let dir = fixture("refuse");
        let archive = dir.join("pack.zip");
        write_zip(&archive, &[("a.txt", b"a")]);
        assert!(refuse_mutation(&[archive.join("a.txt")], &[]).is_some());
        assert!(refuse_mutation(&[], &[&archive]).is_some());
        assert!(refuse_mutation(std::slice::from_ref(&archive), &[&dir]).is_none());
    }
}

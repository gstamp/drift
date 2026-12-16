//! Directory listing backend: the [`FsBackend`] trait, the real and mock backends'
//! listing reads, and metadata-to-row mapping.

use super::*;
use crate::EntryView;

#[derive(Clone)]
pub struct DirectoryReadResult {
    pub rows: Vec<FileEntry>,
    pub error: Option<String>,
}

/// One completed asynchronous directory read, ready for the UI dataset cache.
pub struct DirectoryReadUpdate {
    pub path: PathBuf,
    pub rows: Vec<FileEntry>,
}

/// What a folder read includes. Every read carries its own options, so the
/// backend keeps no show-hidden setting that could drift from the app's.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ListingOptions {
    /// Include hidden entries.
    pub show_hidden: bool,
    /// Include Windows system entries.
    pub show_system_files: bool,
}

/// One folder read behind the backend trait.
pub trait ListingPort {
    /// List `path`. See `read_dir_error` to distinguish an error from an empty folder.
    fn read_dir(&mut self, path: &Path, options: ListingOptions) -> Vec<FileEntry>;

    /// Describe the most recent folder read failure, if any.
    fn read_dir_error(&self, _path: &Path) -> Option<String> {
        None
    }

    /// Return an already cached listing without starting a synchronous scan.
    /// A listing cached under other options is not returned.
    fn cached_directory(&self, _path: &Path, _options: ListingOptions) -> Option<Vec<FileEntry>> {
        None
    }

    /// Install a background read in the backend cache and return display-ready rows.
    fn install_directory_read(
        &mut self,
        _path: &Path,
        result: DirectoryReadResult,
    ) -> Vec<FileEntry> {
        result.rows
    }

    /// Schedule a folder read without blocking the UI. Returns true when the
    /// read is queued or already pending.
    fn request_directory_read(&mut self, _path: &Path, _options: ListingOptions) -> bool {
        false
    }

    /// Schedule a lower-priority read used to fill expanded background views.
    fn request_background_directory_read(&mut self, path: &Path, options: ListingOptions) -> bool {
        self.request_directory_read(path, options)
    }

    /// Drain completed asynchronous directory reads.
    fn poll_directory_reads(&mut self) -> Vec<DirectoryReadUpdate> {
        Vec::new()
    }

    /// Whether an asynchronous read for `path` is still pending.
    fn directory_read_pending(&self, _path: &Path) -> bool {
        false
    }

    /// Cancel a pending asynchronous read when a newer explicit refresh wins.
    fn cancel_directory_read(&mut self, _path: &Path) {}
}

pub trait InvalidationPort {
    /// Drop the cached listings and recursive counts that a change affects.
    /// `NoChange` drops nothing; `Unknown` drops everything, for changes on disk
    /// that no operation described. Known changes drop only the listed folders
    /// and the subtrees under the listed roots, so one batch does one reset.
    fn invalidate(&mut self, impact: &crate::operation_impact::MutationImpact);
}

pub trait FolderSizePort {
    /// Ask the bounded background workers for recursive stats of each named subfolder.
    fn request_sizes(&mut self, dir: &Path, names: Vec<String>);

    /// Whether recursive folder sizes are calculated for network locations.
    fn set_calculate_network_folder_sizes(&mut self, _enabled: bool) {}

    /// Whether recursive folder sizes are calculated on local SSDs and HDDs.
    fn set_calculate_local_folder_sizes(&mut self, _ssd_enabled: bool, _hdd_enabled: bool) {}

    /// Drain finished size updates.
    fn poll_sizes(&mut self) -> Vec<SizeUpdate>;

    /// Whether a size for `path` is still being calculated: its own scan, or
    /// an ancestor's scan that will reach it, has not finished.
    fn size_pending(&self, _path: &Path) -> bool {
        false
    }

    /// Whether any scan started or finished since the last call, so rows
    /// marked as calculating should be redrawn.
    fn take_size_pending_changed(&mut self) -> bool {
        false
    }
}

/// A folder backend is the three ports together. Each port is a supertrait so
/// callers can keep one `dyn FsBackend`, or take only the port they use.
pub trait FsBackend: ListingPort + InvalidationPort + FolderSizePort {}

impl<T: ListingPort + InvalidationPort + FolderSizePort + ?Sized> FsBackend for T {}

/// Return the volume serial and file index Windows assigns to a filesystem object.
/// The ID remains stable when a file or directory is renamed within its volume.
#[cfg(windows)]
pub fn file_identity(path: &Path) -> Option<(u32, u64)> {
    use std::path::{Component, Prefix};
    use windows_sys::Win32::{
        Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
        Storage::FileSystem::{
            CreateFileW, GetDriveTypeW, GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
            FILE_FLAG_BACKUP_SEMANTICS, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ,
            FILE_SHARE_WRITE, OPEN_EXISTING,
        },
        System::WindowsProgramming::DRIVE_FIXED,
    };

    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return None;
    };
    let drive = match prefix.kind() {
        Prefix::Disk(drive) | Prefix::VerbatimDisk(drive) => drive,
        _ => return None,
    };
    let root = [drive as u16, b':' as u16, b'\\' as u16, 0];
    // SAFETY: root is a NUL-terminated drive path that lives for the call. GetDriveTypeW only reads it.
    if unsafe { GetDriveTypeW(root.as_ptr()) } != DRIVE_FIXED {
        return None;
    }

    let path = windows_api_path(path).ok()?;
    // SAFETY: path is NUL-terminated (windows_api_path), and the call takes no ownership of it.
    let handle = unsafe {
        CreateFileW(
            path.as_ptr(),
            FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return None;
    }

    let mut information = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: handle is valid: the INVALID_HANDLE_VALUE check above returned early otherwise. information is a live out-parameter.
    let succeeded = unsafe { GetFileInformationByHandle(handle, &mut information) } != 0;
    // SAFETY: handle is the one opened above and is closed exactly once.
    unsafe {
        CloseHandle(handle);
    }
    let file_index =
        (u64::from(information.nFileIndexHigh) << 32) | u64::from(information.nFileIndexLow);
    (succeeded && file_index != 0).then_some((information.dwVolumeSerialNumber, file_index))
}

#[cfg(not(windows))]
pub fn file_identity(_path: &Path) -> Option<(u32, u64)> {
    None
}

/// In-memory backend for tests.
#[cfg(test)]
#[derive(Default)]
pub struct MockBackend {
    rows: HashMap<PathBuf, Vec<FileEntry>>,
}

#[cfg(test)]
impl MockBackend {
    pub fn seeded(path: &Path, rows: Vec<FileEntry>) -> Self {
        let mut rows_map = HashMap::new();
        rows_map.insert(path.to_path_buf(), rows);
        Self { rows: rows_map }
    }

    pub fn with_directory(mut self, path: &Path, rows: Vec<FileEntry>) -> Self {
        self.rows.insert(path.to_path_buf(), rows);
        self
    }
}

#[cfg(test)]
impl ListingPort for MockBackend {
    fn read_dir(&mut self, path: &Path, _options: ListingOptions) -> Vec<FileEntry> {
        self.rows.get(path).cloned().unwrap_or_default()
    }

    fn cached_directory(&self, path: &Path, _options: ListingOptions) -> Option<Vec<FileEntry>> {
        self.rows.get(path).cloned()
    }
}

#[cfg(test)]
impl InvalidationPort for MockBackend {
    fn invalidate(&mut self, _impact: &crate::operation_impact::MutationImpact) {}
}

#[cfg(test)]
impl FolderSizePort for MockBackend {
    fn request_sizes(&mut self, _dir: &Path, _names: Vec<String>) {}

    fn poll_sizes(&mut self) -> Vec<SizeUpdate> {
        Vec::new()
    }
}

pub(crate) fn entry_for_parts(
    name: &str,
    is_dir: bool,
    size: u64,
    created: Option<std::time::SystemTime>,
    accessed: Option<std::time::SystemTime>,
    modified: Option<std::time::SystemTime>,
    cloud_status: crate::cloud_sync::CloudFileStatus,
) -> FileEntry {
    let created_secs = created
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|duration| duration.as_secs());
    let accessed_secs = accessed
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|duration| duration.as_secs());
    let created = created.map_or_else(|| "--".into(), |time| format_modified(time).0);
    let modified_time = modified;
    let (modified, mord) = modified_time.map_or_else(|| ("--".into(), 0), format_modified);
    let accessed = accessed.map_or_else(|| "--".into(), |time| format_modified(time).0);
    if is_dir {
        FileEntry {
            view: EntryView {
                name: name.into(),
                kind: "File folder".into(),
                created: created.into(),
                modified: modified.into(),
                accessed: accessed.into(),
                deleted: "--".into(),
                original_location: "--".into(),
                folders: "--".into(),
                files: "--".into(),
                filesystem: "--".into(),
                free_space: "--".into(),
                size: "--".into(),
                volume_usage: "--".into(),
                folder_usage: "--".into(),
            },
            path: None,
            portable_target: None,
            created_secs,
            accessed_secs,
            deleted_secs: None,
            mord,
            modified_time,
            size_bytes: None,
            size_mb: -1.0,
            folder_totals: None,
            volume_bytes: None,
            is_folder: true,
            cloud_status,
        }
    } else {
        let (size_text, mb) = format_size(size);
        let kind = kind_for(name);
        FileEntry {
            view: EntryView {
                name: name.into(),
                kind: kind.into(),
                created: created.into(),
                modified: modified.into(),
                accessed: accessed.into(),
                deleted: "--".into(),
                original_location: "--".into(),
                folders: "--".into(),
                files: "--".into(),
                filesystem: "--".into(),
                free_space: "--".into(),
                size: size_text.into(),
                volume_usage: "--".into(),
                folder_usage: "--".into(),
            },
            path: None,
            portable_target: None,
            created_secs,
            accessed_secs,
            deleted_secs: None,
            mord,
            modified_time,
            size_bytes: Some(size),
            size_mb: mb,
            folder_totals: None,
            volume_bytes: None,
            is_folder: false,
            cloud_status,
        }
    }
}

/// Human kind label for a file name.
pub(super) fn kind_for(name: &str) -> String {
    match name
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_lowercase()
        .as_str()
    {
        "txt" | "log" | "md" => "Text Document".to_string(),
        "json" => "JSON File".to_string(),
        "dll" => "Application extension".to_string(),
        "exe" => "Application".to_string(),
        "jpg" | "jpeg" => "JPG File".to_string(),
        "png" => "PNG File".to_string(),
        "pdf" => "PDF Document".to_string(),
        "msi" => "Windows Installer Package".to_string(),
        "cab" => "Cabinet File".to_string(),
        "zip" => "Compressed Folder".to_string(),
        "rs" => "Rust File".to_string(),
        "toml" => "TOML File".to_string(),
        "" => "File".to_string(),
        ext => format!("{} File", ext.to_uppercase()),
    }
}

/// Read a folder outside the UI thread while preserving per-entry read errors.
pub fn read_directory_snapshot(
    path: &Path,
    show_hidden: bool,
    show_system_files: bool,
) -> DirectoryReadResult {
    if let Some(server) = unc_server_path(path) {
        return read_server_shares(&server, show_hidden);
    }
    if let Some(location) = crate::archives::locate(path) {
        return crate::archives::read_directory(&location);
    }
    if is_recycle_bin_path(path) {
        return match read_recycle_bin() {
            Ok(items) => DirectoryReadResult {
                rows: items
                    .into_iter()
                    .map(|item| FileEntry {
                        view: EntryView {
                            name: item.name.into(),
                            kind: if item.is_folder {
                                "Deleted Folder".into()
                            } else {
                                "Deleted File".into()
                            },
                            created: "--".into(),
                            modified: "--".into(),
                            accessed: "--".into(),
                            deleted: if item.deleted.is_empty() {
                                "--".into()
                            } else {
                                item.deleted.into()
                            },
                            original_location: if item.original_location.is_empty() {
                                "--".into()
                            } else {
                                item.original_location.into()
                            },
                            folders: "--".into(),
                            files: "--".into(),
                            filesystem: "--".into(),
                            free_space: "--".into(),
                            size: "--".into(),
                            volume_usage: "--".into(),
                            folder_usage: "--".into(),
                        },
                        path: Some(item.id),
                        portable_target: None,
                        created_secs: None,
                        accessed_secs: None,
                        deleted_secs: item.deleted_secs,
                        mord: 0,
                        modified_time: None,
                        size_bytes: None,
                        size_mb: -1.0,
                        folder_totals: None,
                        volume_bytes: None,
                        is_folder: item.is_folder,
                        cloud_status: crate::cloud_sync::CloudFileStatus::default(),
                    })
                    .collect(),
                error: None,
            },
            Err(error) => DirectoryReadResult {
                rows: Vec::new(),
                error: Some(error.message().to_string()),
            },
        };
    }
    let mut rows = Vec::new();
    let mut error = None;
    let reader = match open_dir_reader(path) {
        Ok(reader) => reader,
        Err(read_error) => {
            return DirectoryReadResult {
                rows,
                error: Some(read_error.to_string()),
            };
        }
    };
    for item in reader {
        let entry = match item {
            Ok(entry) => entry,
            Err(item_error) => {
                error.get_or_insert_with(|| item_error.to_string());
                continue;
            }
        };
        // Listings show links with their target's kind and size while scans
        // skip them. Fast enumeration reports the link itself, so resolve the
        // target here; `std` entries already describe it.
        let (is_folder, size, created, accessed, modified) =
            if entry.is_link() && !entry.target_resolved {
                match std::fs::metadata(&entry.path) {
                    Ok(target) => (
                        target.is_dir(),
                        target.len(),
                        target.created().ok(),
                        target.accessed().ok(),
                        target.modified().ok(),
                    ),
                    Err(_) => (false, 0, None, None, None),
                }
            } else if entry.metadata_ok {
                (
                    entry.is_dir,
                    entry.size,
                    entry.created,
                    entry.accessed,
                    entry.modified,
                )
            } else {
                (false, 0, None, None, None)
            };
        let name = entry.name_lossy();
        if !show_hidden && entry.is_hidden() {
            continue;
        }
        if !show_system_files && entry.is_system() {
            continue;
        }
        rows.push(entry_for_parts(
            &name,
            is_folder,
            size,
            created,
            accessed,
            modified,
            entry.cloud_status,
        ));
    }
    DirectoryReadResult { rows, error }
}

/// Root folder Drift opens on.
pub fn default_root() -> PathBuf {
    if cfg!(windows) {
        PathBuf::from("C:\\")
    } else {
        PathBuf::from("/")
    }
}

/// A replacement for a restored local location that no longer exists: the
/// nearest existing ancestor, or the default root when nothing on the path
/// survives. Network and virtual locations are left alone, so an offline share
/// never blocks startup and keeps its normal unavailable state.
pub fn restore_fallback(key: &str) -> Option<PathBuf> {
    let path = Path::new(key);
    if !path.is_absolute() || is_recycle_bin_path(path) || is_network_location(path) {
        return None;
    }
    let anchor = match crate::archives::locate(path) {
        Some(location) if location.archive.is_file() => return None,
        Some(location) => location.archive,
        None if path.is_dir() => return None,
        None => path.to_path_buf(),
    };
    Some(
        anchor
            .ancestors()
            .skip(1)
            .find(|ancestor| ancestor.is_dir())
            .map(Path::to_path_buf)
            .unwrap_or_else(default_root),
    )
}

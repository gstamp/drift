//! Windows Portable Devices access for MTP-backed devices.
//!
//! Portable objects have provider identities, not filesystem paths. WPD COM
//! interfaces stay on the thread that created them; the UI only sees owned
//! Rust data and opaque, serializable object references.
//!
//! All device I/O goes through [`PortableBackend`]. Windows builds use the WPD
//! backend in `wpd.rs`; tests swap in the in-memory backend in `mock.rs`, so
//! listings, transfers and failures can be exercised without a phone.

use crate::clock::Clock;
use crate::EntryView;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, OnceLock};
#[cfg(not(test))]
use std::thread;
use std::time::{Duration, Instant, SystemTime};

#[cfg(test)]
pub mod mock;
pub mod routed;
#[cfg(windows)]
mod wpd;

const LOCATION_PREFIX: &str = "drift-portable:";
const DISCOVERY_INTERVAL: Duration = Duration::from_secs(5);
const MAX_CACHED_DIRECTORIES: usize = 512;
/// A device that lists no storage is usually locked or not yet set to File
/// transfer. Its root is asked again this often while a panel shows it.
const LOCKED_RETRY_INTERVAL: Duration = Duration::from_secs(2);
/// Rows are delivered in pieces so a large camera folder shows its first rows
/// long before the whole listing has been read.
pub const LISTING_CHUNK: usize = 500;

pub use crate::model::{PortableAncestor, PortableItemRef};

impl PortableItemRef {
    pub fn device_root(device_id: impl Into<String>, device_name: impl Into<String>) -> Self {
        let device_name = device_name.into();
        Self {
            device_id: device_id.into(),
            object_id: "DEVICE".into(),
            name: device_name.clone(),
            device_name,
            ancestors: Vec::new(),
        }
    }

    pub fn child(&self, object_id: impl Into<String>, name: impl Into<String>) -> Self {
        let mut ancestors = self.ancestors.clone();
        ancestors.push(PortableAncestor {
            object_id: self.object_id.clone(),
            name: self.name.clone(),
        });
        Self {
            device_id: self.device_id.clone(),
            device_name: self.device_name.clone(),
            object_id: object_id.into(),
            name: name.into(),
            ancestors,
        }
    }

    pub fn key(&self) -> String {
        let bytes = serde_json::to_vec(self).unwrap_or_default();
        let mut key = String::with_capacity(LOCATION_PREFIX.len() + bytes.len() * 2);
        key.push_str(LOCATION_PREFIX);
        for byte in bytes {
            use std::fmt::Write as _;
            let _ = write!(key, "{byte:02x}");
        }
        key
    }

    pub fn parent(&self) -> Option<Self> {
        let last = self.ancestors.last()?;
        Some(Self {
            device_id: self.device_id.clone(),
            device_name: self.device_name.clone(),
            object_id: last.object_id.clone(),
            name: last.name.clone(),
            ancestors: self.ancestors[..self.ancestors.len() - 1].to_vec(),
        })
    }

    pub fn is_device_root(&self) -> bool {
        self.ancestors.is_empty()
    }

    /// The storage (for example "Internal shared storage") this item lives
    /// on. The device root itself has none.
    pub fn storage(&self) -> Option<Self> {
        match self.ancestors.len() {
            0 => None,
            1 => Some(self.clone()),
            _ => {
                let storage = &self.ancestors[1];
                Some(Self {
                    device_id: self.device_id.clone(),
                    device_name: self.device_name.clone(),
                    object_id: storage.object_id.clone(),
                    name: storage.name.clone(),
                    ancestors: self.ancestors[..1].to_vec(),
                })
            }
        }
    }

    /// Display path below the device, such as `Internal storage/DCIM/a.jpg`.
    pub fn display_path(&self) -> String {
        let mut names: Vec<&str> = self
            .ancestors
            .iter()
            .skip(1)
            .map(|ancestor| ancestor.name.as_str())
            .collect();
        if !self.is_device_root() {
            names.push(&self.name);
        }
        format!("{}/{}", self.device_name, names.join("/"))
    }

    pub fn breadcrumb_locations(&self) -> Vec<(String, String)> {
        let mut locations = Vec::with_capacity(self.ancestors.len() + 1);
        let mut parent = Self::device_root(self.device_id.clone(), self.device_name.clone());
        locations.push((parent.key(), parent.name.clone()));
        for ancestor in self.ancestors.iter().skip(1) {
            parent = parent.child(ancestor.object_id.clone(), ancestor.name.clone());
            locations.push((parent.key(), parent.name.clone()));
        }
        let current_key = self.key();
        if locations.last().is_none_or(|(key, _)| key != &current_key) {
            locations.push((current_key, self.name.clone()));
        }
        locations
    }
}

fn changed_slot() -> &'static std::sync::Mutex<Vec<String>> {
    static CHANGED: OnceLock<std::sync::Mutex<Vec<String>>> = OnceLock::new();
    CHANGED.get_or_init(Default::default)
}

/// Record that a device folder's contents changed, so its listing is read
/// again. Safe from any thread. Backends without their own list use this one.
fn note_changed_in_process(key: String) {
    let mut changed = changed_slot()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if !changed.contains(&key) {
        changed.push(key);
    }
}

fn take_changed_in_process() -> Vec<String> {
    std::mem::take(
        &mut *changed_slot()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()),
    )
}

pub fn parse_location_key(key: &str) -> Option<PortableItemRef> {
    let encoded = key.strip_prefix(LOCATION_PREFIX)?;
    if encoded.is_empty() || encoded.len() % 2 != 0 {
        return None;
    }
    let mut bytes = Vec::with_capacity(encoded.len() / 2);
    let (pairs, _) = encoded.as_bytes().as_chunks::<2>();
    for pair in pairs {
        let high = (pair[0] as char).to_digit(16)? as u8;
        let low = (pair[1] as char).to_digit(16)? as u8;
        bytes.push((high << 4) | low);
    }
    serde_json::from_slice(&bytes).ok()
}

/// What sits behind a device: an attached phone or camera, or a server
/// account reached over WebDAV.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DeviceKind {
    #[default]
    Portable,
    Nextcloud,
    WebDav,
}

impl DeviceKind {
    /// The kind column text for the device's row.
    pub fn label(self) -> &'static str {
        match self {
            Self::Portable => "Portable Device",
            Self::Nextcloud => "Nextcloud",
            Self::WebDav => "WebDAV server",
        }
    }
}

/// "server" for a server account's location, "device" for a phone or
/// camera, for messages that name the kind of place.
pub fn place_word(device_id: &str) -> &'static str {
    if crate::webdav::is_server_device(device_id) {
        "server"
    } else {
        "device"
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortableDevice {
    pub id: String,
    pub name: String,
    pub manufacturer: Option<String>,
    pub kind: DeviceKind,
}

impl PortableDevice {
    pub fn root(&self) -> PortableItemRef {
        PortableItemRef::device_root(self.id.clone(), self.name.clone())
    }

    pub fn file_entry(&self) -> crate::FileEntry {
        crate::FileEntry {
            view: EntryView {
                name: self.name.as_str().into(),
                kind: self.kind.label().into(),
                created: "--".into(),
                modified: "--".into(),
                accessed: "--".into(),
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
            portable_target: Some(self.root()),
            created_secs: None,
            accessed_secs: None,
            deleted_secs: None,
            mord: 0,
            modified_time: None,
            size_bytes: None,
            size_mb: -1.0,
            folder_totals: None,
            volume_bytes: None,
            is_folder: true,
            cloud_status: crate::cloud_sync::CloudFileStatus::default(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PortableEntry {
    pub object_id: String,
    pub name: String,
    pub is_folder: bool,
    pub size: Option<u64>,
    pub kind: String,
    pub modified: Option<SystemTime>,
}

#[derive(Clone, Debug, Default)]
pub struct PortableDirectory {
    pub entries: Vec<PortableEntry>,
    pub error: Option<String>,
    /// What kind of failure `error` is, so a server that wants a new sign-in
    /// can offer one.
    pub error_kind: Option<PortableErrorKind>,
    /// False while more rows are still arriving.
    pub complete: bool,
    fetched_at: Option<Instant>,
}

/// How far a storage can be changed, from `WPD_STORAGE_ACCESS_CAPABILITY`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[allow(clippy::enum_variant_names)] // Named after the WPD values.
pub enum StorageAccess {
    #[default]
    ReadWrite,
    ReadOnly,
    /// Cameras often allow deleting shots but not adding files.
    ReadOnlyWithDelete,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StorageInfo {
    pub access: StorageAccess,
    pub capacity: Option<u64>,
    pub free_bytes: Option<u64>,
    /// Largest single object the storage accepts (4 GB on FAT32 cards).
    pub max_object_size: Option<u64>,
}

impl StorageInfo {
    pub fn can_write(&self) -> bool {
        self.access == StorageAccess::ReadWrite
    }

    pub fn can_delete(&self) -> bool {
        self.access != StorageAccess::ReadOnly
    }
}

/// Commands the device driver reports as supported.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DeviceCaps {
    pub move_objects: bool,
    pub copy_objects: bool,
    pub recursive_delete: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortableErrorKind {
    /// The device was unplugged, stopped responding, or switched USB mode.
    Disconnected,
    AccessDenied,
    /// A server did not accept the saved sign-in, or Drift has none for it.
    /// The user can fix it by signing in again.
    SignInRequired,
    NotSupported,
    NotFound,
    Full,
    Cancelled,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortableError {
    pub kind: PortableErrorKind,
    pub message: String,
}

impl PortableError {
    pub fn new(kind: PortableErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    pub fn other(message: impl Into<String>) -> Self {
        Self::new(PortableErrorKind::Other, message)
    }

    pub fn disconnected() -> Self {
        Self::new(
            PortableErrorKind::Disconnected,
            "The device was disconnected or stopped responding",
        )
    }
}

impl From<String> for PortableError {
    fn from(message: String) -> Self {
        Self::other(message)
    }
}

impl std::fmt::Display for PortableError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// Device access. Implementations must be usable from any thread; each
/// [`PortableSession`] stays on the thread that opened it.
pub trait PortableBackend: Send + Sync {
    fn discover(&self) -> Result<Vec<PortableDevice>, PortableError>;
    fn open(&self, device_id: &str) -> Result<Box<dyn PortableSession>, PortableError>;

    /// Record that a device folder's contents changed, so the window reads its
    /// listing again. Safe from any thread. The real backends share one list
    /// per process; a mock keeps its own, so parallel tests do not take each
    /// other's notices.
    fn note_changed(&self, folder: &PortableItemRef) {
        note_changed_in_process(folder.key());
    }

    /// The folders noted since the last call, each once.
    fn take_changed(&self) -> Vec<String> {
        take_changed_in_process()
    }
}

/// One open connection to a device.
pub trait PortableSession {
    /// List `parent`'s children, handing them over in pieces as they arrive.
    fn list(
        &mut self,
        parent: &str,
        on_chunk: &mut dyn FnMut(Vec<PortableEntry>),
    ) -> Result<(), PortableError>;
    fn storage_info(&mut self, storage_object_id: &str) -> Result<StorageInfo, PortableError>;
    fn caps(&mut self) -> DeviceCaps;
    fn read(&mut self, object_id: &str) -> Result<Box<dyn PortableRead + '_>, PortableError>;
    fn create_file(
        &mut self,
        parent: &str,
        name: &str,
        size: u64,
    ) -> Result<Box<dyn PortableWrite + '_>, PortableError>;
    fn create_folder(&mut self, parent: &str, name: &str) -> Result<String, PortableError>;
    fn delete(&mut self, object_id: &str, recursive: bool) -> Result<(), PortableError>;
    /// Rename an item. Returns its object ID afterwards, which changes on
    /// backends whose IDs are paths (WebDAV); phones keep the same ID.
    fn rename(&mut self, object_id: &str, name: &str) -> Result<String, PortableError>;
    /// Move an item into the folder `destination`. Returns its object ID
    /// afterwards, as for [`PortableSession::rename`].
    fn move_object(&mut self, object_id: &str, destination: &str) -> Result<String, PortableError>;
    /// Copy an item into the folder `destination` under its current name.
    /// Returns the new object ID. Backends without a native copy may leave
    /// [`DeviceCaps::copy_objects`] false and let the transfer layer stream
    /// the copy instead.
    fn copy_object(
        &mut self,
        _object_id: &str,
        _destination: &str,
    ) -> Result<String, PortableError> {
        Err(PortableError::new(
            PortableErrorKind::NotSupported,
            "This device cannot copy items",
        ))
    }
    /// Copy an item into the folder `destination` under `name`. Returns the
    /// new object ID.
    fn copy_object_as(
        &mut self,
        _object_id: &str,
        _destination: &str,
        _name: &str,
    ) -> Result<String, PortableError> {
        Err(PortableError::new(
            PortableErrorKind::NotSupported,
            "This device cannot copy items",
        ))
    }
    /// The current size of a file object, when the backend can report it.
    /// Used to refresh listing sizes before streaming a copy.
    fn file_size(&mut self, _object_id: &str) -> Result<Option<u64>, PortableError> {
        Ok(None)
    }
}

pub trait PortableRead {
    /// Fill part of `buffer`; 0 means the end of the object.
    fn read_chunk(&mut self, buffer: &mut [u8]) -> Result<usize, PortableError>;
    /// The transfer size the driver prefers.
    fn chunk_size(&self) -> usize;
}

pub trait PortableWrite {
    fn write_chunk(&mut self, data: &[u8]) -> Result<(), PortableError>;
    fn chunk_size(&self) -> usize;
    /// Finish the object. Returns its new object ID.
    fn commit(self: Box<Self>) -> Result<String, PortableError>;
    /// Abandon the object. Nothing is left on the device.
    fn revert(self: Box<Self>);
}

/// A backend that sees no devices: non-Windows builds and the default for
/// tests that never attach a mock.
#[cfg(not(all(windows, not(test))))]
struct NoDevices;

#[cfg(not(all(windows, not(test))))]
impl PortableBackend for NoDevices {
    fn discover(&self) -> Result<Vec<PortableDevice>, PortableError> {
        Ok(Vec::new())
    }

    fn open(&self, _device_id: &str) -> Result<Box<dyn PortableSession>, PortableError> {
        Err(PortableError::disconnected())
    }
}

/// The device backend this build uses: WPD on Windows, no devices otherwise
/// and under test. Built by `Services::real` and handed to everything that
/// talks to devices (P3.4).
pub fn default_backend() -> Arc<dyn PortableBackend> {
    #[cfg(all(windows, not(test)))]
    {
        Arc::new(wpd::WpdBackend)
    }
    #[cfg(not(all(windows, not(test))))]
    {
        Arc::new(NoDevices)
    }
}

pub fn file_entries(
    location: &PortableItemRef,
    entries: &[PortableEntry],
) -> Vec<crate::FileEntry> {
    entries
        .iter()
        .map(|entry| {
            let (size, size_mb) = entry
                .size
                .filter(|_| !entry.is_folder)
                .map_or_else(|| ("--".into(), -1.0), crate::fs::format_size);
            let (modified, mord) = entry
                .modified
                .map_or_else(|| ("--".to_string(), 0), crate::fs::format_modified);
            crate::FileEntry {
                view: EntryView {
                    name: entry.name.as_str().into(),
                    kind: entry.kind.as_str().into(),
                    created: "--".into(),
                    modified: modified.into(),
                    accessed: "--".into(),
                    deleted: "--".into(),
                    original_location: "--".into(),
                    folders: "--".into(),
                    files: "--".into(),
                    filesystem: "--".into(),
                    free_space: "--".into(),
                    size: size.into(),
                    volume_usage: "--".into(),
                    folder_usage: "--".into(),
                },
                path: None,
                portable_target: Some(location.child(entry.object_id.clone(), entry.name.clone())),
                created_secs: None,
                accessed_secs: None,
                deleted_secs: None,
                mord,
                modified_time: entry.modified,
                size_bytes: entry.size.filter(|_| !entry.is_folder),
                size_mb,
                folder_totals: None,
                volume_bytes: None,
                is_folder: entry.is_folder,
                cloud_status: crate::cloud_sync::CloudFileStatus::default(),
            }
        })
        .collect()
}

/// Rows for a device root: its storages, with capacity and free space when
/// the device reported them.
pub fn storage_file_entries(
    location: &PortableItemRef,
    entries: &[PortableEntry],
    storages: &HashMap<(String, String), StorageInfo>,
) -> Vec<crate::FileEntry> {
    let mut rows = file_entries(location, entries);
    for (row, entry) in rows.iter_mut().zip(entries) {
        let Some(info) = storages.get(&(location.device_id.clone(), entry.object_id.clone()))
        else {
            continue;
        };
        if let (Some(capacity), Some(free)) = (info.capacity, info.free_bytes) {
            row.volume_bytes = Some((capacity, free));
            row.view.size = crate::fs::format_size(capacity).0.into();
            row.view.free_space = crate::fs::format_size(free).0.into();
        }
        if info.access != StorageAccess::ReadWrite {
            row.view.kind = "Device Storage (read-only)".into();
        }
    }
    rows
}

#[derive(Clone, Debug)]
pub enum PortableUpdate {
    Devices(Result<Vec<PortableDevice>, PortableError>),
    Directory {
        key: String,
        location: PortableItemRef,
        /// Rows new since the last update for this key.
        entries: Vec<PortableEntry>,
        /// The first update of a new read: replace the rows already shown.
        replace: bool,
        complete: bool,
        error: Option<String>,
    },
}

/// What a panel showing a portable location should say while it has no rows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LocationState {
    Loading,
    Ready,
    /// The device lists no storage: locked, or not set to File transfer.
    NoStorage,
    Failed(String),
    /// A server did not accept the saved sign-in, or Drift has none.
    SignInRequired(String),
    /// The device is no longer attached.
    Disconnected,
}

#[cfg_attr(test, allow(dead_code))]
enum Request {
    Discover {
        generation: u64,
    },
    ReadDirectory {
        key: String,
        location: PortableItemRef,
        generation: u64,
    },
}

#[derive(Debug)]
#[cfg_attr(test, allow(dead_code))]
enum Response {
    Devices {
        generation: u64,
        result: Result<Vec<PortableDevice>, PortableError>,
    },
    Directory {
        key: String,
        location: PortableItemRef,
        generation: u64,
        entries: Vec<PortableEntry>,
        complete: bool,
        error: Option<String>,
        error_kind: Option<PortableErrorKind>,
    },
    Storage {
        device_id: String,
        storage_id: String,
        info: StorageInfo,
    },
    Caps {
        device_id: String,
        caps: DeviceCaps,
    },
}

/// Asynchronous WPD access. Requests run on one worker thread, so a slow
/// phone never blocks the UI. Under test the worker answers inline from the
/// process backend instead.
pub struct PortableDeviceWorker {
    request_tx: Option<Sender<Request>>,
    response_rx: Receiver<Response>,
    #[cfg(test)]
    inline_tx: Sender<Response>,
    #[cfg(test)]
    backend: Arc<dyn PortableBackend>,
    devices: Vec<PortableDevice>,
    discovered: bool,
    directories: HashMap<String, PortableDirectory>,
    directory_order: VecDeque<String>,
    /// Pending reads and whether their first rows have arrived.
    pending_directories: HashMap<String, (u64, bool)>,
    pending_discovery: Option<u64>,
    last_discovery_at: Option<Instant>,
    /// The app's clock: discovery, directory and session ages are measured on it.
    clock: Arc<dyn Clock>,
    generation: u64,
    storages: HashMap<(String, String), StorageInfo>,
    caps: HashMap<String, DeviceCaps>,
}

impl PortableDeviceWorker {
    /// A worker that talks to `backend`. The backend is the one `Services`
    /// built, so a test can pass a mock without touching process state.
    pub fn new(backend: Arc<dyn PortableBackend>, clock: Arc<dyn Clock>) -> Self {
        let (response_tx, response_rx) = mpsc::channel();
        #[cfg(not(test))]
        let request_tx = {
            let worker_clock = clock.clone();
            let (request_tx, request_rx) = mpsc::channel();
            thread::Builder::new()
                .name("drift-portable-devices".into())
                .spawn(move || worker_loop(request_rx, response_tx, backend, worker_clock))
                .ok()
                .map(|_| request_tx)
        };
        #[cfg(test)]
        let (request_tx, inline_tx): (Option<Sender<Request>>, Sender<Response>) =
            (None, response_tx);

        Self {
            request_tx,
            response_rx,
            #[cfg(test)]
            inline_tx,
            #[cfg(test)]
            backend,
            devices: Vec::new(),
            discovered: false,
            directories: HashMap::new(),
            directory_order: VecDeque::new(),
            pending_directories: HashMap::new(),
            pending_discovery: None,
            last_discovery_at: None,
            clock,
            generation: 0,
            storages: HashMap::new(),
            caps: HashMap::new(),
        }
    }

    pub fn devices(&self) -> &[PortableDevice] {
        &self.devices
    }

    pub fn is_connected(&self, device_id: &str) -> bool {
        self.devices.iter().any(|device| device.id == device_id)
    }

    #[cfg(test)]
    pub fn set_devices_for_test(&mut self, devices: Vec<PortableDevice>) {
        self.devices = devices;
        self.discovered = true;
    }

    fn send(&self, request: Request) -> bool {
        #[cfg(test)]
        {
            serve_request(
                request,
                &self.inline_tx,
                &mut HashMap::new(),
                self.backend.as_ref(),
                self.clock.as_ref(),
            );
            true
        }
        #[cfg(not(test))]
        {
            self.request_tx
                .as_ref()
                .is_some_and(|sender| sender.send(request).is_ok())
        }
    }

    pub fn request_discovery(&mut self) {
        if self.pending_discovery.is_some() {
            return;
        }
        self.enqueue_discovery();
    }

    /// Discover again now, superseding a scan already in flight: that scan
    /// may have read the server account list before a change to it.
    pub fn request_fresh_discovery(&mut self) {
        self.pending_discovery = None;
        self.enqueue_discovery();
    }

    /// Show `device` before the next discovery confirms it, so a server
    /// account the user just added can be opened at once.
    pub fn add_known_device(&mut self, device: PortableDevice) {
        if !self.is_connected(&device.id) {
            self.devices.push(device);
        }
    }

    /// Periodically refresh the PnP inventory so attach/detach is reflected
    /// without requiring the user to press Refresh.
    pub fn request_discovery_if_due(&mut self) {
        let now = self.clock.now();
        let due = self
            .last_discovery_at
            .is_none_or(|last| now.saturating_duration_since(last) >= DISCOVERY_INTERVAL);
        if due && self.pending_discovery.is_none() && self.can_send() {
            self.enqueue_discovery();
        }
    }

    fn can_send(&self) -> bool {
        cfg!(test) || self.request_tx.is_some()
    }

    fn next_generation(&mut self) -> u64 {
        self.generation = self.generation.wrapping_add(1).max(1);
        self.generation
    }

    fn enqueue_discovery(&mut self) {
        let generation = self.next_generation();
        self.pending_discovery = Some(generation);
        self.last_discovery_at = Some(self.clock.now());
        if !self.send(Request::Discover { generation }) {
            self.pending_discovery = None;
        }
    }

    pub fn cached_directory(&self, key: &str) -> Option<&PortableDirectory> {
        self.directories.get(key)
    }

    pub fn request_directory(&mut self, key: &str) -> bool {
        if self.directories.contains_key(key) || self.pending_directories.contains_key(key) {
            return true;
        }
        self.read_directory(key)
    }

    fn read_directory(&mut self, key: &str) -> bool {
        let Some(location) = parse_location_key(key) else {
            return false;
        };
        if !self.can_send() {
            return false;
        }
        let generation = self.next_generation();
        self.pending_directories
            .insert(key.to_string(), (generation, false));
        if self.send(Request::ReadDirectory {
            key: key.to_string(),
            location,
            generation,
        }) {
            true
        } else {
            self.pending_directories.remove(key);
            false
        }
    }

    /// Read `key` again. The rows already shown stay until the new rows
    /// arrive, so a refresh after an operation does not flash empty.
    pub fn reload(&mut self, key: &str) -> bool {
        self.pending_directories.remove(key);
        self.read_directory(key)
    }

    /// Forget a cached listing without reading it again.
    pub fn invalidate(&mut self, key: &str) {
        self.directories.remove(key);
        self.directory_order.retain(|cached| cached != key);
        self.pending_directories.remove(key);
    }

    pub fn storage_info(&self, location: &PortableItemRef) -> Option<&StorageInfo> {
        let storage = location.storage()?;
        self.storages
            .get(&(storage.device_id.clone(), storage.object_id.clone()))
    }

    pub fn storages(&self) -> &HashMap<(String, String), StorageInfo> {
        &self.storages
    }

    /// What a panel showing `key` should say when it has no rows.
    pub fn location_state(&self, key: &str) -> LocationState {
        let Some(location) = parse_location_key(key) else {
            return LocationState::Ready;
        };
        if self.discovered && !self.is_connected(&location.device_id) {
            return LocationState::Disconnected;
        }
        match self.directories.get(key) {
            Some(directory) if directory.error.is_some() && directory.entries.is_empty() => {
                let message = directory.error.clone().unwrap_or_default();
                if directory.error_kind == Some(PortableErrorKind::SignInRequired) {
                    LocationState::SignInRequired(message)
                } else {
                    LocationState::Failed(message)
                }
            }
            Some(directory)
                if directory.complete
                    && directory.entries.is_empty()
                    && location.is_device_root() =>
            {
                LocationState::NoStorage
            }
            Some(directory) if directory.complete || !directory.entries.is_empty() => {
                LocationState::Ready
            }
            _ if self.pending_directories.contains_key(key) => LocationState::Loading,
            _ => LocationState::Loading,
        }
    }

    /// Ask again for device roots that listed no storage, so unlocking the
    /// phone shows its storage without a manual refresh.
    pub fn retry_storage_less_roots<'a>(&mut self, keys: impl IntoIterator<Item = &'a str>) {
        let now = self.clock.now();
        let due: Vec<String> = keys
            .into_iter()
            .filter(|key| {
                parse_location_key(key).is_some_and(|location| {
                    location.is_device_root() && self.is_connected(&location.device_id)
                }) && !self.pending_directories.contains_key(*key)
                    && self.directories.get(*key).is_some_and(|directory| {
                        directory.complete
                            && directory.entries.is_empty()
                            && directory.fetched_at.is_none_or(|at| {
                                now.saturating_duration_since(at) >= LOCKED_RETRY_INTERVAL
                            })
                    })
            })
            .map(str::to_string)
            .collect();
        for key in due {
            self.reload(&key);
        }
    }

    pub fn refresh(&mut self) {
        self.directories.clear();
        self.directory_order.clear();
        self.pending_directories.clear();
        self.storages.clear();
        // Supersede any in-flight scan; its eventual response is ignored by
        // the generation check in `poll`.
        self.pending_discovery = None;
        self.enqueue_discovery();
    }

    pub fn poll(&mut self) -> Vec<PortableUpdate> {
        let mut updates = Vec::new();
        while let Ok(response) = self.response_rx.try_recv() {
            match response {
                Response::Devices { generation, result }
                    if self.pending_discovery == Some(generation) =>
                {
                    self.pending_discovery = None;
                    if let Ok(devices) = &result {
                        self.discovered = true;
                        let connected: HashSet<&str> =
                            devices.iter().map(|device| device.id.as_str()).collect();
                        let attached = |key: &String| {
                            parse_location_key(key).is_some_and(|location| {
                                connected.contains(location.device_id.as_str())
                            })
                        };
                        self.directories.retain(|key, _| attached(key));
                        self.directory_order
                            .retain(|key| self.directories.contains_key(key));
                        self.pending_directories.retain(|key, _| attached(key));
                        self.storages
                            .retain(|(device, _), _| connected.contains(device.as_str()));
                        self.caps
                            .retain(|device, _| connected.contains(device.as_str()));
                        self.devices = devices.clone();
                    }
                    updates.push(PortableUpdate::Devices(result));
                }
                Response::Directory {
                    key,
                    location,
                    generation,
                    entries,
                    complete,
                    error,
                    error_kind,
                } => {
                    let Some((pending, started)) = self.pending_directories.get_mut(&key) else {
                        continue;
                    };
                    if *pending != generation {
                        continue;
                    }
                    let replace = !*started;
                    *started = true;
                    if complete {
                        self.pending_directories.remove(&key);
                    }
                    let directory = self.directories.entry(key.clone()).or_default();
                    if replace {
                        directory.entries.clear();
                    }
                    directory.entries.extend(entries.iter().cloned());
                    directory.complete = complete;
                    directory.error = error.clone();
                    directory.error_kind = error_kind;
                    if complete {
                        directory.fetched_at = Some(self.clock.now());
                    }
                    self.directory_order.retain(|cached| cached != &key);
                    self.directory_order.push_back(key.clone());
                    while self.directory_order.len() > MAX_CACHED_DIRECTORIES {
                        if let Some(expired) = self.directory_order.pop_front() {
                            self.directories.remove(&expired);
                        }
                    }
                    updates.push(PortableUpdate::Directory {
                        key,
                        location,
                        entries,
                        replace,
                        complete,
                        error,
                    });
                }
                Response::Storage {
                    device_id,
                    storage_id,
                    info,
                } => {
                    self.storages.insert((device_id, storage_id), info);
                }
                Response::Caps { device_id, caps } => {
                    self.caps.insert(device_id, caps);
                }
                Response::Devices { .. } => {}
            }
        }
        updates
    }
}

impl Default for PortableDeviceWorker {
    fn default() -> Self {
        Self::new(default_backend(), Arc::new(crate::clock::SystemClock))
    }
}

/// Read a bounded preview resource for a portable object. Callers should use
/// this only from a background thread; the WPD connection and COM apartment
/// are created and released on that thread.
pub fn read_preview_bytes(
    backend: &dyn PortableBackend,
    target: &PortableItemRef,
    max_bytes: usize,
    prefer_thumbnail: bool,
) -> Result<(Vec<u8>, bool), PortableError> {
    #[cfg(all(windows, not(test)))]
    if !crate::webdav::is_server_device(&target.device_id) {
        // WPD previews ask the device for a thumbnail first, which the
        // generic `PortableBackend` read does not do, so phones keep their
        // own path. Servers and everything else use the injected backend.
        return wpd::read_preview_bytes(target, max_bytes, prefer_thumbnail);
    }
    {
        let _ = prefer_thumbnail;
        let mut session = backend.open(&target.device_id)?;
        let mut reader = session.read(&target.object_id)?;
        let mut bytes = Vec::new();
        let mut buffer = vec![0u8; 64 * 1024];
        loop {
            let read = reader.read_chunk(&mut buffer)?;
            if read == 0 {
                return Ok((bytes, false));
            }
            bytes.extend_from_slice(&buffer[..read]);
            if bytes.len() > max_bytes {
                bytes.truncate(max_bytes);
                return Ok((bytes, true));
            }
        }
    }
}

/// Sessions the listing worker keeps open between requests. Opening a WPD
/// connection costs a round trip, so browsing reuses one per device.
type SessionCache = HashMap<String, (Box<dyn PortableSession>, Instant)>;
#[cfg_attr(test, allow(dead_code))]
const SESSION_IDLE: Duration = Duration::from_secs(30);

#[cfg(not(test))]
fn worker_loop(
    requests: Receiver<Request>,
    responses: Sender<Response>,
    backend: Arc<dyn PortableBackend>,
    clock: Arc<dyn Clock>,
) {
    let mut sessions = SessionCache::new();
    loop {
        match requests.recv_timeout(SESSION_IDLE) {
            Ok(request) => serve_request(
                request,
                &responses,
                &mut sessions,
                backend.as_ref(),
                clock.as_ref(),
            ),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
        let now = clock.now();
        sessions.retain(|_, (_, used)| now.saturating_duration_since(*used) < SESSION_IDLE);
    }
}

fn serve_request(
    request: Request,
    responses: &Sender<Response>,
    sessions: &mut SessionCache,
    backend: &dyn PortableBackend,
    clock: &dyn Clock,
) {
    match request {
        Request::Discover { generation } => {
            let result = backend.discover();
            if let Ok(devices) = &result {
                sessions.retain(|id, _| devices.iter().any(|device| &device.id == id));
            }
            let _ = responses.send(Response::Devices { generation, result });
        }
        Request::ReadDirectory {
            key,
            location,
            generation,
        } => {
            // A cached session may have gone stale when the phone was
            // replugged; one fresh attempt follows a failure.
            let mut attempt = 0;
            loop {
                attempt += 1;
                let fresh = !sessions.contains_key(&location.device_id);
                let outcome = read_with_session(
                    &key, &location, generation, responses, sessions, backend, clock,
                );
                match outcome {
                    Ok(()) => break,
                    Err((error, delivered)) => {
                        sessions.remove(&location.device_id);
                        if attempt < 2 && !fresh && !delivered {
                            continue;
                        }
                        let _ = responses.send(Response::Directory {
                            key: key.clone(),
                            location: location.clone(),
                            generation,
                            entries: Vec::new(),
                            complete: true,
                            error: Some(format!("Could not read {}: {error}", location.name)),
                            error_kind: Some(error.kind),
                        });
                        break;
                    }
                }
            }
        }
    }
}

/// Returns the error and whether any rows were already sent.
fn read_with_session(
    key: &str,
    location: &PortableItemRef,
    generation: u64,
    responses: &Sender<Response>,
    sessions: &mut SessionCache,
    backend: &dyn PortableBackend,
    clock: &dyn Clock,
) -> Result<(), (PortableError, bool)> {
    if !sessions.contains_key(&location.device_id) {
        let session = backend
            .open(&location.device_id)
            .map_err(|error| (error, false))?;
        sessions.insert(location.device_id.clone(), (session, clock.now()));
    }
    let Some((session, used)) = sessions.get_mut(&location.device_id) else {
        return Err((
            PortableError::other("The device session was lost. Try again."),
            false,
        ));
    };
    *used = clock.now();
    let mut delivered = false;
    let mut storages = Vec::new();
    session
        .list(&location.object_id, &mut |entries| {
            delivered = true;
            if location.is_device_root() {
                storages.extend(
                    entries
                        .iter()
                        .filter(|entry| entry.is_folder)
                        .map(|entry| entry.object_id.clone()),
                );
            }
            let _ = responses.send(Response::Directory {
                key: key.to_string(),
                location: location.clone(),
                generation,
                entries,
                complete: false,
                error: None,
                error_kind: None,
            });
        })
        .map_err(|error| (error, delivered))?;
    if let Some(storage) = location.storage() {
        storages.push(storage.object_id);
    }
    for storage_id in storages {
        if let Ok(info) = session.storage_info(&storage_id) {
            let _ = responses.send(Response::Storage {
                device_id: location.device_id.clone(),
                storage_id,
                info,
            });
        }
    }
    let _ = responses.send(Response::Caps {
        device_id: location.device_id.clone(),
        caps: session.caps(),
    });
    let _ = responses.send(Response::Directory {
        key: key.to_string(),
        location: location.clone(),
        generation,
        entries: Vec::new(),
        complete: true,
        error: None,
        error_kind: None,
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::mock::MockBackend;
    use super::{
        parse_location_key, LocationState, PortableDevice, PortableDeviceWorker, PortableEntry,
        PortableItemRef, PortableUpdate, Response, StorageAccess,
    };
    use std::sync::Arc;

    #[test]
    fn portable_location_keys_round_trip_shell_identifiers_and_unicode_names() {
        let root = PortableItemRef::device_root(
            r"\\?\USB#VID_1234&PID_ABCD#SERIAL%2FONE",
            "Sam's Pixel 📱",
        );
        let storage = root.child("storage:primary", "Internal storage");
        let pictures = storage.child("object\\Pictures", "Pictures / 相片");

        assert_eq!(parse_location_key(&pictures.key()), Some(pictures.clone()));
        assert_eq!(pictures.parent(), Some(storage));
        assert!(parse_location_key("drift-portable:xyz").is_none());
    }

    #[test]
    fn portable_breadcrumb_locations_retain_parent_identities() {
        let root = PortableItemRef::device_root("device", "Phone");
        let storage = root.child("storage", "Internal storage");
        let dcim = storage.child("dcim", "DCIM");

        let crumbs = dcim.breadcrumb_locations();
        assert_eq!(
            crumbs
                .iter()
                .map(|(_, name)| name.as_str())
                .collect::<Vec<_>>(),
            ["Phone", "Internal storage", "DCIM"]
        );
        assert_eq!(
            parse_location_key(&crumbs[1].0).map(|location| location.object_id),
            Some("storage".into())
        );
    }

    #[test]
    fn storage_is_the_first_level_below_the_device() {
        let root = PortableItemRef::device_root("device", "Phone");
        let storage = root.child("s1", "Internal storage");
        let photo = storage.child("dcim", "DCIM").child("p1", "a.jpg");
        assert_eq!(root.storage(), None);
        assert_eq!(storage.storage(), Some(storage.clone()));
        assert_eq!(photo.storage(), Some(storage));
        assert_eq!(photo.display_path(), "Phone/Internal storage/DCIM/a.jpg");
    }

    #[test]
    fn directory_rows_keep_wpd_identity_separate_from_filesystem_paths() {
        let location =
            PortableItemRef::device_root("device", "Phone").child("storage", "Internal storage");
        let rows = super::file_entries(
            &location,
            &[PortableEntry {
                object_id: "photo:42".into(),
                name: "相片.jpg".into(),
                is_folder: false,
                size: Some(2048),
                kind: "Image File".into(),
                modified: Some(
                    std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000),
                ),
            }],
        );

        assert_eq!(rows.len(), 1);
        assert!(rows[0].path.is_none());
        assert_eq!(
            rows[0].portable_target,
            Some(location.child("photo:42", "相片.jpg"))
        );
        assert_eq!(rows[0].size_bytes, Some(2048));
        assert!(rows[0].modified_time.is_some());
        assert_ne!(rows[0].view.modified.as_ref(), "--");
    }

    fn worker_with(mock: &MockBackend) -> PortableDeviceWorker {
        let mut worker =
            PortableDeviceWorker::new(Arc::new(mock.clone()), Arc::new(crate::clock::SystemClock));
        worker.request_discovery();
        worker.poll();
        worker
    }

    #[test]
    fn large_listings_arrive_in_chunks_and_the_first_chunk_replaces_old_rows() {
        let mock = MockBackend::phone();
        let dcim = mock.folder(&mock.storage_root(), "DCIM");
        for index in 0..1_234 {
            mock.file(&dcim, &format!("IMG_{index:05}.jpg"), b"x");
        }
        let mut worker = worker_with(&mock);
        let key = dcim.key();
        assert!(worker.request_directory(&key));
        let updates = worker.poll();
        let chunks: Vec<(usize, bool, bool)> = updates
            .iter()
            .filter_map(|update| match update {
                PortableUpdate::Directory {
                    entries,
                    replace,
                    complete,
                    ..
                } => Some((entries.len(), *replace, *complete)),
                PortableUpdate::Devices(_) => None,
            })
            .collect();
        assert!(chunks.len() >= 3, "{chunks:?}");
        assert!(chunks[0].1 && chunks.iter().skip(1).all(|chunk| !chunk.1));
        assert_eq!(chunks.iter().map(|chunk| chunk.0).sum::<usize>(), 1_234);
        assert!(chunks.last().unwrap().2);
        assert_eq!(worker.cached_directory(&key).unwrap().entries.len(), 1_234);
        assert_eq!(worker.location_state(&key), LocationState::Ready);
    }

    #[test]
    fn a_device_with_no_storage_reports_the_unlock_state_and_retries() {
        let mock = MockBackend::phone();
        mock.set_locked(true);
        let mut worker = worker_with(&mock);
        let root = mock.device_root();
        worker.request_directory(&root.key());
        worker.poll();
        assert_eq!(worker.location_state(&root.key()), LocationState::NoStorage);

        mock.set_locked(false);
        // Not due yet: the retry interval has not passed.
        worker.retry_storage_less_roots([root.key().as_str()]);
        assert!(worker.poll().is_empty());
        if let Some(directory) = worker.directories.get_mut(&root.key()) {
            directory.fetched_at = None;
        }
        worker.retry_storage_less_roots([root.key().as_str()]);
        worker.poll();
        assert_eq!(worker.location_state(&root.key()), LocationState::Ready);
        let storage = mock.storage_root();
        assert_eq!(
            worker.storage_info(&storage).map(|info| info.access),
            Some(StorageAccess::ReadWrite)
        );
    }

    #[test]
    fn disconnected_devices_and_failed_reads_have_their_own_states() {
        let mock = MockBackend::phone();
        let mut worker = worker_with(&mock);
        let storage = mock.storage_root();
        mock.fail_next_open("Access is denied");
        worker.request_directory(&storage.key());
        worker.poll();
        assert!(matches!(
            worker.location_state(&storage.key()),
            LocationState::Failed(message) if message.contains("Access is denied")
        ));

        mock.unplug();
        worker.request_discovery();
        worker.poll();
        assert_eq!(
            worker.location_state(&storage.key()),
            LocationState::Disconnected
        );
    }

    #[test]
    fn reload_keeps_rows_until_new_rows_arrive() {
        let mock = MockBackend::phone();
        let storage = mock.storage_root();
        mock.file(&storage, "a.txt", b"a");
        let mut worker = worker_with(&mock);
        worker.request_directory(&storage.key());
        worker.poll();
        mock.file(&storage, "b.txt", b"b");
        assert!(worker.reload(&storage.key()));
        let updates = worker.poll();
        assert!(matches!(
            updates.first(),
            Some(PortableUpdate::Directory { replace: true, .. })
        ));
        assert_eq!(
            worker
                .cached_directory(&storage.key())
                .unwrap()
                .entries
                .len(),
            2
        );
    }

    #[test]
    fn stale_discovery_is_ignored_and_device_removal_evicts_its_directory_cache() {
        let mock = MockBackend::phone();
        let mut worker = worker_with(&mock);
        let root = mock.device_root();
        let key = root.key();
        worker.request_directory(&key);
        worker.poll();
        assert!(worker.cached_directory(&key).is_some());

        // A response from a superseded discovery is ignored.
        worker.pending_discovery = Some(99);
        worker
            .inline_tx
            .send(Response::Devices {
                generation: 98,
                result: Ok(Vec::new()),
            })
            .unwrap();
        assert!(worker.poll().is_empty());
        assert_eq!(worker.devices()[0].id, root.device_id);

        worker
            .inline_tx
            .send(Response::Devices {
                generation: 99,
                result: Ok(vec![PortableDevice {
                    id: "new-device".into(),
                    name: "New phone".into(),
                    manufacturer: None,
                    kind: super::DeviceKind::Portable,
                }]),
            })
            .unwrap();
        assert!(matches!(
            worker.poll().as_slice(),
            [PortableUpdate::Devices(Ok(devices))] if devices[0].id == "new-device"
        ));
        assert!(worker.cached_directory(&key).is_none());
        assert!(worker.directory_order.is_empty());
    }
}

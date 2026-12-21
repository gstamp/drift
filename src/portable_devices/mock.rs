//! An in-memory portable device for tests. It behaves like an Android phone
//! over MTP: one device, one storage, folders and files with object IDs, and
//! switches for the failures real devices produce (locked, unplugged
//! mid-transfer, read-only storage, missing commands).

use super::{
    DeviceCaps, PortableBackend, PortableDevice, PortableEntry, PortableError, PortableErrorKind,
    PortableItemRef, PortableRead, PortableSession, PortableWrite, StorageAccess, StorageInfo,
    LISTING_CHUNK,
};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::SystemTime;

pub const DEVICE_ID: &str =
    r"\\?\usb#vid_18d1&pid_4ee1#mock#{6ac27878-a6fa-4155-ba85-f98f491d4f33}";
pub const STORAGE_ID: &str = "s10001";

#[derive(Clone, Debug)]
pub struct MockObject {
    pub parent: String,
    pub name: String,
    pub folder: bool,
    pub data: Vec<u8>,
    pub modified: Option<SystemTime>,
}

struct State {
    device: PortableDevice,
    plugged: bool,
    locked: bool,
    objects: BTreeMap<String, MockObject>,
    next_id: u64,
    fail_open: Option<String>,
    /// Bytes that may still move before the device "disconnects".
    bytes_until_disconnect: Option<u64>,
    access: StorageAccess,
    caps: DeviceCaps,
    copy_not_supported: bool,
    rename_supported: bool,
    capacity: u64,
    max_object_size: Option<u64>,
    /// Abandoned writes, so tests can assert nothing was left behind.
    reverted: usize,
    /// Folder listings served, to catch work that relists per item.
    listings: usize,
    /// Changed folders noted by work on this device, so each test window
    /// reloads only its own.
    changed: Vec<String>,
}

#[derive(Clone)]
pub struct MockBackend(Arc<Mutex<State>>);

impl MockBackend {
    /// "Pixel 9a" with one empty "Internal shared storage".
    pub fn phone() -> Self {
        let mut objects = BTreeMap::new();
        objects.insert(
            STORAGE_ID.to_string(),
            MockObject {
                parent: "DEVICE".into(),
                name: "Internal shared storage".into(),
                folder: true,
                data: Vec::new(),
                modified: None,
            },
        );
        Self(Arc::new(Mutex::new(State {
            device: PortableDevice {
                id: DEVICE_ID.into(),
                name: "Pixel 9a".into(),
                manufacturer: Some("Google".into()),
                kind: super::DeviceKind::Portable,
            },
            plugged: true,
            locked: false,
            objects,
            next_id: 1,
            fail_open: None,
            bytes_until_disconnect: None,
            access: StorageAccess::ReadWrite,
            caps: DeviceCaps {
                move_objects: true,
                copy_objects: false,
                recursive_delete: true,
            },
            copy_not_supported: false,
            rename_supported: true,
            capacity: 128 * 1024 * 1024 * 1024,
            max_object_size: None,
            reverted: 0,
            listings: 0,
            changed: Vec::new(),
        })))
    }

    /// A server account ("dav:") over the same in-memory store, for UI paths
    /// that branch on server device IDs without HTTP.
    pub fn nextcloud() -> Self {
        Self::nextcloud_named("dav:mock", "Home cloud")
    }

    /// A second server account with its own device ID, for moves between
    /// server accounts.
    pub fn nextcloud_named(id: &str, name: &str) -> Self {
        let mock = Self::phone();
        {
            let mut state = mock.state();
            state.device = PortableDevice {
                id: id.into(),
                name: name.into(),
                manufacturer: None,
                kind: super::DeviceKind::Nextcloud,
            };
        }
        mock
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn device(&self) -> PortableDevice {
        self.state().device.clone()
    }

    pub fn device_root(&self) -> PortableItemRef {
        self.device().root()
    }

    pub fn storage_root(&self) -> PortableItemRef {
        self.device_root()
            .child(STORAGE_ID, "Internal shared storage")
    }

    fn insert(&self, parent: &PortableItemRef, name: &str, object: MockObject) -> PortableItemRef {
        let mut state = self.state();
        let id = format!("o{:05}", state.next_id);
        state.next_id += 1;
        state.objects.insert(
            id.clone(),
            MockObject {
                parent: parent.object_id.clone(),
                name: name.into(),
                ..object
            },
        );
        parent.child(id, name)
    }

    pub fn folder(&self, parent: &PortableItemRef, name: &str) -> PortableItemRef {
        self.insert(
            parent,
            name,
            MockObject {
                parent: String::new(),
                name: String::new(),
                folder: true,
                data: Vec::new(),
                modified: None,
            },
        )
    }

    pub fn file(&self, parent: &PortableItemRef, name: &str, data: &[u8]) -> PortableItemRef {
        self.insert(
            parent,
            name,
            MockObject {
                parent: String::new(),
                name: String::new(),
                folder: false,
                data: data.to_vec(),
                modified: Some(
                    std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_600_000_000),
                ),
            },
        )
    }

    /// Child names of `parent`, sorted.
    pub fn names(&self, parent: &PortableItemRef) -> Vec<String> {
        let mut names: Vec<String> = self
            .state()
            .objects
            .values()
            .filter(|object| object.parent == parent.object_id)
            .map(|object| object.name.clone())
            .collect();
        names.sort();
        names
    }

    pub fn child(&self, parent: &PortableItemRef, name: &str) -> Option<PortableItemRef> {
        self.state()
            .objects
            .iter()
            .find(|(_, object)| object.parent == parent.object_id && object.name == name)
            .map(|(id, object)| parent.child(id.clone(), object.name.clone()))
    }

    pub fn data(&self, item: &PortableItemRef) -> Option<Vec<u8>> {
        self.state()
            .objects
            .get(&item.object_id)
            .map(|object| object.data.clone())
    }

    pub fn is_folder(&self, item: &PortableItemRef) -> bool {
        self.state()
            .objects
            .get(&item.object_id)
            .is_some_and(|object| object.folder)
    }

    pub fn exists(&self, item: &PortableItemRef) -> bool {
        self.state().objects.contains_key(&item.object_id)
    }

    pub fn listings(&self) -> usize {
        self.state().listings
    }

    pub fn reverted(&self) -> usize {
        self.state().reverted
    }

    pub fn set_locked(&self, locked: bool) {
        self.state().locked = locked;
    }

    pub fn unplug(&self) {
        self.state().plugged = false;
    }

    pub fn plug_in(&self) {
        let mut state = self.state();
        state.plugged = true;
        state.bytes_until_disconnect = None;
    }

    pub fn fail_next_open(&self, message: &str) {
        self.state().fail_open = Some(message.into());
    }

    /// Unplug once `bytes` more bytes have been read or written.
    pub fn disconnect_after_bytes(&self, bytes: u64) {
        self.state().bytes_until_disconnect = Some(bytes);
    }

    pub fn set_access(&self, access: StorageAccess) {
        self.state().access = access;
    }

    pub fn set_caps(&self, caps: DeviceCaps) {
        self.state().caps = caps;
    }

    pub fn set_copy_not_supported(&self, unsupported: bool) {
        self.state().copy_not_supported = unsupported;
    }

    pub fn set_rename_supported(&self, supported: bool) {
        self.state().rename_supported = supported;
    }

    pub fn set_capacity(&self, capacity: u64) {
        self.state().capacity = capacity;
    }

    pub fn set_max_object_size(&self, size: Option<u64>) {
        self.state().max_object_size = size;
    }

    fn used_bytes(state: &State) -> u64 {
        state
            .objects
            .values()
            .map(|object| object.data.len() as u64)
            .sum()
    }
}

impl PortableBackend for MockBackend {
    fn note_changed(&self, folder: &PortableItemRef) {
        let key = folder.key();
        let mut state = self.state();
        if !state.changed.contains(&key) {
            state.changed.push(key);
        }
    }

    fn take_changed(&self) -> Vec<String> {
        std::mem::take(&mut self.state().changed)
    }

    fn discover(&self) -> Result<Vec<PortableDevice>, PortableError> {
        let state = self.state();
        Ok(if state.plugged {
            vec![state.device.clone()]
        } else {
            Vec::new()
        })
    }

    fn open(&self, device_id: &str) -> Result<Box<dyn PortableSession>, PortableError> {
        let mut state = self.state();
        if let Some(message) = state.fail_open.take() {
            return Err(PortableError::new(PortableErrorKind::AccessDenied, message));
        }
        if !state.plugged || state.device.id != device_id {
            return Err(PortableError::disconnected());
        }
        Ok(Box::new(MockSession(self.clone())))
    }
}

struct MockSession(MockBackend);

impl MockSession {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.state()
    }

    fn connected(state: &State) -> Result<(), PortableError> {
        if state.plugged {
            Ok(())
        } else {
            Err(PortableError::disconnected())
        }
    }

    fn writable(state: &State) -> Result<(), PortableError> {
        Self::connected(state)?;
        if state.access == StorageAccess::ReadWrite {
            Ok(())
        } else {
            Err(PortableError::new(
                PortableErrorKind::AccessDenied,
                "The storage is read-only",
            ))
        }
    }

    fn spend(state: &mut State, bytes: usize) -> Result<(), PortableError> {
        if let Some(left) = state.bytes_until_disconnect.as_mut() {
            if *left < bytes as u64 {
                state.plugged = false;
                return Err(PortableError::disconnected());
            }
            *left -= bytes as u64;
        }
        Ok(())
    }
}

impl PortableSession for MockSession {
    fn list(
        &mut self,
        parent: &str,
        on_chunk: &mut dyn FnMut(Vec<PortableEntry>),
    ) -> Result<(), PortableError> {
        let entries: Vec<PortableEntry> = {
            let mut state = self.state();
            state.listings += 1;
            Self::connected(&state)?;
            if parent == "DEVICE" && state.locked {
                Vec::new()
            } else {
                if parent != "DEVICE" && !state.objects.contains_key(parent) {
                    return Err(PortableError::new(
                        PortableErrorKind::NotFound,
                        "The folder no longer exists",
                    ));
                }
                state
                    .objects
                    .iter()
                    .filter(|(_, object)| object.parent == parent)
                    .map(|(id, object)| PortableEntry {
                        object_id: id.clone(),
                        name: object.name.clone(),
                        is_folder: object.folder,
                        size: (!object.folder).then_some(object.data.len() as u64),
                        kind: if parent == "DEVICE" {
                            "Device Storage".into()
                        } else if object.folder {
                            "Folder".into()
                        } else {
                            "File".into()
                        },
                        modified: object.modified,
                    })
                    .collect()
            }
        };
        let mut entries = entries.into_iter().peekable();
        while entries.peek().is_some() {
            on_chunk(entries.by_ref().take(LISTING_CHUNK).collect());
        }
        Ok(())
    }

    fn storage_info(&mut self, _storage_object_id: &str) -> Result<StorageInfo, PortableError> {
        let state = self.state();
        Self::connected(&state)?;
        let used = MockBackend::used_bytes(&state);
        Ok(StorageInfo {
            access: state.access,
            capacity: Some(state.capacity),
            free_bytes: Some(state.capacity.saturating_sub(used)),
            max_object_size: state.max_object_size,
        })
    }

    fn caps(&mut self) -> DeviceCaps {
        self.state().caps
    }

    fn read(&mut self, object_id: &str) -> Result<Box<dyn PortableRead + '_>, PortableError> {
        let state = self.state();
        Self::connected(&state)?;
        let object = state
            .objects
            .get(object_id)
            .filter(|object| !object.folder)
            .ok_or_else(|| PortableError::new(PortableErrorKind::NotFound, "No such file"))?;
        let data = object.data.clone();
        drop(state);
        Ok(Box::new(MockReader {
            backend: self.0.clone(),
            data,
            offset: 0,
        }))
    }

    fn create_file(
        &mut self,
        parent: &str,
        name: &str,
        size: u64,
    ) -> Result<Box<dyn PortableWrite + '_>, PortableError> {
        let state = self.state();
        Self::writable(&state)?;
        if state.max_object_size.is_some_and(|max| size > max) {
            return Err(PortableError::new(
                PortableErrorKind::Full,
                "The file is too large for this storage",
            ));
        }
        if MockBackend::used_bytes(&state) + size > state.capacity {
            return Err(PortableError::new(
                PortableErrorKind::Full,
                "There is not enough space on the device",
            ));
        }
        drop(state);
        Ok(Box::new(MockWriter {
            backend: self.0.clone(),
            parent: parent.into(),
            name: name.into(),
            size,
            data: Vec::new(),
        }))
    }

    fn create_folder(&mut self, parent: &str, name: &str) -> Result<String, PortableError> {
        let mut state = self.state();
        Self::writable(&state)?;
        let id = format!("o{:05}", state.next_id);
        state.next_id += 1;
        state.objects.insert(
            id.clone(),
            MockObject {
                parent: parent.into(),
                name: name.into(),
                folder: true,
                data: Vec::new(),
                modified: Some(SystemTime::now()),
            },
        );
        Ok(id)
    }

    fn delete(&mut self, object_id: &str, recursive: bool) -> Result<(), PortableError> {
        let mut state = self.state();
        Self::connected(&state)?;
        if state.access == StorageAccess::ReadOnly {
            return Err(PortableError::new(
                PortableErrorKind::AccessDenied,
                "The storage is read-only",
            ));
        }
        if !state.objects.contains_key(object_id) {
            return Err(PortableError::new(
                PortableErrorKind::NotFound,
                "No such item",
            ));
        }
        let has_children = state
            .objects
            .values()
            .any(|object| object.parent == object_id);
        if has_children && (!recursive || !state.caps.recursive_delete) {
            return Err(PortableError::new(
                PortableErrorKind::NotSupported,
                "The folder is not empty",
            ));
        }
        let mut doomed = vec![object_id.to_string()];
        let mut index = 0;
        while index < doomed.len() {
            let parent = doomed[index].clone();
            doomed.extend(
                state
                    .objects
                    .iter()
                    .filter(|(_, object)| object.parent == parent)
                    .map(|(id, _)| id.clone()),
            );
            index += 1;
        }
        for id in doomed {
            state.objects.remove(&id);
        }
        Ok(())
    }

    fn rename(&mut self, object_id: &str, name: &str) -> Result<String, PortableError> {
        let mut state = self.state();
        Self::writable(&state)?;
        if !state.rename_supported {
            return Err(PortableError::new(
                PortableErrorKind::NotSupported,
                "This device cannot rename items",
            ));
        }
        let object = state
            .objects
            .get_mut(object_id)
            .ok_or_else(|| PortableError::new(PortableErrorKind::NotFound, "No such item"))?;
        object.name = name.into();
        Ok(object_id.to_string())
    }

    fn move_object(&mut self, object_id: &str, destination: &str) -> Result<String, PortableError> {
        let mut state = self.state();
        Self::writable(&state)?;
        if !state.caps.move_objects {
            return Err(PortableError::new(
                PortableErrorKind::NotSupported,
                "This device cannot move items",
            ));
        }
        let object = state
            .objects
            .get_mut(object_id)
            .ok_or_else(|| PortableError::new(PortableErrorKind::NotFound, "No such item"))?;
        object.parent = destination.into();
        Ok(object_id.to_string())
    }

    fn copy_object(&mut self, object_id: &str, destination: &str) -> Result<String, PortableError> {
        let name = {
            let state = self.state();
            state
                .objects
                .get(object_id)
                .map(|object| object.name.clone())
                .ok_or_else(|| PortableError::new(PortableErrorKind::NotFound, "No such item"))?
        };
        self.copy_object_as(object_id, destination, &name)
    }

    fn file_size(&mut self, object_id: &str) -> Result<Option<u64>, PortableError> {
        let state = self.state();
        Self::connected(&state)?;
        let object = state
            .objects
            .get(object_id)
            .ok_or_else(|| PortableError::new(PortableErrorKind::NotFound, "No such item"))?;
        Ok((!object.folder).then_some(object.data.len() as u64))
    }

    fn copy_object_as(
        &mut self,
        object_id: &str,
        destination: &str,
        name: &str,
    ) -> Result<String, PortableError> {
        let mut state = self.state();
        Self::connected(&state)?;
        Self::writable(&state)?;
        if !state.caps.copy_objects || state.copy_not_supported {
            return Err(PortableError::new(
                PortableErrorKind::NotSupported,
                "This device cannot copy items",
            ));
        }
        let source = state
            .objects
            .get(object_id)
            .cloned()
            .ok_or_else(|| PortableError::new(PortableErrorKind::NotFound, "No such item"))?;
        if destination != "DEVICE"
            && !state
                .objects
                .get(destination)
                .is_some_and(|object| object.folder)
        {
            return Err(PortableError::new(
                PortableErrorKind::NotFound,
                "The destination folder no longer exists",
            ));
        }
        if state.objects.values().any(|object| {
            object.parent == destination
                && (object.name.eq_ignore_ascii_case(name)
                    || object.name.to_lowercase() == name.to_lowercase())
        }) {
            return Err(PortableError::other(format!(
                "{name} already exists in that folder"
            )));
        }
        let snapshot = state.objects.clone();
        let root_id = format!("o{:05}", state.next_id);
        state.next_id += 1;
        state.objects.insert(
            root_id.clone(),
            MockObject {
                parent: destination.into(),
                name: name.into(),
                folder: source.folder,
                data: source.data.clone(),
                modified: source.modified,
            },
        );
        let mut queue = vec![(object_id.to_string(), root_id.clone())];
        let mut index = 0;
        while index < queue.len() {
            let (old_id, new_id) = queue[index].clone();
            index += 1;
            for (child_old_id, child) in snapshot
                .iter()
                .filter(|(_, object)| object.parent == old_id)
            {
                let child_new_id = format!("o{:05}", state.next_id);
                state.next_id += 1;
                state.objects.insert(
                    child_new_id.clone(),
                    MockObject {
                        parent: new_id.clone(),
                        name: child.name.clone(),
                        folder: child.folder,
                        data: child.data.clone(),
                        modified: child.modified,
                    },
                );
                queue.push((child_old_id.clone(), child_new_id));
            }
        }
        Ok(root_id)
    }
}

struct MockReader {
    backend: MockBackend,
    data: Vec<u8>,
    offset: usize,
}

impl PortableRead for MockReader {
    fn read_chunk(&mut self, buffer: &mut [u8]) -> Result<usize, PortableError> {
        let count = buffer.len().min(self.data.len() - self.offset);
        {
            let mut state = self.backend.state();
            MockSession::connected(&state)?;
            MockSession::spend(&mut state, count)?;
        }
        buffer[..count].copy_from_slice(&self.data[self.offset..self.offset + count]);
        self.offset += count;
        Ok(count)
    }

    fn chunk_size(&self) -> usize {
        4
    }
}

struct MockWriter {
    backend: MockBackend,
    parent: String,
    name: String,
    size: u64,
    data: Vec<u8>,
}

impl PortableWrite for MockWriter {
    fn write_chunk(&mut self, data: &[u8]) -> Result<(), PortableError> {
        let mut state = self.backend.state();
        MockSession::connected(&state)?;
        MockSession::spend(&mut state, data.len())?;
        self.data.extend_from_slice(data);
        Ok(())
    }

    fn chunk_size(&self) -> usize {
        4
    }

    fn commit(self: Box<Self>) -> Result<String, PortableError> {
        let mut state = self.backend.state();
        MockSession::connected(&state)?;
        if self.data.len() as u64 != self.size {
            return Err(PortableError::other("The written size does not match"));
        }
        let id = format!("o{:05}", state.next_id);
        state.next_id += 1;
        state.objects.insert(
            id.clone(),
            MockObject {
                parent: self.parent,
                name: self.name,
                folder: false,
                data: self.data,
                modified: Some(SystemTime::now()),
            },
        );
        Ok(id)
    }

    fn revert(self: Box<Self>) {
        self.backend.state().reverted += 1;
    }
}

//! Locations state: the drive and network inventory, the mapped drives, the
//! portable device worker and its clipboard, and the cloud storage roots.

use crate::cloud_sync::CloudStorageRoot;
use crate::fs::{DriveInventory, NetworkDriveInfo, NetworkInventory, NetworkScan};
use crate::ids::IdGen;
use crate::portable_devices::{PortableBackend, PortableDeviceWorker};
use crate::portable_ui::{ClipboardGeneration, PortableClipboard};
use crate::FileEntry;
use std::collections::HashMap;
use std::sync::mpsc::Receiver;
use std::sync::Arc;

/// One finished network browse: which scan it was, whether it is the single
/// automatic re-run after a result missed a known share, and what it found.
pub(crate) struct NetworkShareScanResult {
    pub(crate) scan: NetworkScan,
    pub(crate) retried: bool,
    pub(crate) inventory: NetworkInventory,
}

pub(crate) struct Locations {
    pub(crate) drive_inventory: DriveInventory,
    pub(crate) network_shares: Vec<FileEntry>,
    pub(crate) network_drives: HashMap<char, NetworkDriveInfo>,
    /// The browse in flight, with its scan, and the channel that delivers it.
    pub(crate) network_share_rx: Option<(NetworkScan, Receiver<NetworkShareScanResult>)>,
    /// A full browse was started this window session. The full browse runs
    /// once per session, unless Refresh on This PC asks again.
    pub(crate) network_full_scan_started: bool,
    /// A full browse result has been applied. Later fast results then leave
    /// `network_shares` alone, so they cannot drop shares only the full walk found.
    pub(crate) network_full_scan_applied: bool,
    /// Mapped-drive labels and capacity, which arrive before the slower
    /// network browse in `network_share_rx`.
    pub(crate) mapped_drive_rx: Option<Receiver<Vec<NetworkDriveInfo>>>,
    pub(crate) portable_device_worker: PortableDeviceWorker,
    /// The device backend the portable operations talk to (P3.4).
    pub(crate) devices: Arc<dyn PortableBackend>,
    /// Device items copied or cut in Drift.
    pub(crate) portable_clipboard: Option<PortableClipboard>,
    /// Issues the generation of each copy put on the device clipboard.
    pub(crate) clipboard_generations: IdGen<ClipboardGeneration>,
    pub(crate) cloud_storage_roots: Vec<CloudStorageRoot>,
    pub(crate) cloud_storage_roots_rx: Option<Receiver<Vec<CloudStorageRoot>>>,
}

impl Locations {
    pub(crate) fn new(
        drive_inventory: DriveInventory,
        network_shares: Vec<FileEntry>,
        portable_device_worker: PortableDeviceWorker,
        devices: Arc<dyn PortableBackend>,
        cloud_storage_roots_rx: Option<Receiver<Vec<CloudStorageRoot>>>,
    ) -> Self {
        Self {
            drive_inventory,
            network_shares,
            network_drives: HashMap::new(),
            network_share_rx: None,
            network_full_scan_started: false,
            network_full_scan_applied: false,
            mapped_drive_rx: None,
            portable_device_worker,
            devices,
            portable_clipboard: None,
            clipboard_generations: IdGen::new(),
            cloud_storage_roots: Vec::new(),
            cloud_storage_roots_rx,
        }
    }
}

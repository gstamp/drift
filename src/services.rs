//! The services the app runs on, built once and handed to `Drift` (P3.1).

use std::sync::Arc;

use crate::clock::{Clock, SystemClock};
use crate::config::ConfigStore;
use crate::fs::{FsBackend, RealBackend};
use crate::portable_devices::{self, PortableBackend};

/// Everything `Drift` reads from outside itself. Built by the composition root
/// and passed to `Drift::new`. Later P3 steps add fields as they land.
pub struct Services {
    /// The filesystem backend. P3.5 splits it into listing, invalidation and
    /// folder-size ports.
    pub backend: Box<dyn FsBackend>,
    pub clock: Arc<dyn Clock>,
    pub config: ConfigStore,
    /// The portable device backend (WPD on Windows). Handed to the device
    /// worker, previews and every portable operation (P3.4).
    pub devices: Arc<dyn PortableBackend>,
}

impl Services {
    /// The app's services: the real disk, the system clock and a config folder.
    /// This is the only place `RealBackend` is constructed.
    pub fn real(config: ConfigStore) -> Self {
        Self::with_backend(Box::new(RealBackend::new()), config)
    }

    /// The system clock and config folder with a chosen backend, for tests.
    pub fn with_backend(backend: Box<dyn FsBackend>, config: ConfigStore) -> Self {
        Self {
            backend,
            clock: Arc::new(SystemClock),
            config,
            devices: portable_devices::default_backend(),
        }
    }
}

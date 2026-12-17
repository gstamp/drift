//! The services the app runs on, built once and handed to `Drift` (P3.1).

use std::sync::Arc;

use crate::clock::{Clock, SystemClock};
use crate::config::ConfigStore;
use crate::fs::{FsBackend, RealBackend};
use crate::portable_devices::{self, routed::RoutedBackend, PortableBackend};
use crate::webdav::{self, accounts::AccountStore, manager::ServerManager};

/// Everything `Drift` reads from outside itself. Built by the composition root
/// and passed to `Drift::new`. Later P3 steps add fields as they land.
pub struct Services {
    /// The filesystem backend. P3.5 splits it into listing, invalidation and
    /// folder-size ports.
    pub backend: Box<dyn FsBackend>,
    pub clock: Arc<dyn Clock>,
    pub config: ConfigStore,
    /// The portable device backend: WPD devices on Windows plus WebDAV server
    /// accounts. Handed to the device worker, previews and every portable
    /// operation (P3.4).
    pub devices: Arc<dyn PortableBackend>,
    /// Adds, signs in to and removes server accounts. It shares the account
    /// list the WebDAV backend reads on each discovery, so a change shows on
    /// the next discovery.
    pub servers: Arc<ServerManager>,
}

impl Services {
    /// The app's services: the real disk, the system clock and a config folder.
    /// This is the only place `RealBackend` is constructed.
    ///
    /// Nothing here touches the network or reads the account list: the list
    /// is read on the device worker's first discovery.
    pub fn real(config: ConfigStore) -> Self {
        let server_accounts = AccountStore::new(config.server_accounts_path());
        let secrets = webdav::secrets::default_store();
        let server_backend = Arc::new(webdav::WebDavBackend::new(
            server_accounts.clone(),
            secrets.clone(),
        ));
        let devices = Arc::new(RoutedBackend::new(
            portable_devices::default_backend(),
            server_backend.clone(),
        ));
        Self {
            backend: Box::new(RealBackend::new()),
            clock: Arc::new(SystemClock),
            config,
            devices,
            servers: Arc::new(ServerManager::new(
                server_accounts,
                secrets,
                Some(server_backend),
            )),
        }
    }

    /// The system clock and config folder with a chosen backend, for tests.
    /// No server accounts.
    #[cfg(test)]
    pub fn with_backend(backend: Box<dyn FsBackend>, config: ConfigStore) -> Self {
        Self {
            backend,
            clock: Arc::new(SystemClock),
            config,
            devices: portable_devices::default_backend(),
            servers: Arc::new(ServerManager::new(
                AccountStore::in_memory(Vec::new()),
                Arc::new(webdav::secrets::MemorySecretStore::new()),
                None,
            )),
        }
    }
}

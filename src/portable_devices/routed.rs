//! One backend over two: phones and cameras (WPD) and server accounts
//! (WebDAV). Device IDs that start with `dav:` belong to the servers.

use std::sync::{Arc, Mutex};

use super::{PortableBackend, PortableDevice, PortableError, PortableItemRef, PortableSession};
use crate::webdav::is_server_device;

pub struct RoutedBackend {
    devices: Arc<dyn PortableBackend>,
    servers: Arc<dyn PortableBackend>,
    /// The last device list a scan returned, reused when a scan fails.
    last_devices: Mutex<Option<Vec<PortableDevice>>>,
}

impl RoutedBackend {
    pub fn new(devices: Arc<dyn PortableBackend>, servers: Arc<dyn PortableBackend>) -> Self {
        Self {
            devices,
            servers,
            last_devices: Mutex::new(None),
        }
    }

    fn owner(&self, device_id: &str) -> &dyn PortableBackend {
        if is_server_device(device_id) {
            self.servers.as_ref()
        } else {
            self.devices.as_ref()
        }
    }
}

impl PortableBackend for RoutedBackend {
    /// Attached devices, then server accounts. Server discovery only reads
    /// the account list, so a failed device scan must not hide the servers:
    /// the devices from the last good scan stand in, or none if there was
    /// none. The scan fails only when both sides fail.
    fn discover(&self) -> Result<Vec<PortableDevice>, PortableError> {
        let devices = self.devices.discover();
        let servers = self.servers.discover();
        let mut last = self
            .last_devices
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let devices = match devices {
            Ok(devices) => {
                *last = Some(devices.clone());
                devices
            }
            Err(error) => match (&*last, &servers) {
                (Some(devices), _) => devices.clone(),
                (None, Ok(_)) => Vec::new(),
                (None, Err(_)) => return Err(error),
            },
        };
        let mut all = devices;
        all.extend(servers?);
        Ok(all)
    }

    fn open(&self, device_id: &str) -> Result<Box<dyn PortableSession>, PortableError> {
        self.owner(device_id).open(device_id)
    }

    fn note_changed(&self, folder: &PortableItemRef) {
        self.owner(&folder.device_id).note_changed(folder);
    }

    fn take_changed(&self) -> Vec<String> {
        let mut changed = self.devices.take_changed();
        for key in self.servers.take_changed() {
            if !changed.contains(&key) {
                changed.push(key);
            }
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::portable_devices::DeviceKind;
    use std::sync::atomic::{AtomicBool, Ordering};

    struct Fixed {
        device: PortableDevice,
        fail: AtomicBool,
    }

    impl Fixed {
        fn new(id: &str, kind: DeviceKind) -> Arc<Self> {
            Arc::new(Self {
                device: PortableDevice {
                    id: id.into(),
                    name: id.into(),
                    manufacturer: None,
                    kind,
                },
                fail: AtomicBool::new(false),
            })
        }
    }

    impl PortableBackend for Fixed {
        fn discover(&self) -> Result<Vec<PortableDevice>, PortableError> {
            if self.fail.load(Ordering::SeqCst) {
                Err(PortableError::other("WPD is unavailable"))
            } else {
                Ok(vec![self.device.clone()])
            }
        }

        fn open(&self, _device_id: &str) -> Result<Box<dyn PortableSession>, PortableError> {
            Err(PortableError::disconnected())
        }
    }

    fn ids(devices: &[PortableDevice]) -> Vec<&str> {
        devices.iter().map(|device| device.id.as_str()).collect()
    }

    #[test]
    fn a_failed_device_scan_keeps_the_servers_and_the_last_devices() {
        let phones = Fixed::new("phone", DeviceKind::Portable);
        let servers = Fixed::new("dav:a", DeviceKind::Nextcloud);
        let routed = RoutedBackend::new(phones.clone(), servers.clone());

        phones.fail.store(true, Ordering::SeqCst);
        assert_eq!(ids(&routed.discover().unwrap()), ["dav:a"]);

        phones.fail.store(false, Ordering::SeqCst);
        assert_eq!(ids(&routed.discover().unwrap()), ["phone", "dav:a"]);

        phones.fail.store(true, Ordering::SeqCst);
        assert_eq!(ids(&routed.discover().unwrap()), ["phone", "dav:a"]);

        servers.fail.store(true, Ordering::SeqCst);
        assert!(routed.discover().is_err());
    }
}

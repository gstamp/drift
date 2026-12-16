//! Directory notifications live on one worker. Idle local folders do not need
//! repeated enumeration; unavailable and remote folders retain polling fallback.
use crate::clock::Clock;
use crate::{archives, DirectoryStamp};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

type Snapshots = Vec<(PathBuf, DirectoryStamp)>;

/// Starts the watch worker. Its rescan timers read `clock`, so the app's
/// clock (and a test's) decides when a folder is due.
pub fn start(clock: Arc<dyn Clock>) -> (Sender<Vec<PathBuf>>, Receiver<Snapshots>) {
    let (request_tx, request_rx) = mpsc::channel::<Vec<PathBuf>>();
    let (result_tx, result_rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut monitor = Monitor::new(clock);
        while let Ok(paths) = request_rx.recv() {
            if result_tx.send(monitor.poll(&paths)).is_err() {
                break;
            }
        }
    });
    (request_tx, result_rx)
}

struct Monitor {
    watches: HashMap<PathBuf, Watch>,
    clock: Arc<dyn Clock>,
}

impl Monitor {
    fn new(clock: Arc<dyn Clock>) -> Self {
        Self {
            watches: HashMap::new(),
            clock,
        }
    }

    fn poll(&mut self, paths: &[PathBuf]) -> Snapshots {
        let retained: HashSet<_> = paths.iter().collect();
        let now = self.clock.now();
        self.watches.retain(|path, _| retained.contains(path));
        paths
            .iter()
            .filter_map(|path| {
                let watch = self
                    .watches
                    .entry(path.clone())
                    .or_insert_with(|| Watch::new(path, now));
                watch
                    .changed(path, now)
                    .then(|| (path.clone(), directory_stamp(path)))
            })
            .collect()
    }
}

struct Watch {
    notification: Option<Notification>,
    next_scan: Instant,
    available: bool,
}

impl Watch {
    fn new(path: &Path, now: Instant) -> Self {
        Self {
            notification: Notification::new(path),
            next_scan: now,
            available: true,
        }
    }

    fn changed(&mut self, path: &Path, now: Instant) -> bool {
        // Notifications do not cover changes to the watched directory itself.
        let available = path.is_dir();
        let availability_changed = available != self.available;
        self.available = available;
        let notified = match self.notification.as_mut().map(Notification::changed) {
            Some(Ok(changed)) => changed,
            Some(Err(())) => {
                self.notification = None;
                true
            }
            None => false,
        };
        if notified || availability_changed || now >= self.next_scan {
            if !available {
                self.notification = None;
            } else if self.notification.is_none() {
                self.notification = Notification::new(path);
            }
            self.next_scan = now
                + if self.notification.is_some() {
                    Duration::from_secs(30)
                } else {
                    Duration::from_secs(1)
                };
            true
        } else {
            false
        }
    }
}

#[cfg(windows)]
struct Notification(windows_sys::Win32::Foundation::HANDLE);

#[cfg(windows)]
impl Notification {
    fn new(path: &Path) -> Option<Self> {
        use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
        use windows_sys::Win32::Storage::FileSystem::*;
        // Remote file systems may accept a watch but never signal it. Keep the
        // one-second fallback for UNC and mapped network locations.
        if crate::fs::volume::is_network_location(path) {
            return None;
        }
        let wide = crate::fs::native_path::windows_api_path(path).ok()?;
        // SAFETY: wide is NUL-terminated and lives for the call. The handle is checked against INVALID_HANDLE_VALUE and null before it is kept.
        let handle = unsafe {
            FindFirstChangeNotificationW(
                wide.as_ptr(),
                0,
                FILE_NOTIFY_CHANGE_FILE_NAME
                    | FILE_NOTIFY_CHANGE_DIR_NAME
                    | FILE_NOTIFY_CHANGE_SIZE
                    | FILE_NOTIFY_CHANGE_LAST_WRITE
                    | FILE_NOTIFY_CHANGE_ATTRIBUTES,
            )
        };
        (handle != INVALID_HANDLE_VALUE && !handle.is_null()).then_some(Self(handle))
    }

    fn changed(&mut self) -> Result<bool, ()> {
        use windows_sys::Win32::Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT};
        use windows_sys::Win32::Storage::FileSystem::FindNextChangeNotification;
        use windows_sys::Win32::System::Threading::WaitForSingleObject;
        // SAFETY: self.0 is the change-notification handle this struct owns. The wait takes a zero timeout and no pointers.
        match unsafe { WaitForSingleObject(self.0, 0) } {
            WAIT_OBJECT_0 => {
                // Rearm before enumeration, so writes during enumeration signal
                // another refresh rather than getting lost.
                // SAFETY: self.0 is the live change-notification handle. It is rearmed before enumeration, as the comment above says.
                if unsafe { FindNextChangeNotification(self.0) } == 0 {
                    Err(())
                } else {
                    Ok(true)
                }
            }
            WAIT_TIMEOUT => Ok(false),
            _ => Err(()),
        }
    }
}

#[cfg(windows)]
impl Drop for Notification {
    fn drop(&mut self) {
        // SAFETY: self.0 is the notification handle this struct owns, closed once here.
        unsafe {
            windows_sys::Win32::Storage::FileSystem::FindCloseChangeNotification(self.0);
        }
    }
}

#[cfg(not(windows))]
struct Notification;
#[cfg(not(windows))]
impl Notification {
    fn new(_: &Path) -> Option<Self> {
        None
    }
    fn changed(&mut self) -> Result<bool, ()> {
        Ok(false)
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::clock::SystemClock;

    #[test]
    fn idle_watch_skips_enumeration_and_reports_content_and_availability_changes() {
        let root = crate::test_support::TestPath::new(std::env::temp_dir().join(format!(
            "drift-watch-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        )));
        std::fs::create_dir(&root).unwrap();
        let file = root.join("same.txt");
        std::fs::write(&file, "before").unwrap();
        let mut monitor = Monitor::new(Arc::new(SystemClock));
        let paths = [root.to_path_buf()];
        assert_eq!(monitor.poll(&paths).len(), 1);
        assert!(monitor.watches[root.path()].notification.is_some());
        assert!(
            monitor.poll(&paths).is_empty(),
            "idle local directory must not be enumerated"
        );
        std::fs::write(&file, "after!").unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while monitor.poll(&paths).is_empty() {
            assert!(Instant::now() < deadline, "in-place write was not reported");
            std::thread::sleep(Duration::from_millis(10));
        }
        monitor.poll(&[]);
        assert!(
            monitor.watches.is_empty(),
            "closed tabs must release watches"
        );
        std::fs::remove_file(file).unwrap();
        std::fs::remove_dir(&root).unwrap();
        assert!(matches!(
            monitor.poll(&paths)[0].1,
            DirectoryStamp::Unavailable(_)
        ));
        std::fs::create_dir(&root).unwrap();
        assert!(matches!(
            monitor.poll(&paths)[0].1,
            DirectoryStamp::Readable(_)
        ));
        drop(monitor);
        std::fs::remove_dir(root).unwrap();
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DirectoryEntryStamp {
    name: std::ffi::OsString,
    directory: bool,
    bytes: u64,
    modified: Option<SystemTime>,
    attributes: u32,
}

pub(crate) fn directory_stamp(path: &Path) -> DirectoryStamp {
    // A folder inside an archive changes exactly when the archive file does.
    if let Some(location) = archives::locate(path) {
        return match archives::archive_stamp(&location) {
            Ok((bytes, modified)) => {
                if !location.is_root() && !archives::folder_exists(path) {
                    return DirectoryStamp::Unavailable(std::io::ErrorKind::NotFound);
                }
                DirectoryStamp::Readable(vec![DirectoryEntryStamp {
                    name: location.archive.as_os_str().to_os_string(),
                    directory: false,
                    bytes,
                    modified,
                    attributes: 0,
                }])
            }
            Err(error) => DirectoryStamp::Unavailable(error.kind()),
        };
    }
    let entries = match std::fs::read_dir(path) {
        Ok(entries) => entries,
        Err(error) => return DirectoryStamp::Unavailable(error.kind()),
    };
    let mut stamp = Vec::new();
    for entry in entries.flatten() {
        let metadata = entry.metadata().ok();
        #[cfg(windows)]
        let attributes = {
            use std::os::windows::fs::MetadataExt;
            metadata.as_ref().map_or(0, MetadataExt::file_attributes)
        };
        #[cfg(not(windows))]
        let attributes = 0;
        stamp.push(DirectoryEntryStamp {
            name: entry.file_name(),
            directory: metadata.as_ref().is_some_and(|metadata| metadata.is_dir()),
            bytes: metadata.as_ref().map_or(0, std::fs::Metadata::len),
            modified: metadata.and_then(|metadata| metadata.modified().ok()),
            attributes,
        });
    }
    stamp.sort_by(|a, b| a.name.cmp(&b.name));
    DirectoryStamp::Readable(stamp)
}

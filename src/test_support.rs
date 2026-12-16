//! Test-only helpers shared across the crate.

use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// A scratch file or folder that a test writes under the temp directory.
///
/// Dropping the guard removes the path. Drop also runs while a test panics,
/// so a failing test does not leave its files behind.
#[derive(Debug)]
pub(crate) struct TestPath(PathBuf);

impl TestPath {
    /// Claims `path` for one test. A file or folder left there by an earlier
    /// run is cleared first. Nothing is created.
    pub(crate) fn new(path: PathBuf) -> Self {
        remove_path(&path);
        Self(path)
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0
    }

    /// Switches to the long-name form of the path (`SAMPLE~1` becomes
    /// `sample`). The path must exist. The guard still removes it.
    pub(crate) fn into_long_path(mut self) -> Self {
        self.0 = crate::fs::long_path_for(&self.0);
        self
    }
}

impl Deref for TestPath {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<Path> for TestPath {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl Drop for TestPath {
    fn drop(&mut self) {
        // Windows can keep a handle to a file or folder for a moment after a
        // window or directory watcher closes, so retry briefly before giving up.
        for _ in 0..50 {
            if !self.0.exists() || remove_path_ok(&self.0) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

fn remove_path(path: &Path) {
    let _ = remove_path_ok(path);
}

fn remove_path_ok(path: &Path) -> bool {
    if path.is_dir() {
        std::fs::remove_dir_all(path).is_ok()
    } else {
        std::fs::remove_file(path).is_ok()
    }
}

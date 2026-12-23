//! Real filesystem backend for Drift (plan claim 1).
//!
//! [`FsBackend`] hides folder reads behind one trait so tests can swap in
//! [`MockBackend`]. [`RealBackend`] reads the live disk with `std::fs`,
//! caches listings in [`DirCache`], and resolves recursive folder stats on a
//! small background worker pool. UI rows stay [`crate::FileEntry`]; this module
//! maps metadata to them.

use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::OsString;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::thread;

use crate::worker::Worker;
use crate::FileEntry;

mod directory;
pub mod error;
mod file_name;
mod format;
pub(crate) mod native_path;
mod recycle_bin;
pub(crate) mod volume;
pub(crate) use directory::apply_folder_totals;
use directory::open_dir_reader;
pub use directory::{RealBackend, SizeUpdate};
pub use error::FsError;
pub(crate) use file_name::validate_file_name;
pub(crate) use format::local_date;
pub use format::{format_count, format_filename_date, format_modified, format_size};
pub use recycle_bin::{
    empty_recycle_bin, is_recycle_bin_path, read_recycle_bin, recycle_bin_item_count,
    restore_recycle_bin_items, RECYCLE_BIN_PATH,
};

use native_path::{windows_api_path, windows_shell_path};
use volume::{drive_media, is_network_location, DriveMedia};

mod clipboard;
mod delete;
mod drives;
#[cfg(windows)]
mod fast_delete;
mod listing;
mod shell_ops;
mod shell_transfer;
mod shortcuts;
mod transfer;

pub use clipboard::*;
pub use delete::*;
pub use drives::*;
pub use listing::*;
pub use shell_ops::*;
use shell_transfer::*;
pub use shortcuts::*;
pub use transfer::*;

#[cfg(windows)]
mod shell_context_menu;

#[cfg(windows)]
fn path_error_to_windows(error: io::Error) -> windows::core::Error {
    let code = error
        .raw_os_error()
        .map_or(windows::core::HRESULT(0x8007_0057u32 as i32), |code| {
            windows::core::HRESULT::from_win32(code as u32)
        });
    windows::core::Error::new(code, error.to_string())
}

#[cfg(windows)]
fn shell_action_failure(action: &str, path: &Path) -> String {
    use std::os::windows::ffi::OsStrExt;

    let detail = if path.as_os_str().encode_wide().count() >= 260 {
        "; the Windows Shell or associated app may limit paths to 260 characters"
    } else {
        ""
    };
    format!("Windows could not {action} {}{detail}", path.display())
}

pub(crate) fn rename_paths_equal(left: &Path, right: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Globalization::{CompareStringOrdinal, CSTR_EQUAL};

        let left: Vec<u16> = left.as_os_str().encode_wide().collect();
        let right: Vec<u16> = right.as_os_str().encode_wide().collect();
        if left.len() > i32::MAX as usize || right.len() > i32::MAX as usize {
            return false;
        }
        // SAFETY: left and right are valid UTF-16 buffers that stay alive for the call. Their lengths were checked to fit in i32 above.
        unsafe {
            CompareStringOrdinal(
                left.as_ptr(),
                left.len() as i32,
                right.as_ptr(),
                right.len() as i32,
                1,
            ) == CSTR_EQUAL
        }
    }
    #[cfg(not(windows))]
    {
        left == right
    }
}

/// Rename without replacing a destination created after a preview or during a
/// rollback. Windows MoveFileW has the required no-replace behavior.
static NEXT_RENAME_STAGING_ID: AtomicU64 = AtomicU64::new(1);

#[cfg(windows)]
fn commit_case_only_rename(from: &Path, to: &Path) -> io::Result<()> {
    let parent = from.parent().unwrap_or_else(|| Path::new("."));
    let staging_dir = (0..32)
        .find_map(|_| {
            let id = NEXT_RENAME_STAGING_ID.fetch_add(1, Ordering::Relaxed);
            let candidate = parent.join(format!(".drift-rename-{}-{id:016x}", std::process::id()));
            match std::fs::create_dir(&candidate) {
                Ok(()) => Some(Ok(candidate)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => None,
                Err(error) => Some(Err(error)),
            }
        })
        .transpose()?
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::AlreadyExists,
                "could not create a temporary name for a case-only rename",
            )
        })?;
    let staged = staging_dir.join("item");
    if let Err(error) = move_no_replace(from, &staged) {
        let _ = std::fs::remove_dir(&staging_dir);
        return Err(error);
    }
    match move_no_replace(&staged, to) {
        Ok(()) => {
            let _ = std::fs::remove_dir(&staging_dir);
            Ok(())
        }
        Err(error) => match move_no_replace(&staged, from) {
            Ok(()) => {
                let _ = std::fs::remove_dir(&staging_dir);
                Err(error)
            }
            Err(rollback_error) => Err(io::Error::new(
                error.kind(),
                format!(
                    "case-only rename failed ({error}); restoring the original name failed ({rollback_error}); the item remains at {}",
                    staged.display()
                ),
            )),
        },
    }
}

pub(crate) fn rename_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    if crate::archives::is_member(from) || crate::archives::is_member(to) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            crate::archives::READ_ONLY_MESSAGE,
        ));
    }
    if from == to {
        return Ok(());
    }
    #[cfg(windows)]
    {
        if from != to && rename_paths_equal(from, to) {
            return commit_case_only_rename(from, to);
        }
        move_no_replace(from, to)
    }
    #[cfg(not(windows))]
    {
        move_no_replace(from, to)
    }
}

/// Waits between attempts when a move fails because another process briefly
/// holds a handle inside the item, such as an antivirus scan of a file that
/// was just written. About 300 ms in all before the error is reported.
#[cfg(windows)]
const TRANSIENT_MOVE_RETRY_MS: [u64; 4] = [20, 40, 80, 160];

/// Access denied (5) and sharing violation (32). Windows reports these for a
/// folder rename while a handle is open inside it, which clears on its own.
#[cfg(windows)]
fn is_transient_move_error(error: &io::Error) -> bool {
    matches!(error.raw_os_error(), Some(5) | Some(32))
}

pub(crate) fn move_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Storage::FileSystem::MoveFileW;
        let from = windows_api_path(from)?;
        let to = windows_api_path(to)?;
        let attempt = || {
            // SAFETY: from and to are NUL-terminated paths from windows_api_path, which outlive the call.
            if unsafe { MoveFileW(from.as_ptr(), to.as_ptr()) } != 0 {
                Ok(())
            } else {
                Err(io::Error::last_os_error())
            }
        };
        let mut result = attempt();
        for delay in TRANSIENT_MOVE_RETRY_MS {
            match &result {
                Err(error) if is_transient_move_error(error) => {
                    std::thread::sleep(std::time::Duration::from_millis(delay));
                    result = attempt();
                }
                _ => break,
            }
        }
        result
    }
    #[cfg(not(windows))]
    {
        if std::fs::symlink_metadata(to).is_ok() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "destination already exists",
            ));
        }
        std::fs::rename(from, to)
    }
}

pub(crate) fn stem_of(name: &str) -> &str {
    match name.rfind('.') {
        Some(i) if i > 0 => &name[..i],
        _ => name,
    }
}

pub(crate) fn ext_of(name: &str) -> &str {
    match name.rfind('.') {
        Some(i) if i > 0 => &name[i + 1..],
        _ => "",
    }
}

#[cfg(all(test, windows))]
mod move_retry_tests {
    use super::move_no_replace;
    use std::os::windows::fs::OpenOptionsExt;

    #[test]
    fn a_folder_rename_waits_out_a_brief_handle_inside_it() {
        let dir = crate::test_support::TestPath::new(
            std::env::temp_dir().join(format!("drift-move-retry-{}", std::process::id())),
        );
        let folder = dir.join("folder");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("child.txt"), "child").unwrap();
        // No sharing, as a scanner that opened the new file would hold it.
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(folder.join("child.txt"))
            .unwrap();
        let release = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(60));
            drop(held);
        });
        let result = move_no_replace(&folder, &dir.join("renamed"));
        release.join().unwrap();
        assert!(result.is_ok(), "{result:?}");
        assert!(dir.join("renamed/child.txt").exists());
    }
}

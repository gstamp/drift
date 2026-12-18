//! The Win32 calls behind Drift's own permanent delete: a large-fetch folder
//! listing and single-item removal. Paths are NUL-terminated UTF-16, usually
//! in the `\\?\` form so they may exceed MAX_PATH.

use std::io;

/// One folder entry, without `.` and `..`.
pub struct FoundEntry {
    pub name: Vec<u16>,
    pub attributes: u32,
    /// The reparse tag when the entry is a reparse point, else zero.
    pub reparse_tag: u32,
}

fn checked(path: &[u16]) -> io::Result<&[u16]> {
    if path.last() == Some(&0) {
        Ok(path)
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Windows path is not NUL-terminated",
        ))
    }
}

/// Every entry of the folder `dir`. A folder with no entries at all (a drive
/// root can be one) lists as empty.
pub fn list_dir(dir: &[u16]) -> io::Result<Vec<FoundEntry>> {
    use windows_sys::Win32::Foundation::{
        GetLastError, ERROR_FILE_NOT_FOUND, ERROR_NO_MORE_FILES, HANDLE, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FindClose, FindExInfoBasic, FindExSearchNameMatch, FindFirstFileExW, FindNextFileW,
        FIND_FIRST_EX_LARGE_FETCH, WIN32_FIND_DATAW,
    };
    const ATTR_REPARSE_POINT: u32 = 0x400;

    let dir = checked(dir)?;
    let mut pattern = dir[..dir.len() - 1].to_vec();
    pattern.extend_from_slice(&[b'\\' as u16, b'*' as u16, 0]);
    let mut data = WIN32_FIND_DATAW::default();
    // SAFETY: pattern is NUL-terminated and outlives the call. data is a live
    // out-parameter of the type FindExInfoBasic writes.
    let handle = unsafe {
        FindFirstFileExW(
            pattern.as_ptr(),
            FindExInfoBasic,
            (&mut data as *mut WIN32_FIND_DATAW).cast(),
            FindExSearchNameMatch,
            std::ptr::null(),
            FIND_FIRST_EX_LARGE_FETCH,
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        let error = io::Error::last_os_error();
        // SAFETY: GetLastError takes no arguments; it is read right after the
        // failing call on the same thread.
        if unsafe { GetLastError() } == ERROR_FILE_NOT_FOUND {
            return Ok(Vec::new());
        }
        return Err(error);
    }
    struct Find(HANDLE);
    impl Drop for Find {
        fn drop(&mut self) {
            // SAFETY: The handle came from FindFirstFileExW and is closed once.
            unsafe { FindClose(self.0) };
        }
    }
    let find = Find(handle);
    let mut entries = Vec::new();
    loop {
        let length = data
            .cFileName
            .iter()
            .position(|unit| *unit == 0)
            .unwrap_or(data.cFileName.len());
        let name = &data.cFileName[..length];
        if name != [b'.' as u16] && name != [b'.' as u16, b'.' as u16] {
            let attributes = data.dwFileAttributes;
            entries.push(FoundEntry {
                name: name.to_vec(),
                attributes,
                reparse_tag: if attributes & ATTR_REPARSE_POINT != 0 {
                    data.dwReserved0
                } else {
                    0
                },
            });
        }
        // SAFETY: find.0 is a live find handle and data a live out-parameter.
        if unsafe { FindNextFileW(find.0, &mut data) } == 0 {
            // SAFETY: GetLastError takes no arguments; it is read right after
            // the failing call on the same thread.
            return match unsafe { GetLastError() } {
                ERROR_NO_MORE_FILES => Ok(entries),
                _ => Err(io::Error::last_os_error()),
            };
        }
    }
}

/// Delete a file, or a link to a file.
pub fn delete_file(path: &[u16]) -> io::Result<()> {
    let path = checked(path)?;
    // SAFETY: path is NUL-terminated and outlives the call.
    let deleted = unsafe { windows_sys::Win32::Storage::FileSystem::DeleteFileW(path.as_ptr()) };
    if deleted != 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Remove an empty folder, or a link to a folder (its target is untouched).
pub fn remove_dir(path: &[u16]) -> io::Result<()> {
    let path = checked(path)?;
    // SAFETY: path is NUL-terminated and outlives the call.
    let removed =
        unsafe { windows_sys::Win32::Storage::FileSystem::RemoveDirectoryW(path.as_ptr()) };
    if removed != 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// The item's attributes, or `None` when they cannot be read.
pub fn attributes(path: &[u16]) -> Option<u32> {
    use windows_sys::Win32::Storage::FileSystem::{GetFileAttributesW, INVALID_FILE_ATTRIBUTES};
    let path = checked(path).ok()?;
    // SAFETY: path is NUL-terminated and outlives the call.
    let attributes = unsafe { GetFileAttributesW(path.as_ptr()) };
    (attributes != INVALID_FILE_ATTRIBUTES).then_some(attributes)
}

/// Replace the item's attributes. Returns whether that worked.
pub fn set_attributes(path: &[u16], attributes: u32) -> bool {
    let Ok(path) = checked(path) else {
        return false;
    };
    // SAFETY: path is NUL-terminated and outlives the call.
    unsafe {
        windows_sys::Win32::Storage::FileSystem::SetFileAttributesW(path.as_ptr(), attributes) != 0
    }
}

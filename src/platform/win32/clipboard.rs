//! Safe wrappers over the Win32 clipboard. Callers see no raw handles or
//! pointers. Each `unsafe` block states the invariant it relies on.

use std::io;
use std::marker::PhantomData;
use std::path::PathBuf;

use windows_sys::Win32::Foundation::{GlobalFree, HANDLE};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber, OpenClipboard,
    RegisterClipboardFormatW, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE,
};
use windows_sys::Win32::UI::Shell::{DragQueryFileW, HDROP};

/// The standard CF_HDROP format: a DROPFILES header followed by file paths.
pub const CF_HDROP: u32 = 15;

/// An open clipboard, closed on drop.
///
/// Win32 ties OpenClipboard to the calling thread, and only that thread may
/// close it. The `PhantomData<*const ()>` field makes the session `!Send`, so
/// it cannot move to another thread and close there.
pub struct ClipboardSession {
    _not_send: PhantomData<*const ()>,
}

/// The file list read by [`ClipboardSession::file_drop_paths`].
pub enum FileDrop {
    /// The clipboard has no CF_HDROP.
    Absent,
    /// The CF_HDROP exists, but one path could not be read back in full.
    Unreadable,
    /// Every path in order. An empty list is a valid CF_HDROP.
    Paths(Vec<PathBuf>),
}

/// Which step of [`ClipboardSession::set_bytes`] failed. Each carries the OS
/// error from that step.
pub enum WriteError {
    Allocate(io::Error),
    Lock(io::Error),
    Set(io::Error),
}

impl ClipboardSession {
    /// Open the clipboard for the calling thread with no owner window.
    pub fn open() -> io::Result<Self> {
        // SAFETY: a null owner opens the clipboard for this thread. Drop closes it on the same thread, because the session is not Send.
        if unsafe { OpenClipboard(std::ptr::null_mut()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            _not_send: PhantomData,
        })
    }

    /// The clipboard change counter. It rises on every change.
    pub fn sequence_number(&self) -> u32 {
        // SAFETY: the function takes no pointers and only reads a counter. The session keeps the clipboard open.
        unsafe { GetClipboardSequenceNumber() }
    }

    /// Copy the whole global block of `format`. None when the format is absent
    /// or the block cannot be locked.
    pub fn read_bytes(&self, format: u32) -> Option<Vec<u8>> {
        // SAFETY: the clipboard is open on this thread, so the handle stays valid until Drop closes it. A null handle means the format is absent.
        let handle = unsafe { GetClipboardData(format) };
        if handle.is_null() {
            return None;
        }
        // SAFETY: the handle came from GetClipboardData on the open clipboard. GlobalSize only reads the block size.
        let size = unsafe { GlobalSize(handle as _) };
        // SAFETY: the handle is a global block from the clipboard. It is locked here and unlocked below, after the copy.
        let data = unsafe { GlobalLock(handle as _) };
        if data.is_null() {
            return None;
        }
        // SAFETY: the locked block holds size bytes, as GlobalSize reported. The slice is read only before GlobalUnlock, and to_vec copies it out.
        let bytes = unsafe { std::slice::from_raw_parts(data as *const u8, size) }.to_vec();
        // SAFETY: balances the GlobalLock above on the same block.
        unsafe { GlobalUnlock(handle as _) };
        Some(bytes)
    }

    /// Read the file list of CF_HDROP. A path that reads back empty (a failed
    /// DragQueryFileW) makes the whole list `Unreadable`. The HDROP cannot change
    /// while the clipboard is open, so the length from the first call still
    /// holds for the second.
    pub fn file_drop_paths(&self) -> FileDrop {
        // SAFETY: the clipboard is open on this thread, so the handle stays valid until Drop closes it. A null handle means CF_HDROP is absent.
        let hdrop = unsafe { GetClipboardData(CF_HDROP) };
        if hdrop.is_null() {
            return FileDrop::Absent;
        }
        // SAFETY: the HDROP comes from the open clipboard. A null buffer with length 0 asks only for the file count.
        let count = unsafe { DragQueryFileW(hdrop as HDROP, u32::MAX, std::ptr::null_mut(), 0) };
        let mut paths = Vec::with_capacity(count as usize);
        for index in 0..count {
            // SAFETY: the HDROP comes from the open clipboard. A null buffer with length 0 returns the path length, in UTF-16 units, without the NUL.
            let length =
                unsafe { DragQueryFileW(hdrop as HDROP, index, std::ptr::null_mut(), 0) } as usize;
            let mut buffer = vec![0u16; length + 1];
            // SAFETY: the buffer holds buffer.len() UTF-16 units, and that length is passed with the call, so DragQueryFileW writes no further.
            let written = unsafe {
                DragQueryFileW(
                    hdrop as HDROP,
                    index,
                    buffer.as_mut_ptr(),
                    buffer.len() as u32,
                )
            } as usize;
            // `written > length` cannot happen with a `length + 1` buffer. It stays
            // as a cheap guard, not as a check that catches a grown path.
            if written == 0 || written > length {
                return FileDrop::Unreadable;
            }
            paths.push(PathBuf::from(String::from_utf16_lossy(&buffer[..written])));
        }
        FileDrop::Paths(paths)
    }

    /// Write `bytes` as a new movable block for `format`. On success the
    /// clipboard owns the block. On failure this frees it, so the caller never
    /// leaks it.
    pub fn set_bytes(&self, format: u32, bytes: &[u8]) -> Result<(), WriteError> {
        // SAFETY: GMEM_MOVEABLE with the length of bytes allocates a new block. This function owns it until SetClipboardData takes it.
        let memory = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes.len()) };
        if memory.is_null() {
            return Err(WriteError::Allocate(io::Error::last_os_error()));
        }
        // SAFETY: memory is the block allocated above, locked here until the GlobalUnlock below.
        let target = unsafe { GlobalLock(memory) };
        if target.is_null() {
            let error = io::Error::last_os_error();
            // SAFETY: the block was allocated above and never handed to the clipboard, so this is its only free.
            unsafe { GlobalFree(memory) };
            return Err(WriteError::Lock(error));
        }
        // SAFETY: target is a locked block of bytes.len() bytes. bytes is a live slice of that length that cannot overlap the new block.
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), target as *mut u8, bytes.len());
            GlobalUnlock(memory);
        }
        // SAFETY: the clipboard is open and memory is a valid global handle. On success the clipboard owns it, so it is not freed here.
        if unsafe { SetClipboardData(format, memory as HANDLE) }.is_null() {
            let error = io::Error::last_os_error();
            // SAFETY: SetClipboardData failed, so the clipboard did not take the block and this is its only free.
            unsafe { GlobalFree(memory) };
            return Err(WriteError::Set(error));
        }
        Ok(())
    }

    /// Empty the clipboard and take ownership of it. False on failure.
    pub fn empty(&self) -> bool {
        // SAFETY: EmptyClipboard takes no pointers. The clipboard is open on this thread.
        unsafe { EmptyClipboard() != 0 }
    }
}

impl Drop for ClipboardSession {
    fn drop(&mut self) {
        // SAFETY: balances the OpenClipboard in open(). The session is not Send, so this runs on the opening thread.
        unsafe { CloseClipboard() };
    }
}

/// Register a clipboard format by name. The same name always gives the same
/// id. Does not need the clipboard open.
pub fn register_format(name: &str) -> io::Result<u32> {
    let name: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    // SAFETY: name is a NUL-terminated UTF-16 buffer that lives for the call.
    let format = unsafe { RegisterClipboardFormatW(name.as_ptr()) };
    if format == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(format)
    }
}

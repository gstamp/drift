//! Safe wrappers over the Windows shell link COM interfaces. Callers see no
//! COM pointers or wide strings. Each `unsafe` block states the invariant it
//! relies on.

use std::marker::PhantomData;
use std::path::{Path, PathBuf};

use windows::core::{Interface, PCWSTR};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED, STGM_READ,
};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink, SLGP_UNCPRIORITY};

/// A COM apartment that owns shell link operations on the calling thread.
///
/// `PhantomData<*const ()>` makes the session `!Send`, so it cannot move to
/// another thread and uninitialize an apartment it did not create.
pub struct ShellLinks {
    _not_send: PhantomData<*const ()>,
    initialized: bool,
}

impl ShellLinks {
    /// Enter the apartment used by shell link creation and reading.
    pub fn new() -> Self {
        // SAFETY: CoInitializeEx takes no pointers. A changed-mode result means
        // another part of this thread already initialized COM, so the session
        // only balances a successful call in Drop.
        let initialized = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
        Self {
            _not_send: PhantomData,
            initialized,
        }
    }

    fn shell_link(&self) -> Result<IShellLinkW, String> {
        // SAFETY: ShellLink is a registered class and CLSCTX_INPROC_SERVER
        // takes no pointers. The returned interface is owned and checked.
        unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }
            .map_err(|error| format!("Could not create the Windows shell link: {error}"))
    }

    /// Write `link_path` so it points at `target`.
    pub fn create(&self, link_path: &Path, target: &Path) -> Result<(), String> {
        let link = self.shell_link()?;
        let target = wide(target);
        // SAFETY: target is NUL-terminated and outlives the call. The link
        // interface stays owned for the duration of this function.
        unsafe { link.SetPath(PCWSTR(target.as_ptr())) }
            .map_err(|error| format!("Could not set the shortcut target: {error}"))?;
        let persist: IPersistFile = link
            .cast()
            .map_err(|error| format!("Could not save the shortcut: {error}"))?;
        let link_path = wide(link_path);
        // SAFETY: link_path is NUL-terminated and outlives the call. The
        // persist interface keeps the link alive until Save returns.
        unsafe { persist.Save(PCWSTR(link_path.as_ptr()), true) }
            .map_err(|error| format!("Could not save the shortcut: {error}"))
    }

    /// Read the target stored in `link_path`, if the file is a valid shortcut.
    pub fn target(&self, link_path: &Path) -> Option<PathBuf> {
        let link = self.shell_link().ok()?;
        let persist: IPersistFile = link.cast().ok()?;
        let link_path = wide(link_path);
        // SAFETY: link_path is NUL-terminated and outlives the call. The
        // persist interface keeps the link alive until Load returns.
        unsafe { persist.Load(PCWSTR(link_path.as_ptr()), STGM_READ) }.ok()?;

        let mut buffer = [0u16; 32_768];
        // SAFETY: buffer is sized for the API's maximum path and the link
        // interface is alive. A null find-data pointer is allowed.
        unsafe { link.GetPath(&mut buffer, std::ptr::null_mut(), SLGP_UNCPRIORITY.0 as u32) }
            .ok()?;
        let len = buffer
            .iter()
            .position(|unit| *unit == 0)
            .unwrap_or(buffer.len());
        let target = PathBuf::from(String::from_utf16_lossy(&buffer[..len]));
        (!target.as_os_str().is_empty()).then_some(target)
    }
}

impl Drop for ShellLinks {
    fn drop(&mut self) {
        if self.initialized {
            // SAFETY: this balances the successful CoInitializeEx in new() on
            // the same thread, because the session is not Send.
            unsafe { CoUninitialize() };
        }
    }
}

fn wide(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str().encode_wide().chain([0]).collect()
}

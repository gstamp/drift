//! Resolves Windows `.lnk` shortcuts off the UI thread.
//!
//! Listing rows need two things a shortcut file itself does not carry: the
//! target path (shown as a faint suffix) and the target's icon. COM resolution
//! is not cheap, so it runs on a dedicated thread and arrives through the same
//! polling path as shell icons and thumbnails.

use std::path::{Path, PathBuf};

/// What resolving one shortcut produced.
pub struct ShortcutResult {
    pub path: PathBuf,
    pub target: Option<PathBuf>,
    pub icon: Option<Vec<u8>>,
}

#[cfg(windows)]
pub(crate) fn resolve(path: &Path) -> (Option<PathBuf>, Option<Vec<u8>>) {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink, SLGP_UNCPRIORITY};

    // SAFETY: The COM calls below run on the worker thread that owns this apartment. Each interface pointer is used only while that apartment is alive.
    let target = unsafe {
        // IShellLinkW requires an apartment-threaded COM caller. The worker
        // thread owns this apartment for its lifetime, so the calls below run inside it.
        let initialized = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let link = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok();
        let resolved = link.and_then(|link: IShellLinkW| {
            let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
            link.SetPath(windows::core::PCWSTR(wide.as_ptr())).ok()?;
            let mut buffer = [0u16; 32768];
            let mut found = std::mem::zeroed();
            link.GetPath(&mut buffer, &mut found, SLGP_UNCPRIORITY.0 as u32)
                .ok()?;
            let len = buffer
                .iter()
                .position(|unit| *unit == 0)
                .unwrap_or(buffer.len());
            let target = PathBuf::from(String::from_utf16_lossy(&buffer[..len]));
            (!target.as_os_str().is_empty()).then_some(target)
        });
        if initialized {
            CoUninitialize();
        }
        resolved
    };
    let Some(target) = target else {
        return (None, None);
    };

    let icon = crate::shell_icons::load_icon_for_path(target.as_path());
    (Some(target), icon)
}

#[cfg(not(windows))]
pub(crate) fn resolve(_path: &Path) -> (Option<PathBuf>, Option<Vec<u8>>) {
    (None, None)
}

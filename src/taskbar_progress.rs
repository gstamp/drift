//! Mirrors background-operation progress onto the Windows taskbar button and
//! flashes the button when work finishes while Drift is in the background.
use crate::operation_jobs::TaskbarState;

/// Last state sent, quantised to whole percent so redraws send nothing new.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum Sent {
    #[default]
    None,
    Indeterminate,
    Percent(u8),
    Paused,
    Error,
}

impl Sent {
    fn from_state(state: TaskbarState) -> Self {
        match state {
            TaskbarState::None => Sent::None,
            TaskbarState::Progress(None) => Sent::Indeterminate,
            TaskbarState::Progress(Some(fraction)) => {
                Sent::Percent((fraction.clamp(0.0, 1.0) * 100.0) as u8)
            }
            TaskbarState::Paused => Sent::Paused,
            TaskbarState::Error => Sent::Error,
        }
    }
}

#[cfg(windows)]
#[derive(Default)]
enum Taskbar {
    #[default]
    Untried,
    Ready(windows::Win32::UI::Shell::ITaskbarList3),
    /// No taskbar (for example a headless test). Nothing is sent.
    Unavailable,
}

#[derive(Default)]
pub(crate) struct TaskbarProgress {
    sent: Sent,
    #[cfg(windows)]
    taskbar: Taskbar,
}

impl TaskbarProgress {
    /// Send `state` to the taskbar button of `hwnd` when it changed.
    pub(crate) fn sync(&mut self, hwnd: usize, state: TaskbarState) {
        let next = Sent::from_state(state);
        if next == self.sent || hwnd == 0 {
            return;
        }
        if self.apply(hwnd, next) {
            self.sent = next;
        }
    }

    #[cfg(windows)]
    fn apply(&mut self, hwnd: usize, next: Sent) -> bool {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
        use windows::Win32::UI::Shell::{
            ITaskbarList3, TaskbarList, TBPF_ERROR, TBPF_INDETERMINATE, TBPF_NOPROGRESS,
            TBPF_NORMAL, TBPF_PAUSED,
        };
        if matches!(self.taskbar, Taskbar::Untried) {
            let created: windows::core::Result<ITaskbarList3> =
                // SAFETY: CoCreateInstance takes a class ID reference and returns an owned COM interface, which is checked as a Result.
                unsafe { CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER) };
            // SAFETY: list is the interface just created, and HrInit takes no pointers. It is called once, before the list is used.
            self.taskbar = match created.and_then(|list| unsafe { list.HrInit() }.map(|_| list)) {
                Ok(list) => Taskbar::Ready(list),
                Err(_) => Taskbar::Unavailable,
            };
        }
        let Taskbar::Ready(list) = &self.taskbar else {
            return true;
        };
        let hwnd = HWND(hwnd as *mut _);
        // SAFETY: hwnd is the window this struct tracks, and list is the live taskbar interface. Each result is handled below.
        let result = unsafe {
            match next {
                Sent::None => list.SetProgressState(hwnd, TBPF_NOPROGRESS),
                Sent::Indeterminate => list.SetProgressState(hwnd, TBPF_INDETERMINATE),
                Sent::Percent(percent) => list
                    .SetProgressState(hwnd, TBPF_NORMAL)
                    .and_then(|_| list.SetProgressValue(hwnd, u64::from(percent), 100)),
                Sent::Paused => list
                    .SetProgressState(hwnd, TBPF_PAUSED)
                    .and_then(|_| list.SetProgressValue(hwnd, 100, 100)),
                Sent::Error => list
                    .SetProgressState(hwnd, TBPF_ERROR)
                    .and_then(|_| list.SetProgressValue(hwnd, 100, 100)),
            }
        };
        result.is_ok()
    }

    #[cfg(not(windows))]
    fn apply(&mut self, _hwnd: usize, _next: Sent) -> bool {
        true
    }
}

/// Whether `hwnd` is the foreground window.
pub(crate) fn is_foreground(hwnd: usize) -> bool {
    #[cfg(windows)]
    {
        // SAFETY: GetForegroundWindow takes no pointers and returns a handle value, which is only compared.
        let foreground = unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() };
        foreground.0 as usize == hwnd
    }
    #[cfg(not(windows))]
    {
        let _ = hwnd;
        true
    }
}

/// Flash the taskbar button until Drift comes to the foreground.
pub(crate) fn flash_until_focused(hwnd: usize) {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{
            FlashWindowEx, FLASHWINFO, FLASHW_TIMERNOFG, FLASHW_TRAY,
        };
        if hwnd == 0 {
            return;
        }
        let info = FLASHWINFO {
            cbSize: std::mem::size_of::<FLASHWINFO>() as u32,
            hwnd: HWND(hwnd as *mut _),
            dwFlags: FLASHW_TRAY | FLASHW_TIMERNOFG,
            uCount: 3,
            dwTimeout: 0,
        };
        // SAFETY: info is a live FLASHWINFO with cbSize set above, and FlashWindowEx only reads it.
        let _ = unsafe { FlashWindowEx(&info) };
    }
    #[cfg(not(windows))]
    let _ = hwnd;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_is_quantised_so_small_changes_send_nothing() {
        assert_eq!(
            Sent::from_state(TaskbarState::Progress(Some(0.412))),
            Sent::from_state(TaskbarState::Progress(Some(0.418)))
        );
        assert_eq!(
            Sent::from_state(TaskbarState::Progress(Some(1.5))),
            Sent::Percent(100)
        );
        assert_eq!(
            Sent::from_state(TaskbarState::Progress(None)),
            Sent::Indeterminate
        );
    }
}

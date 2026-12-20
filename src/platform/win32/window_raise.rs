//! Safe wrappers over the Win32 calls that raise the window a file drag rests
//! on. Each `unsafe` block states the invariant it relies on.

use windows_sys::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED},
    UI::{
        Input::KeyboardAndMouse::IsWindowEnabled,
        WindowsAndMessaging::{
            GetAncestor, GetClassNameW, GetCursorPos, GetForegroundWindow, GetGUIThreadInfo,
            GetTopWindow, GetWindow, GetWindowLongW, GetWindowRect, IsIconic, IsWindowVisible,
            SetWindowPos, WindowFromPoint, GA_ROOT, GA_ROOTOWNER, GUITHREADINFO, GWL_EXSTYLE,
            GW_HWNDNEXT, HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE,
            SWP_NOOWNERZORDER, SWP_NOSIZE, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
        },
    },
};

/// Shell surfaces that sit at the bottom of the desktop or host taskbar and
/// Start UI. Raising them would put shell UI in front of the apps.
const SHELL_CLASSES: &[&str] = &[
    "Progman",
    "WorkerW",
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "Shell_InputSwitchTopLevelWindow",
    "MultitaskingViewFrame",
    "ForegroundStaging",
    "NotifyIconOverflowWindow",
    "TopLevelWindowForOverflowXamlIsland",
    "TaskListThumbnailWnd",
    "ApplicationManager_DesktopShellWindow",
    "XamlExplorerHostIslandWindow",
    "Windows.UI.Core.CoreWindow",
];

#[cfg(test)]
static FORCE_OLE_DRAG: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Mark a drag as active for an interactive test that drives the cursor
/// without starting a real OLE drag.
#[cfg(test)]
fn set_ole_drag_for_test(active: bool) {
    FORCE_OLE_DRAG.store(active, std::sync::atomic::Ordering::Release);
}

/// Screen point of the cursor.
pub fn cursor_position() -> Option<(i32, i32)> {
    let mut point = POINT::default();
    // SAFETY: point is a live POINT out-parameter, and the call writes only into it.
    let ok = unsafe { GetCursorPos(&mut point) } != 0;
    ok.then_some((point.x, point.y))
}

/// Whether an OLE drag-and-drop operation is running. OLE creates a hidden
/// `CLIPBRDWNDCLASS` window and captures the mouse to it for the duration of
/// `DoDragDrop`, including drags started by other processes. The capture
/// belongs to the drag source thread, which is normally the foreground thread.
pub fn ole_drag_in_progress() -> bool {
    #[cfg(test)]
    if FORCE_OLE_DRAG.load(std::sync::atomic::Ordering::Acquire) {
        return true;
    }
    let mut info = GUITHREADINFO {
        cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: info is a live GUITHREADINFO with cbSize set; a zero thread id
    // queries the foreground thread and the call only fills the structure.
    let ok = unsafe { GetGUIThreadInfo(0, &mut info) } != 0;
    ok && !info.hwndCapture.is_null()
        && class_name(info.hwndCapture).eq_ignore_ascii_case("CLIPBRDWNDCLASS")
}

/// The top-level window at screen point `(x, y)` that a resting drag may
/// raise, or None when none is there.
pub fn raise_target_at(x: i32, y: i32) -> Option<usize> {
    let point = POINT { x, y };
    // SAFETY: GetForegroundWindow takes no pointers and returns a handle
    // value that is only compared and passed back to Win32.
    let foreground = unsafe { GetForegroundWindow() };
    let foreground_root = if foreground.is_null() {
        std::ptr::null_mut()
    } else {
        // SAFETY: foreground is a live top-level handle; GetAncestor only reads
        // the window tree.
        unsafe { GetAncestor(foreground, GA_ROOTOWNER) }
    };
    // WindowFromPoint honors layered transparency and window regions, but it
    // skips disabled windows. Find the root real hit-testing reaches, then
    // check for a disabled top-level window above it covering the pointer,
    // such as the owner of an open modal dialog.
    // SAFETY: WindowFromPoint takes a point by value and returns a handle
    // value that is only compared and passed back to Win32.
    let hit = unsafe { WindowFromPoint(point) };
    let hit_root = if hit.is_null() {
        std::ptr::null_mut()
    } else {
        // SAFETY: hit is a handle from WindowFromPoint; GetAncestor only reads
        // the window tree.
        unsafe { GetAncestor(hit, GA_ROOT) }
    };
    // SAFETY: GetTopWindow takes a null handle and returns the first top-level
    // window in z-order; GetWindow takes that handle and returns the next.
    let mut window = unsafe { GetTopWindow(std::ptr::null_mut()) };
    while !window.is_null() && window != hit_root {
        // SAFETY: window is a live top-level handle from the z-order chain and
        // IsWindowEnabled only reads its state.
        let disabled = unsafe { IsWindowEnabled(window) == 0 };
        if disabled && covers_point(window, point) {
            return raise_candidate(window, foreground_root);
        }
        // SAFETY: window is a live top-level handle from the z-order chain.
        window = unsafe { GetWindow(window, GW_HWNDNEXT) };
    }
    if hit_root.is_null() {
        return None;
    }
    raise_candidate(hit_root, foreground_root)
}

/// Whether a disabled top-level window visibly covers `point`. Such windows
/// paint normally but are skipped by `WindowFromPoint`.
fn covers_point(window: HWND, point: POINT) -> bool {
    // SAFETY: window is a live top-level handle; the calls below only read its
    // state and geometry.
    unsafe {
        if IsWindowVisible(window) == 0 || IsIconic(window) != 0 {
            return false;
        }
        let mut bounds = RECT::default();
        if GetWindowRect(window, &mut bounds) == 0 {
            return false;
        }
        if point.x < bounds.left
            || point.x >= bounds.right
            || point.y < bounds.top
            || point.y >= bounds.bottom
        {
            return false;
        }
    }
    !is_cloaked(window) && !is_click_through(window)
}

/// The public handle for `window` when it is a window worth raising, or None
/// for the foreground's own window tree, a shell surface, a cloaked or
/// click-through window, or a minimized window.
fn raise_candidate(window: HWND, foreground_root: HWND) -> Option<usize> {
    // SAFETY: window is a live window handle; the checks below only read its
    // state.
    unsafe {
        if IsWindowVisible(window) == 0 || IsIconic(window) != 0 {
            return None;
        }
    }
    if is_cloaked(window) || is_click_through(window) {
        return None;
    }
    let class = class_name(window);
    if SHELL_CLASSES
        .iter()
        .any(|shell| class.eq_ignore_ascii_case(shell))
    {
        return None;
    }
    if !foreground_root.is_null() {
        // SAFETY: window and foreground_root are live handles; GetAncestor only
        // reads the window tree.
        let owner = unsafe { GetAncestor(window, GA_ROOTOWNER) };
        if owner == foreground_root {
            return None;
        }
    }
    Some(window as usize)
}

fn is_cloaked(window: HWND) -> bool {
    let mut cloaked: u32 = 0;
    let attribute = &mut cloaked as *mut u32 as *mut core::ffi::c_void;
    // SAFETY: window is a live top-level handle, attribute points to a live u32,
    // and the call writes at most its size into it.
    let result = unsafe {
        DwmGetWindowAttribute(
            window,
            DWMWA_CLOAKED as u32,
            attribute,
            std::mem::size_of::<u32>() as u32,
        )
    };
    result == 0 && cloaked != 0
}

fn is_click_through(window: HWND) -> bool {
    // SAFETY: window is a live window handle; the getter only reads its style.
    unsafe { GetWindowLongW(window, GWL_EXSTYLE) as u32 & WS_EX_TRANSPARENT != 0 }
}

fn class_name(window: HWND) -> String {
    let mut buffer = [0u16; 64];
    // SAFETY: buffer is a live 64-element buffer and GetClassNameW writes at
    // most that many elements, NUL-terminated, into it.
    let length = unsafe { GetClassNameW(window, buffer.as_mut_ptr(), buffer.len() as i32) };
    let length = length.max(0) as usize;
    String::from_utf16_lossy(&buffer[..length])
}

fn is_topmost(window: HWND) -> bool {
    // SAFETY: window is a live window handle; the getter only reads its style.
    unsafe { GetWindowLongW(window, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST != 0 }
}

/// Bring `window` to the front of the z-order without moving, resizing,
/// focusing, activating or reordering its owner. Returns whether the window
/// ended in the intended z-order state.
///
/// Windows silently ignores a plain `HWND_TOP` request on another process's
/// window when the caller is not the foreground process, even though the call
/// reports success. Making the window topmost and immediately non-topmost
/// again moves it to the top of the normal band from any process. An
/// already-topmost window is already above ordinary windows and is left
/// untouched. The calls are synchronous so their results can be checked and a
/// failed revert retried; the watcher feeds them to a dedicated raiser thread
/// so a busy target cannot stall tracking. A window that changes its own
/// topmost state during the brief pair may end in the opposite band, as with
/// any cross-process topmost bounce.
pub fn raise_without_activating(window: usize) -> bool {
    let hwnd = window as HWND;
    let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER;
    if is_topmost(hwnd) {
        return true;
    }
    // SAFETY: window is a top-level handle from raise_target_at. The call only
    // changes z-order, keeps geometry, activation and owner, and takes plain
    // integer coordinates and flags.
    if unsafe { SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, flags) } == 0 {
        return false;
    }
    // SAFETY: same as above.
    let cleared = unsafe { SetWindowPos(hwnd, HWND_NOTOPMOST, 0, 0, 0, 0, flags) } != 0;
    if cleared && !is_topmost(hwnd) {
        return true;
    }
    // Never leave an ordinary window always-on-top: retry the revert when the
    // first request did not take.
    // SAFETY: same as above.
    let _ = unsafe { SetWindowPos(hwnd, HWND_NOTOPMOST, 0, 0, 0, 0, flags) };
    !is_topmost(hwnd)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::window_raise::{install, RAISE_HOVER_DELAY};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};
    use windows_sys::Win32::UI::{
        Input::KeyboardAndMouse::{
            SendInput, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP,
            MOUSEINPUT,
        },
        WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, DispatchMessageW, GetTopWindow, GetWindow,
            PeekMessageW, SetCursorPos, TranslateMessage, GW_HWNDNEXT, MSG, PM_REMOVE,
            WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
        },
    };

    /// A plain hidden-from-taskbar popup owned by the test for cleanup.
    struct OwnedWindow(usize);
    impl Drop for OwnedWindow {
        fn drop(&mut self) {
            // SAFETY: self.0 is the live test window this guard owns, and it is
            // destroyed once here.
            unsafe {
                DestroyWindow(self.0 as HWND);
            }
        }
    }

    fn popup_at(ex_style: u32, x: i32, y: i32, width: i32, height: i32) -> OwnedWindow {
        let class: Vec<u16> = "BUTTON".encode_utf16().chain(Some(0)).collect();
        // SAFETY: class is a NUL-terminated buffer that lives for the call, and
        // the test window is created on the same thread that uses it.
        let hwnd = unsafe {
            CreateWindowExW(
                ex_style,
                class.as_ptr(),
                std::ptr::null(),
                WS_POPUP | WS_VISIBLE,
                x,
                y,
                width,
                height,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        assert!(!hwnd.is_null());
        OwnedWindow(hwnd as usize)
    }

    fn popup() -> OwnedWindow {
        popup_at(WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, 30, 30, 40, 40)
    }

    /// An ordinary non-topmost popup parked at the front of the normal z-order
    /// so the watcher can find it over other applications during a test.
    fn visible_ordinary_popup(x: i32, y: i32) -> OwnedWindow {
        let window = popup_at(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            x,
            y,
            60,
            60,
        );
        // SAFETY: self window handle is owned by this test; the call keeps its
        // geometry and activation and only clears topmost status.
        let ok = unsafe {
            SetWindowPos(
                window.0 as HWND,
                HWND_NOTOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            )
        };
        assert!(ok != 0, "test popup should leave the topmost band");
        assert!(!is_topmost(window.0 as HWND));
        window
    }

    /// Position in the top-level z-order; a smaller index is nearer the front.
    fn z_index(window: usize) -> usize {
        // SAFETY: GetTopWindow and GetWindow take null or valid handles by
        // value and return handles that are only compared.
        unsafe {
            let mut current = GetTopWindow(std::ptr::null_mut());
            let mut index = 0;
            while !current.is_null() {
                if current as usize == window {
                    return index;
                }
                current = GetWindow(current, GW_HWNDNEXT);
                index += 1;
            }
        }
        usize::MAX
    }

    /// Deliver messages queued on this test thread.
    fn pump_thread_messages() {
        let mut message = MSG::default();
        // SAFETY: message is a live MSG out-parameter, and the calls only read
        // or fill it for this thread's queue.
        unsafe {
            while PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }

    fn mouse_button(flags: u32) -> bool {
        let input = INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dwFlags: flags,
                    ..Default::default()
                },
            },
        };
        // SAFETY: input is a live INPUT of the stated size, and SendInput only
        // reads it for the duration of the call.
        let sent = unsafe { SendInput(1, &input, std::mem::size_of::<INPUT>() as i32) };
        sent == 1
    }

    /// Restores the real cursor and releases the button even on failure.
    struct MouseGuard {
        origin: (i32, i32),
        held: AtomicBool,
    }
    impl MouseGuard {
        fn new() -> Self {
            let origin = cursor_position().expect("the session must have a cursor");
            Self {
                origin,
                held: AtomicBool::new(false),
            }
        }
    }
    impl Drop for MouseGuard {
        fn drop(&mut self) {
            if self.held.load(Ordering::Acquire) {
                let _ = mouse_button(MOUSEEVENTF_LEFTUP);
            }
            // SAFETY: SetCursorPos takes plain screen coordinates.
            unsafe {
                SetCursorPos(self.origin.0, self.origin.1);
            }
        }
    }

    /// Clears the test's synthetic OLE drag state even on failure.
    struct OleDragGuard;
    impl Drop for OleDragGuard {
        fn drop(&mut self) {
            set_ole_drag_for_test(false);
        }
    }

    #[test]
    #[ignore = "requires an interactive Windows desktop; creates two owned 40px native windows; run with --ignored --test-threads=1"]
    fn raising_moves_a_window_to_the_front_without_activating_it() {
        let front = popup();
        let back = popup();
        let before_front = z_index(front.0);
        let before_back = z_index(back.0);
        assert!(
            before_back < before_front,
            "the newer window must start in front"
        );
        // SAFETY: GetForegroundWindow takes no pointers and returns a handle
        // value that is only compared.
        let foreground = unsafe { GetForegroundWindow() };
        assert!(raise_without_activating(front.0));
        let after_front = z_index(front.0);
        let after_back = z_index(back.0);
        assert!(
            after_front < after_back,
            "the raised window must come in front of the one that was above it"
        );
        assert!(
            !is_topmost(front.0 as HWND) && !is_topmost(back.0 as HWND),
            "raising must not leave an ordinary window always-on-top"
        );
        // SAFETY: same read-only call as above.
        assert_eq!(unsafe { GetForegroundWindow() }, foreground);
    }

    #[test]
    #[ignore = "requires an interactive Windows desktop; creates an owned 40px native window; run with --ignored --test-threads=1"]
    fn a_visible_ordinary_window_is_an_eligible_target() {
        let window = popup();
        let hwnd = window.0 as HWND;
        let mut bounds = RECT::default();
        // SAFETY: hwnd is the live test window and bounds is a live RECT
        // out-parameter.
        assert_ne!(unsafe { GetWindowRect(hwnd, &mut bounds) }, 0);
        let point = POINT {
            x: (bounds.left + bounds.right) / 2,
            y: (bounds.top + bounds.bottom) / 2,
        };
        assert!(covers_point(hwnd, point));
        // SAFETY: GetForegroundWindow takes no pointers and returns a handle
        // value that is only compared and passed back to Win32.
        let foreground = unsafe { GetForegroundWindow() };
        let foreground_root = if foreground.is_null() {
            std::ptr::null_mut()
        } else {
            // SAFETY: foreground is a live top-level handle.
            unsafe { GetAncestor(foreground, GA_ROOTOWNER) }
        };
        assert_eq!(raise_candidate(hwnd, foreground_root), Some(window.0));
        assert_eq!(class_name(hwnd), "Button");
    }

    /// Drives the real cursor and button through Win32 to prove the watcher
    /// raises the window under a held drag after the hover delay.
    #[test]
    #[ignore = "moves the real cursor and holds the left mouse button for under a second; run with --ignored --test-threads=1"]
    fn watcher_raises_the_window_under_a_held_drag() {
        let mouse = MouseGuard::new();
        let lower = visible_ordinary_popup(60, 60);
        let upper = visible_ordinary_popup(170, 60);
        assert!(
            z_index(upper.0) < z_index(lower.0),
            "the newer popup must start in front"
        );
        // SAFETY: GetForegroundWindow takes no pointers and returns a handle
        // value that is only compared.
        let foreground = unsafe { GetForegroundWindow() };
        // Press the drag button while over the front popup, then rest on the
        // popup behind it.
        // SAFETY: SetCursorPos takes plain screen coordinates.
        assert!(unsafe { SetCursorPos(200, 90) } != 0);
        assert!(
            mouse_button(MOUSEEVENTF_LEFTDOWN),
            "SendInput may be blocked when an elevated window is foreground"
        );
        mouse.held.store(true, Ordering::Release);
        // SAFETY: SetCursorPos takes plain screen coordinates.
        assert!(unsafe { SetCursorPos(90, 90) } != 0);
        install();
        set_ole_drag_for_test(true);
        let _drag = OleDragGuard;
        // Before the hover delay the back window must stay behind.
        let early = Instant::now() + RAISE_HOVER_DELAY / 4;
        while Instant::now() < early {
            pump_thread_messages();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            z_index(upper.0) < z_index(lower.0),
            "the back window must not come forward before the hover delay"
        );
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline
            && (z_index(lower.0) > z_index(upper.0)
                || is_topmost(lower.0 as HWND)
                || is_topmost(upper.0 as HWND))
        {
            pump_thread_messages();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            z_index(lower.0) < z_index(upper.0),
            "resting a held drag on the back window must bring it in front"
        );
        assert!(
            !is_topmost(lower.0 as HWND) && !is_topmost(upper.0 as HWND),
            "raising must not leave a window always-on-top"
        );
        // SAFETY: same read-only call as above.
        assert_eq!(unsafe { GetForegroundWindow() }, foreground);
    }
}

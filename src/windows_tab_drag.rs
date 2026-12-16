//! Windows pointer/ghost adapter. Tab drags never become filesystem drags.
use crate::tab_workspace::Rect;

#[cfg(windows)]
mod platform {
    use super::*;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    };
    const PROPERTY: &[u16] = &[68, 114, 105, 102, 116, 46, 84, 97, 98, 115, 46, 118, 49, 0];
    pub fn handle(window: &gpui_kit::Window) -> usize {
        match HasWindowHandle::window_handle(window).map(|h| h.as_raw()) {
            Ok(RawWindowHandle::Win32(h)) => h.hwnd.get() as usize,
            _ => 0,
        }
    }
    pub fn register(hwnd: usize) {
        if hwnd != 0 {
            // SAFETY: hwnd is checked non-zero, and PROPERTY is a NUL-terminated name that lives for the call.
            unsafe {
                SetPropW(hwnd as HWND, PROPERTY.as_ptr(), 1usize as HANDLE);
            }
        }
    }
    pub fn unregister(hwnd: usize) {
        if hwnd != 0 {
            // SAFETY: hwnd is checked non-zero, and PROPERTY is a NUL-terminated name that lives for the call.
            unsafe {
                RemovePropW(hwnd as HWND, PROPERTY.as_ptr());
            }
        }
    }
    pub fn cursor() -> Option<(i32, i32)> {
        let mut p = POINT::default();
        // SAFETY: p is a live POINT out-parameter, and the call writes only into it.
        (unsafe { GetCursorPos(&mut p) } != 0).then_some((p.x, p.y))
    }
    pub fn client_point(hwnd: usize, x: i32, y: i32, scale: f32) -> (f32, f32) {
        let mut p = POINT { x, y };
        // SAFETY: hwnd is a window handle, and p is a live POINT that the call converts in place.
        unsafe {
            ScreenToClient(hwnd as HWND, &mut p);
        }
        (p.x as f32 / scale, p.y as f32 / scale)
    }
    pub fn control() -> bool {
        // SAFETY: GetAsyncKeyState takes a virtual key code and reads the current key state, with no pointers.
        unsafe { GetAsyncKeyState(VK_CONTROL as i32) < 0 }
    }
    pub fn left_down() -> bool {
        // SAFETY: GetAsyncKeyState takes a virtual key code and reads the current key state, with no pointers.
        unsafe { GetAsyncKeyState(VK_LBUTTON as i32) < 0 }
    }
    pub fn captured(hwnd: usize) -> bool {
        // SAFETY: GetCapture takes no pointers and returns a handle value, which is only compared.
        unsafe { GetCapture() as usize == hwnd }
    }
    pub fn destination(x: i32, y: i32, ghost: usize) -> Option<u32> {
        // SAFETY: WindowFromPoint takes a point by value and returns a handle value. The handle is only compared with ghost, never dereferenced.
        unsafe {
            // Use native hit-testing rather than window rectangles. Transparent
            // overlays, rounded corners and window regions must not intercept
            // a tab that would actually reach the Drift window underneath.
            let hit = WindowFromPoint(POINT { x, y });
            if hit.is_null() || hit as usize == ghost {
                return None;
            }
            let hwnd = GetAncestor(hit, GA_ROOT);
            if !hwnd.is_null() && !GetPropW(hwnd, PROPERTY.as_ptr()).is_null() {
                let mut pid = 0;
                GetWindowThreadProcessId(hwnd, &mut pid);
                return (pid != 0).then_some(pid);
            }
            None
        }
    }
    #[cfg(test)]
    mod tests {
        use super::*;
        struct OwnedWindow(usize);
        impl Drop for OwnedWindow {
            fn drop(&mut self) {
                unregister(self.0);
                // SAFETY: self.0 is the test window this guard owns, and it is destroyed once here.
                unsafe {
                    DestroyWindow(self.0 as HWND);
                }
            }
        }
        fn fixture_window(ex_style: u32) -> OwnedWindow {
            let class: Vec<u16> = "BUTTON".encode_utf16().chain(Some(0)).collect();
            // SAFETY: class and the window name are NUL-terminated and live for the call. The test window is created on the same thread that uses it.
            let hwnd = unsafe {
                CreateWindowExW(
                    ex_style | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                    class.as_ptr(),
                    std::ptr::null(),
                    WS_POPUP | WS_VISIBLE,
                    30,
                    30,
                    40,
                    40,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            };
            assert!(!hwnd.is_null());
            OwnedWindow(hwnd as usize)
        }
        #[test]
        #[ignore = "requires an interactive Windows desktop; creates two owned 40px native windows"]
        fn transparent_overlay_does_not_hide_tab_destination() {
            let target = fixture_window(0);
            register(target.0);
            let mut bounds = RECT::default();
            // SAFETY: target.0 is the live test window, and bounds is a live RECT out-parameter.
            unsafe {
                assert_ne!(GetWindowRect(target.0 as HWND, &mut bounds), 0);
            }
            let (x, y) = (
                (bounds.left + bounds.right) / 2,
                (bounds.top + bounds.bottom) / 2,
            );
            assert_eq!(
                // SAFETY: x and y are the window's centre point, passed by value.
                unsafe { WindowFromPoint(POINT { x, y }) } as usize,
                target.0,
                "fixture must be the native pointer target"
            );
            assert_eq!(destination(x, y, 0), Some(std::process::id()));
            let overlay = fixture_window(WS_EX_LAYERED | WS_EX_TRANSPARENT);
            // SAFETY: overlay.0 is the live test window.
            unsafe {
                SetLayeredWindowAttributes(overlay.0 as HWND, 0, 128, LWA_ALPHA);
            }
            assert_eq!(
                destination(x, y, 0),
                Some(std::process::id()),
                "click-through overlays must not turn a docking drop into detachment"
            );
        }
    }
    pub fn window_bounds_at(x: i32, y: i32, width: f32, height: f32) -> Rect {
        // SAFETY: MonitorFromPoint takes a point by value. info is a live MONITORINFO whose cbSize is set before GetMonitorInfoW writes into it.
        unsafe {
            let monitor = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
            let mut info = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            GetMonitorInfoW(monitor, &mut info);
            let work = info.rcWork;
            let w = width.max(540.0).min((work.right - work.left) as f32);
            let h = height.max(360.0).min((work.bottom - work.top) as f32);
            Rect {
                x: (x as f32 - 80.0).clamp(work.left as f32, work.right as f32 - w),
                y: (y as f32 - 16.0).clamp(work.top as f32, work.bottom as f32 - h),
                width: w,
                height: h,
            }
        }
    }
    pub fn position(hwnd: usize, r: Rect) {
        // SAFETY: hwnd is a window handle, and SetWindowPos takes plain integer coordinates.
        unsafe {
            SetWindowPos(
                hwnd as HWND,
                std::ptr::null_mut(),
                r.x as i32,
                r.y as i32,
                r.width as i32,
                r.height as i32,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }
    #[derive(Default)]
    pub struct Ghost {
        hwnd: usize,
    }
    impl Ghost {
        pub fn handle(&self) -> usize {
            self.hwnd
        }
        pub fn update(&mut self, x: i32, y: i32, label: &str) {
            // SAFETY: wide and class are NUL-terminated buffers that live for the calls. self.hwnd is 0 or a window this struct created.
            unsafe {
                let wide: Vec<u16> = label.encode_utf16().chain(Some(0)).collect();
                if self.hwnd == 0 {
                    let class: Vec<u16> = "STATIC".encode_utf16().chain(Some(0)).collect();
                    const STATIC_CENTER: u32 = 1;
                    self.hwnd = CreateWindowExW(
                        WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT,
                        class.as_ptr(),
                        wide.as_ptr(),
                        WS_POPUP | WS_BORDER | STATIC_CENTER,
                        x + 16,
                        y + 18,
                        240,
                        28,
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                    ) as usize;
                    SetLayeredWindowAttributes(self.hwnd as HWND, 0, 230, LWA_ALPHA);
                }
                SetWindowTextW(self.hwnd as HWND, wide.as_ptr());
                SetWindowPos(
                    self.hwnd as HWND,
                    HWND_TOPMOST,
                    x + 16,
                    y + 18,
                    240,
                    28,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
            }
        }
        pub fn hide(&mut self) {
            if self.hwnd != 0 {
                // SAFETY: self.hwnd is a window this struct created, and it is checked non-zero.
                unsafe {
                    ShowWindow(self.hwnd as HWND, SW_HIDE);
                }
            }
        }
    }
    impl Drop for Ghost {
        fn drop(&mut self) {
            if self.hwnd != 0 {
                // SAFETY: self.hwnd is the ghost window this struct created, and Drop destroys it once.
                unsafe {
                    DestroyWindow(self.hwnd as HWND);
                }
            }
        }
    }
}
#[cfg(not(windows))]
mod platform {
    use super::*;
    pub fn handle(_: &gpui_kit::Window) -> usize {
        0
    }
    pub fn register(_: usize) {}
    pub fn unregister(_: usize) {}
    pub fn cursor() -> Option<(i32, i32)> {
        None
    }
    pub fn client_point(_: usize, x: i32, y: i32, _: f32) -> (f32, f32) {
        (x as f32, y as f32)
    }
    pub fn control() -> bool {
        false
    }
    pub fn left_down() -> bool {
        true
    }
    pub fn captured(_: usize) -> bool {
        true
    }
    pub fn destination(_: i32, _: i32, _: usize) -> Option<u32> {
        None
    }
    pub fn window_bounds_at(x: i32, y: i32, width: f32, height: f32) -> Rect {
        Rect {
            x: x as f32,
            y: y as f32,
            width,
            height,
        }
    }
    pub fn position(_: usize, _: Rect) {}
    #[derive(Default)]
    pub struct Ghost;
    impl Ghost {
        pub fn handle(&self) -> usize {
            0
        }
        pub fn update(&mut self, _: i32, _: i32, _: &str) {}
        pub fn hide(&mut self) {}
    }
}
pub use platform::*;

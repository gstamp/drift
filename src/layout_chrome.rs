//! Window and sidebar state that a saved layout carries besides its panels.
//!
//! Saved layouts restore "window dimensions, panels, sidebar, etc.".
//! Drift saves the window placement (with the monitor it was on) and the
//! Quick Access sidebar's visibility, rail mode, width and collapsed groups.
use super::*;
use crate::config::{FitMode, LayoutSidebar, LayoutWindow};

/// Quick Access groups that can be collapsed under their header.
pub(crate) const SIDEBAR_GROUPS: [&str; 5] =
    ["Recents", "Bookmarks", "Storage", "Cloud Storage", "Places"];

/// Width of the grab strip centred on the sidebar's right edge.
const SIDEBAR_RESIZE_HANDLE: f32 = 6.0;

/// Room the file panels keep when the sidebar is widened.
pub(crate) const MIN_WORKSPACE_WIDTH: f32 = 360.0;

/// Widest the sidebar may be in a window `window_width` wide. Zero (no
/// frame drawn yet) means no window limit.
pub(crate) fn sidebar_width_limit(window_width: f32) -> f32 {
    if window_width <= 0.0 {
        return config::MAX_SIDEBAR_WIDTH;
    }
    (window_width - MIN_WORKSPACE_WIDTH - WORKSPACE_GUTTER)
        .clamp(config::MIN_SIDEBAR_WIDTH, config::MAX_SIDEBAR_WIDTH)
}

/// An in-progress drag of the sidebar's right edge.
#[derive(Clone, Copy, Debug)]
pub(crate) struct SidebarResize {
    pub start_x: f32,
    pub start_width: f32,
}

/// Fit a physical window rectangle `[left, top, right, bottom]` into the work
/// area `work`. The size shrinks to fit; with `keep_position` the window is
/// nudged inside the work area, otherwise it is centred on it (the saved
/// monitor is gone, so its old coordinates mean nothing here).
pub(crate) fn fit_window_rect(rect: [i32; 4], work: [i32; 4], keep_position: bool) -> [i32; 4] {
    let work_width = (work[2] - work[0]).max(1);
    let work_height = (work[3] - work[1]).max(1);
    let width = (rect[2] - rect[0]).clamp(1, work_width);
    let height = (rect[3] - rect[1]).clamp(1, work_height);
    let (left, top) = if keep_position {
        (
            rect[0].clamp(work[0], work[2] - width),
            rect[1].clamp(work[1], work[3] - height),
        )
    } else {
        (
            work[0] + (work_width - width) / 2,
            work[1] + (work_height - height) / 2,
        )
    };
    [left, top, left + width, top + height]
}

impl Drift {
    pub(crate) fn sidebar_group_hidden(&self, group: &str) -> bool {
        match group {
            "Recents" => self.sidebar_state.hide_recents,
            "Bookmarks" => self.sidebar_state.hide_bookmarks,
            "Storage" => self.sidebar_state.hide_storage,
            "Cloud Storage" => self.sidebar_state.hide_cloud_storage,
            "Places" => self.sidebar_state.hide_places,
            _ => false,
        }
    }

    fn set_sidebar_group_flag(&mut self, group: &str, hidden: bool) {
        match group {
            "Recents" => self.sidebar_state.hide_recents = hidden,
            "Bookmarks" => self.sidebar_state.hide_bookmarks = hidden,
            "Storage" => self.sidebar_state.hide_storage = hidden,
            "Cloud Storage" => self.sidebar_state.hide_cloud_storage = hidden,
            "Places" => self.sidebar_state.hide_places = hidden,
            _ => {}
        }
    }

    pub(crate) fn closed_sidebar_groups(&self) -> Vec<String> {
        SIDEBAR_GROUPS
            .iter()
            .filter(|group| self.sidebar_group_hidden(group))
            .map(|group| (*group).to_string())
            .collect()
    }

    /// Collapse exactly the named groups (unknown names are ignored).
    pub(crate) fn apply_closed_sidebar_groups(&mut self, closed: &[String]) {
        for group in SIDEBAR_GROUPS {
            let hidden = closed.iter().any(|name| name == group);
            self.set_sidebar_group_flag(group, hidden);
        }
    }

    /// Collapse or expand one group and remember it for the next launch.
    pub(crate) fn set_sidebar_group_hidden(&mut self, group: &str, hidden: bool) {
        self.set_sidebar_group_flag(group, hidden);
        self.persist_sidebar_groups();
    }

    pub(crate) fn toggle_sidebar_group(&mut self, group: &str) {
        let hidden = !self.sidebar_group_hidden(group);
        self.set_sidebar_group_hidden(group, hidden);
    }

    pub(crate) fn persist_sidebar_groups(&mut self) {
        let closed = self.closed_sidebar_groups();
        if self.settings.sidebar_closed_groups != closed {
            self.settings.sidebar_closed_groups = closed;
            self.save_settings();
        }
    }

    /// Width the expanded sidebar draws at: the setting, clamped, and
    /// narrowed when the window is too small to fit it beside the panels.
    /// The setting itself is kept, so a wider window gets it back.
    pub(crate) fn sidebar_expanded_width(&self) -> f32 {
        config::clamp_sidebar_width(self.settings.sidebar_width)
            .min(sidebar_width_limit(self.sidebar_state.window_width))
    }

    pub(crate) fn begin_sidebar_resize(&mut self, x: f32) {
        self.sidebar_state.resize = Some(SidebarResize {
            start_x: x,
            start_width: self.sidebar_expanded_width(),
        });
    }

    /// Track the pointer during an edge drag; true when the width changed.
    pub(crate) fn update_sidebar_resize(&mut self, x: f32) -> bool {
        let Some(drag) = self.sidebar_state.resize else {
            return false;
        };
        let width = config::clamp_sidebar_width(drag.start_width + (x - drag.start_x))
            .min(sidebar_width_limit(self.sidebar_state.window_width));
        if (width - self.settings.sidebar_width).abs() < 0.5 {
            return false;
        }
        self.settings.sidebar_width = width;
        true
    }

    pub(crate) fn finish_sidebar_resize(&mut self) -> bool {
        if self.sidebar_state.resize.take().is_none() {
            return false;
        }
        self.settings.sidebar_width = self.sidebar_expanded_width().round();
        self.save_settings();
        true
    }

    pub(crate) fn reset_sidebar_width(&mut self) {
        self.sidebar_state.resize = None;
        self.settings.sidebar_width = config::DEFAULT_SIDEBAR_WIDTH;
        self.save_settings();
    }

    /// Grab strip on the expanded sidebar's right edge. Drag to resize,
    /// double-click to restore the default width.
    pub(crate) fn sidebar_resize_handle(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        // Hidden under workspace popups (palette, Options), which would
        // otherwise lose clicks on the strip's workspace half.
        if !self.settings.quick_access_visible
            || self.sidebar_state.collapsed
            || self.sidebar_state.display_width < 1.0
            || self.overlays.is(Overlay::Options)
            || self.overlays.is(Overlay::CommandPalette)
            || self.overlays.is(Overlay::QuickCommands)
        {
            return None;
        }
        let grabbed = self.sidebar_state.resize.is_some();
        let (base, hovered) = if grabbed {
            (
                accent(self.palette).alpha(0.55),
                accent(self.palette).alpha(0.55),
            )
        } else {
            (motion::transparent(), accent(self.palette).alpha(0.35))
        };
        let handle = motion::animated_hover(
            div().id("sidebar-resize-handle").test_support(),
            "sidebar-resize-handle",
            base,
            hovered,
            window,
            cx,
        )
        .absolute()
        .top_0()
        .bottom_0()
        .left(px(
            self.sidebar_state.display_width - SIDEBAR_RESIZE_HANDLE / 2.0
        ))
        .w(px(SIDEBAR_RESIZE_HANDLE))
        .cursor_col_resize()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, event: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                if event.click_count >= 2 {
                    this.reset_sidebar_width();
                } else {
                    this.begin_sidebar_resize(f32::from(event.position.x));
                }
                cx.notify();
            }),
        );
        Some(handle.into_any_element())
    }

    /// Give the startup window the startup layout's sidebar, before its
    /// first frame so nothing animates. New windows keep the settings.
    pub(crate) fn apply_startup_layout_sidebar(&mut self) {
        if self.settings.startup_mode != crate::config::StartupMode::SavedLayout {
            return;
        }
        let Some(sidebar) = self
            .settings
            .saved_layouts
            .iter()
            .find(|layout| layout.name == self.settings.startup_layout)
            .and_then(|layout| layout.sidebar.clone())
        else {
            return;
        };
        self.apply_layout_sidebar(&sidebar);
        self.sidebar_state.display_width = self.sidebar_target_width();
    }

    pub(crate) fn capture_layout_sidebar(&self) -> LayoutSidebar {
        LayoutSidebar {
            visible: self.settings.quick_access_visible,
            collapsed: self.sidebar_state.collapsed,
            width: config::clamp_sidebar_width(self.settings.sidebar_width),
            closed_groups: self.closed_sidebar_groups(),
        }
    }

    /// Restore a layout's sidebar. The width change animates through
    /// `motion::sidebar_width` on the next frame.
    pub(crate) fn apply_layout_sidebar(&mut self, sidebar: &LayoutSidebar) {
        self.settings.quick_access_visible = sidebar.visible;
        self.sidebar_state.collapsed = sidebar.collapsed;
        self.settings.sidebar_collapsed = sidebar.collapsed;
        self.settings.sidebar_width = config::clamp_sidebar_width(sidebar.width);
        self.apply_closed_sidebar_groups(&sidebar.closed_groups);
        self.settings.sidebar_closed_groups = self.closed_sidebar_groups();
    }

    pub(crate) fn capture_layout_window(window: &Window, cx: &App) -> LayoutWindow {
        LayoutWindow {
            bounds: config::SavedWindowBounds::from_window_bounds(window.window_bounds()),
            display: window
                .display(cx)
                .and_then(|display| display.uuid().ok())
                .map(|uuid| uuid.to_string()),
            placement: placement::normal_rect(window),
        }
    }

    /// Move and resize the open window to a layout's placement: on its saved
    /// monitor when that is still attached, otherwise fitted to the monitor
    /// the window is on now.
    ///
    /// Win32 placement calls send WM_SIZE/WM_MOVE synchronously, and GPUI's
    /// resize handler needs the app, so the move runs from a foreground task
    /// after this update returns. GPUI leaves fullscreen from a queued task
    /// that restores the pre-fullscreen rectangle; the move waits for that.
    pub(crate) fn apply_layout_window(
        layout: &LayoutWindow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target_mode = layout.bounds.mode.clone();
        let fullscreen_now = window.is_fullscreen();
        if fullscreen_now && target_mode == "fullscreen" {
            // Already there; a normal placement would fight the borderless frame.
            return;
        }
        let Some(hwnd) = placement::hwnd(window) else {
            return;
        };
        let saved_monitor = Self::attached_display_id(layout, cx);
        let rect = layout.placement;
        let maximized = target_mode == "maximized";
        let enter_fullscreen = target_mode == "fullscreen";
        if fullscreen_now {
            window.toggle_fullscreen();
        }
        cx.spawn_in(window, async move |this, cx| {
            if fullscreen_now {
                for _ in 0..60 {
                    let still = this
                        .update_in(cx, |_, window, _| window.is_fullscreen())
                        .unwrap_or(false);
                    if !still {
                        break;
                    }
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(16))
                        .await;
                }
            }
            if let Some(rect) = rect {
                placement::apply(hwnd, rect, saved_monitor, maximized);
            }
            if enter_fullscreen {
                let _ = this.update_in(cx, |_, window, _| {
                    if !window.is_fullscreen() {
                        window.toggle_fullscreen();
                    }
                });
            }
        })
        .detach();
    }

    /// The saved monitor's GPUI display id (its HMONITOR), when attached.
    fn attached_display_id(layout: &LayoutWindow, cx: &App) -> Option<u64> {
        layout.display.as_deref().and_then(|uuid| {
            cx.displays()
                .into_iter()
                .find(|display| {
                    display
                        .uuid()
                        .is_ok_and(|candidate| candidate.to_string() == uuid)
                })
                .map(|display| u64::from(display.id()))
        })
    }

    /// Startup window options for a saved layout: its bounds pulled inside
    /// its own monitor when attached (GPUI rejects bounds whose centre is off
    /// the chosen display and falls back to a default size), otherwise
    /// fitted and centred on the primary monitor.
    pub(crate) fn layout_window_options(
        layout: &LayoutWindow,
        cx: &App,
    ) -> (WindowBounds, Option<DisplayId>) {
        let saved = layout.display.as_deref().and_then(|uuid| {
            cx.displays().into_iter().find(|display| {
                display
                    .uuid()
                    .is_ok_and(|candidate| candidate.to_string() == uuid)
            })
        });
        match saved {
            Some(display) => (
                layout
                    .bounds
                    .to_window_bounds_within(Some(display.visible_bounds()), FitMode::Nudge),
                Some(display.id()),
            ),
            None => (
                layout.bounds.to_window_bounds_within(
                    cx.primary_display().map(|display| display.visible_bounds()),
                    FitMode::Centre,
                ),
                None,
            ),
        }
    }
}

#[cfg(windows)]
mod placement {
    use super::fit_window_rect;
    use gpui_kit::Window;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::{
        Foundation::{HWND, POINT, RECT},
        Graphics::Gdi::{
            GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, HMONITOR, MONITORINFO,
            MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY,
        },
        UI::WindowsAndMessaging::{
            GetWindowPlacement, SetWindowPlacement, ShowWindow, SW_MAXIMIZE, SW_SHOWMAXIMIZED,
            SW_SHOWNORMAL, WINDOWPLACEMENT,
        },
    };

    /// The window's HWND as an integer, so it can move into a task.
    pub(super) fn hwnd(window: &Window) -> Option<usize> {
        match HasWindowHandle::window_handle(window).map(|handle| handle.as_raw()) {
            Ok(RawWindowHandle::Win32(handle)) => Some(handle.hwnd.get() as usize),
            _ => None,
        }
    }

    fn get_placement(hwnd: HWND) -> Option<WINDOWPLACEMENT> {
        let mut placement = WINDOWPLACEMENT {
            length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
            ..Default::default()
        };
        // SAFETY: hwnd is a window handle from the caller. placement has its length set, which the API requires, and the call writes only into it.
        (unsafe { GetWindowPlacement(hwnd, &mut placement) } != 0).then_some(placement)
    }

    fn monitor_info(monitor: HMONITOR) -> Option<MONITORINFO> {
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: info has cbSize set, which GetMonitorInfoW requires, and the call writes only into it.
        (unsafe { GetMonitorInfoW(monitor, &mut info) } != 0).then_some(info)
    }

    fn rect_array(rect: RECT) -> [i32; 4] {
        [rect.left, rect.top, rect.right, rect.bottom]
    }

    /// `GetWindowPlacement` works in workspace coordinates, which differ from
    /// screen coordinates by the primary monitor's top/left taskbar.
    fn workspace_offset() -> (i32, i32) {
        // SAFETY: MonitorFromPoint takes a point by value and returns a handle. monitor_info handles a failed lookup.
        let primary = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
        monitor_info(primary).map_or((0, 0), |info| {
            (
                info.rcWork.left - info.rcMonitor.left,
                info.rcWork.top - info.rcMonitor.top,
            )
        })
    }

    /// Work area of `monitor` in workspace coordinates.
    fn work_area(monitor: HMONITOR) -> Option<[i32; 4]> {
        let info = monitor_info(monitor)?;
        let (dx, dy) = workspace_offset();
        let work = rect_array(info.rcWork);
        Some([work[0] - dx, work[1] - dy, work[2] - dx, work[3] - dy])
    }

    pub(super) fn normal_rect(window: &Window) -> Option<[i32; 4]> {
        get_placement(hwnd(window)? as HWND).map(|placement| rect_array(placement.rcNormalPosition))
    }

    /// Must not run inside a GPUI update: the calls below deliver
    /// WM_SIZE/WM_MOVE synchronously to GPUI's window procedure.
    pub(super) fn apply(hwnd: usize, rect: [i32; 4], saved_monitor: Option<u64>, maximized: bool) {
        let hwnd = hwnd as HWND;
        let Some(mut placement) = get_placement(hwnd) else {
            return;
        };
        // SAFETY: hwnd is a window handle from the caller. MonitorFromWindow takes no pointers, and the returned handle is only compared.
        let current_monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
        // GPUI's DisplayId is the HMONITOR value.
        let (monitor, keep_position) = match saved_monitor {
            Some(id) => (id as usize as HMONITOR, true),
            None => (current_monitor, false),
        };
        let Some(work) = work_area(monitor).or_else(|| work_area(current_monitor)) else {
            return;
        };
        let target = fit_window_rect(rect, work, keep_position);
        let was_maximized = placement.showCmd == SW_SHOWMAXIMIZED as u32;
        let current = rect_array(placement.rcNormalPosition);
        if current == target && was_maximized == maximized && monitor == current_monitor {
            return;
        }
        placement.rcNormalPosition = RECT {
            left: target[0],
            top: target[1],
            right: target[2],
            bottom: target[3],
        };
        placement.flags = 0;
        if maximized && was_maximized && monitor == current_monitor {
            // Already maximized here: only the restore rectangle changes.
            placement.showCmd = SW_SHOWMAXIMIZED as u32;
            // SAFETY: placement was filled by get_placement for this same hwnd, and SetWindowPlacement only reads it.
            unsafe { SetWindowPlacement(hwnd, &placement) };
            return;
        }
        // Restore onto the target rectangle first, so a maximize lands on the
        // monitor that rectangle is on.
        placement.showCmd = SW_SHOWNORMAL as u32;
        // SAFETY: placement was filled by get_placement for this same hwnd, and SetWindowPlacement only reads it.
        unsafe { SetWindowPlacement(hwnd, &placement) };
        if maximized {
            // SAFETY: hwnd is a window handle, and ShowWindow takes no pointers.
            unsafe { ShowWindow(hwnd, SW_MAXIMIZE) };
        }
    }
}

#[cfg(not(windows))]
mod placement {
    use gpui_kit::Window;

    pub(super) fn normal_rect(_window: &Window) -> Option<[i32; 4]> {
        None
    }

    pub(super) fn hwnd(_window: &Window) -> Option<usize> {
        None
    }

    pub(super) fn apply(
        _hwnd: usize,
        _rect: [i32; 4],
        _saved_monitor: Option<u64>,
        _maximized: bool,
    ) {
    }
}

#[cfg(test)]
mod unit_tests {
    use super::fit_window_rect;

    #[test]
    fn a_window_on_its_saved_monitor_keeps_its_position() {
        let work = [0, 0, 1920, 1040];
        assert_eq!(
            fit_window_rect([100, 50, 1100, 850], work, true),
            [100, 50, 1100, 850]
        );
    }

    #[test]
    fn a_window_hanging_off_its_monitor_is_nudged_back_inside() {
        let work = [0, 0, 1920, 1040];
        assert_eq!(
            fit_window_rect([1500, 900, 2500, 1700], work, true),
            [920, 240, 1920, 1040]
        );
    }

    #[test]
    fn a_window_from_a_missing_monitor_is_centred_and_shrunk_to_fit() {
        // Saved on a 4K monitor to the right that is no longer attached.
        let work = [0, 0, 1920, 1040];
        assert_eq!(
            fit_window_rect([2000, 100, 4400, 1500], work, false),
            [0, 0, 1920, 1040]
        );
        assert_eq!(
            fit_window_rect([2000, 100, 3000, 900], work, false),
            [460, 120, 1460, 920]
        );
    }
}

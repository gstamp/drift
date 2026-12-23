#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

#[cfg(test)]
mod test_support;

mod action_dispatch;
mod app_assets;
mod app_startup;
mod archives;
mod backend_runtime;
mod clock;
mod cloud_sync;
mod commands;
mod config;
mod content_index;
mod context_menu;
#[cfg(test)]
#[path = "context_menu/interaction_tests.rs"]
mod context_menu_interaction_tests;
mod details_columns;
mod directory_watch;
mod drag_cue;
mod file_history;
mod file_operation_ui;
mod file_operations;
mod fs;
mod git;
mod git_diff;
mod goto;
mod goto_index;
mod ids;
mod inline_rename;
mod instance;
mod keyboard_shortcuts;
mod launch;
mod layout_chrome;
mod layout_persistence;
mod layout_plan;
mod layout_save;
mod listing_refresh;
mod listing_refresh_ui;
mod listing_scope;
mod listing_sort;
mod location_info;
mod model;
mod motion;
mod navigation;
mod operation_impact;
pub(crate) use model::{FilterMode, FolderOrder, GroupBy, SortKey, ViewMode};
mod crash_log;
mod delete_confirm;
#[cfg(test)]
mod error_messages_tests;
mod operation_jobs;
mod operation_lifecycle;
mod operation_recovery;
mod option_controls;
mod overlay;
mod overlay_controller;
mod panel_controller;
mod panel_preferences;
mod panels;
mod path_remapping;
mod photo_layout;
mod platform;
mod portable_archive;
mod portable_devices;
mod portable_search;
#[cfg(test)]
mod portable_tests;
mod portable_transfer;
mod portable_ui;
mod preview;
mod preview_controller;
mod recent_locations;
mod rename;
mod rename_commands;
mod rename_keys;
mod rename_session;
mod rename_text;
mod rename_ui;
mod render;
mod right_drag;
mod scroll;
mod search_ui;
mod selection;
mod selection_indicator;
mod server_dialog;
mod server_ui;
mod services;
mod settings_controller;
mod setup;
mod setup_controller;
mod shell_action_controller;
mod shell_icon_ui;
mod shell_icons;
mod shell_integration;
mod shell_previews;
mod shell_worker;
mod shortcut_links;
mod spring_folders;
mod startup_trace;
mod state;
mod syntax_highlight;
mod tab_controller;
mod tab_transfer;
mod tab_ui;
mod tab_workspace;
mod tabs;
mod taskbar_progress;
#[cfg(test)]
mod tests;
mod text_field;
mod thumbnail_cache;
mod tooltip;
mod virtual_rows;
mod webdav;
mod window_chrome;
mod window_raise;
mod windows_tab_drag;
mod worker;
mod zip_create;

use crate::directory_watch::DirectoryEntryStamp;
use crate::drag_cue::drag_effect;
use commands::palette_actions;
use context_menu::SearchableContextMenu;
use drift_core::search;
use goto::{
    compact_breadcrumb_start, deduplicate_goto_suggestions, goto_cached_search_results,
    goto_completion_parent, goto_highlighted_text, goto_input_is_path, goto_match_rank,
    goto_paths_equal, goto_search_root, normalize_goto_input, parse_search_query,
};
#[cfg(test)]
use goto::{compact_breadcrumb_start_with_roots, expand_percent_variables};
use gpui_kit::assets::IconName;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollbarAxis;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{
    ElementExt, Icon, MotionTokens, Sizable, Theme, ThemeMode, TitleBar, TITLE_BAR_HEIGHT,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::TestSupportExt as _;
use gpui_kit::*;
use listing_sort::{compare_file_entries, natural_name_cmp};
use overlay::{Overlay, Overlays};
use panels::{PanelId, PanelNode, PanelView, SplitDir};
use path_remapping::{remap_listing_refresh_states, PathMoveIndex};
use scroll::DriftScrollableElement as _;
use search::SearchIndex;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant, SystemTime};
use tab_workspace::{Placement as TabPlacement, SplitEdge as TabSplitEdge};
use tabs::{TabId, Tabs};
use window_chrome::TitlebarControl as _;

#[cfg(test)]
const SIDEBAR_WIDTH: f32 = config::DEFAULT_SIDEBAR_WIDTH;
const SIDEBAR_COLLAPSED_WIDTH: f32 = 48.0;
const SIDEBAR_CHILD_INDENT: f32 = 16.0;
const SPLIT_DIVIDER_SIZE: f32 = 8.0;
/// Ground visible around the panel and Inspector cards, right and bottom of
/// the workspace. The sidebar side has its own padding.
const WORKSPACE_GUTTER: f32 = 8.0;
/// Corner radius of the panel and Inspector cards.
const CARD_RADIUS: f32 = 10.0;
const PREVIEW_MIN_WIDTH: f32 = 260.0;
const PREVIEW_MIN_WIDTH_RATIO: f32 = 0.28;
const PREVIEW_MIN_LIST_WIDTH: f32 = 260.0;
const LIST_VIEW_COLUMN_WIDTH: f32 = 300.0;
const QUICK_COMMANDS_MAX_HEIGHT: f32 = 420.0;
const MINIMAP_WIDTH: f32 = 96.0;
const INSPECTOR_DETAILS_HEIGHT: f32 = 260.0;
const MINIMAP_HEIGHT: f32 = 72.0;
const MINIMAP_MIN_MARKER: f32 = 0.04;
/// Height of a panel's navigation row, including its top padding.
const NAV_ROW_HEIGHT: f32 = 44.0;
/// Height of the folder title row under the navigation row.
const TITLE_ROW_HEIGHT: f32 = 40.0;
/// Below this panel width an idle, empty filter folds to its `›` prompt.
const FILTER_FOLD_WIDTH: f32 = 820.0;
/// Monospace face for the path in the address field.
const ADDRESS_FONT: &str = "Cascadia Mono";
// Navigation row, folder title, column header, and footer per panel.
const LIST_PANEL_CHROME_HEIGHT: f32 = NAV_ROW_HEIGHT + TITLE_ROW_HEIGHT + 28.0 + 30.0;
// A component plus separator consumes at least two UTF-16 units; this is above
// the nesting depth reachable within Windows' extended path-length limit.
const BREADCRUMB_HOLD_DELAY: Duration = Duration::from_millis(400);

struct BreadcrumbPress {
    panel: PanelId,
    target: String,
    origin: Point<Pixels>,
    opened: bool,
}

// Icon-view card metrics, in rem at 100% content zoom. Name lines use an
// explicit line height so the reserved card height matches what is painted.
const GRID_CARD_PADDING_REM: f32 = 0.125;
const GRID_CARD_INNER_GAP_REM: f32 = 0.125;
const GRID_SPACING_REM: f32 = 0.25;
const GRID_NAME_LINES: usize = 2;
const GRID_NAME_FONT_REM: f32 = 0.8125;
const GRID_SIZE_FONT_REM: f32 = 0.75;
const GRID_TEXT_LINE_HEIGHT: f32 = 1.2;

/// Pixel layout for one icon-view card. Every field is already scaled by the
/// content zoom, so the renderer and the scroll geometry share one source.
#[derive(Clone, Copy, Debug, PartialEq)]
struct GridCardLayout {
    card_width: f32,
    icon_box: f32,
    glyph: f32,
    padding: f32,
    inner_gap: f32,
    spacing: f32,
    name_font: f32,
    name_line: f32,
    size_font: f32,
    size_line: f32,
}

impl GridCardLayout {
    fn new(size: &str, rem: f32, scale: f32) -> Self {
        let (card_width, glyph, icon_box) = match size {
            "small" => (96.0, 20.0, 40.0),
            "large" => (168.0, 38.0, 76.0),
            "extra-large" => (216.0, 50.0, 100.0),
            _ => (124.0, 27.0, 54.0),
        };
        let name_font = rem * GRID_NAME_FONT_REM * scale;
        let size_font = rem * GRID_SIZE_FONT_REM * scale;
        Self {
            card_width: card_width * scale,
            icon_box: icon_box * scale,
            glyph: glyph * scale,
            padding: rem * GRID_CARD_PADDING_REM * scale,
            inner_gap: rem * GRID_CARD_INNER_GAP_REM * scale,
            spacing: rem * GRID_SPACING_REM * scale,
            name_font,
            name_line: name_font * GRID_TEXT_LINE_HEIGHT,
            size_font,
            size_line: size_font * GRID_TEXT_LINE_HEIGHT,
        }
    }

    /// Height of the name block: exactly `GRID_NAME_LINES` lines.
    fn name_height(&self) -> f32 {
        self.name_line * GRID_NAME_LINES as f32
    }

    fn card_height(&self) -> f32 {
        self.padding * 2.0
            + self.icon_box
            + self.inner_gap * 2.0
            + self.name_height()
            + self.size_line
    }
}

fn reveal_scroll_region(scroll: &ScrollHandle, viewport: (f32, f32), region: ScreenRect) {
    let offset = scroll.offset();
    let max = scroll.max_offset();
    let axis = |current: f32, start: f32, extent: f32, viewport: f32, maximum: f32| {
        if extent == 0.0 {
            return current;
        }
        (if start < current {
            start
        } else if start + extent > current + viewport {
            start + extent - viewport
        } else {
            current
        })
        .clamp(0.0, maximum.max(0.0))
    };
    let x = axis(
        -f32::from(offset.x),
        region.0,
        region.2,
        viewport.0,
        f32::from(max.x),
    );
    let y = axis(
        -f32::from(offset.y),
        region.1,
        region.3,
        viewport.1,
        f32::from(max.y),
    );
    scroll.set_offset(point(px(-x), px(-y)));
}

type ScreenRect = (f32, f32, f32, f32);
pub(crate) type PanelSelectionBounds = Rc<RefCell<HashMap<(PanelId, usize), Bounds<Pixels>>>>;
pub(crate) type DirectoryPollBatch = Vec<(PathBuf, DirectoryStamp)>;
pub(crate) type DirectoryPollSender = Sender<Vec<PathBuf>>;
pub(crate) type DirectoryPollReceiver = Receiver<DirectoryPollBatch>;
type DetailsColumnScrolls = Rc<RefCell<HashMap<PanelId, (Option<PathBuf>, ScrollHandle)>>>;
type ListViewportBounds = Rc<RefCell<HashMap<PanelId, ScreenRect>>>;

fn display_file_name(name: &str, is_folder: bool, show_file_extensions: bool) -> String {
    // A shortcut's `.lnk` suffix is never useful in a listing: the link
    // shows the link name and its target, not the shell file extension.
    let hide_shortcut_suffix = !is_folder && name.to_ascii_lowercase().ends_with(".lnk");
    if is_folder || (show_file_extensions && !hide_shortcut_suffix) {
        return name.to_string();
    }

    Path::new(name)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .filter(|stem| !stem.is_empty())
        .unwrap_or(name)
        .to_string()
}

/// Short label for a resolved shortcut target. Profile-relative paths drop the
/// drive and user folder, giving a compact form.
fn shortcut_target_label(target: &Path) -> String {
    if let Some(home) = panels::profile_home() {
        if let Ok(relative) = target.strip_prefix(&home) {
            let label = relative.to_string_lossy().replace('/', "\\");
            if !label.is_empty() {
                return label;
            }
        }
    }
    target.to_string_lossy().into_owned()
}

fn toggle_window_zoom(window: &mut Window) {
    if window.is_maximized() {
        #[cfg(target_os = "windows")]
        {
            use windows::Win32::UI::WindowsAndMessaging::{
                GetForegroundWindow, ShowWindowAsync, SW_RESTORE,
            };

            // SAFETY: GetForegroundWindow takes no pointers and returns a handle value. ShowWindowAsync takes a handle and a plain flag.
            let hwnd = unsafe { GetForegroundWindow() };
            if !hwnd.0.is_null() {
                // SAFETY: hwnd is the non-null window handle from GetForegroundWindow above.
                let _ = unsafe { ShowWindowAsync(hwnd, SW_RESTORE) };
            }
        }
        #[cfg(not(target_os = "windows"))]
        window.zoom_window();
    } else {
        window.zoom_window();
    }
}

fn toggle_window_fullscreen(window: &mut Window) {
    window.toggle_fullscreen();
}

fn apply_window_round_corners(window: &Window, enabled: bool) {
    #[cfg(windows)]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use windows::Win32::Graphics::Dwm::{
            DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND, DWMWCP_ROUND,
        };
        if let Ok(handle) = HasWindowHandle::window_handle(window) {
            if let RawWindowHandle::Win32(handle) = handle.as_raw() {
                let preference = if enabled {
                    DWMWCP_ROUND
                } else {
                    DWMWCP_DONOTROUND
                };
                // SAFETY: handle.hwnd is the window this function was given. The attribute pointer addresses a live preference value of the size passed.
                let _ = unsafe {
                    DwmSetWindowAttribute(
                        windows::Win32::Foundation::HWND(handle.hwnd.get() as *mut _),
                        DWMWA_WINDOW_CORNER_PREFERENCE,
                        std::ptr::addr_of!(preference).cast::<std::ffi::c_void>(),
                        std::mem::size_of_val(&preference) as u32,
                    )
                };
            }
        }
    }
    #[cfg(not(windows))]
    let _ = (window, enabled);
}

fn preview_pane_width(leaf_width: f32, ratio: f32) -> f32 {
    let available = (leaf_width - SPLIT_DIVIDER_SIZE).max(0.0);
    let min_width = PREVIEW_MIN_WIDTH.min(available * PREVIEW_MIN_WIDTH_RATIO);
    let max_width = (available - PREVIEW_MIN_LIST_WIDTH)
        .max(available * 0.5)
        .min(available);
    (available * ratio).clamp(min_width, max_width.max(min_width))
}

fn panel_path_scroll_id(id: PanelId, view: &str, path: &Path) -> SharedString {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    path.hash(&mut hasher);
    SharedString::from(format!("p{id}-{view}-scroll-{:016x}", hasher.finish()))
}

fn active_panel_ordinal(leaves: &[PanelId], active: PanelId) -> Option<u32> {
    leaves
        .iter()
        .position(|panel| *panel == active)
        .and_then(|ordinal| u32::try_from(ordinal).ok())
}

fn panel_from_ordinal(leaves: &[PanelId], ordinal: Option<u32>) -> Option<PanelId> {
    ordinal.and_then(|ordinal| leaves.get(ordinal as usize).copied())
}

fn system_theme_changed(scheme: &str, previous_dark: bool, current_dark: bool) -> bool {
    scheme == "system" && previous_dark != current_dark
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ImageMinimapBounds {
    viewport: Option<(f32, f32, f32, f32)>,
    map: Option<(f32, f32, f32, f32)>,
    image_size: (f32, f32),
}

impl Default for ImageMinimapBounds {
    fn default() -> Self {
        Self {
            viewport: None,
            map: None,
            image_size: (1.0, 1.0),
        }
    }
}

fn point_in_rect(rect: (f32, f32, f32, f32), point: (f32, f32)) -> bool {
    point.0 >= rect.0
        && point.0 <= rect.0 + rect.2
        && point.1 >= rect.1
        && point.1 <= rect.1 + rect.3
}

fn point_is_blank_listing(
    point: (f32, f32),
    listing: (f32, f32, f32, f32),
    item_rects: &[(f32, f32, f32, f32)],
) -> bool {
    point_in_rect(listing, point) && !item_rects.iter().any(|rect| point_in_rect(*rect, point))
}

fn point_is_blank_live_listing(
    point: (f32, f32),
    live_panels: &HashSet<PanelId>,
    listing_bounds: &HashMap<PanelId, (f32, f32, f32, f32)>,
    item_bounds: &HashMap<(PanelId, usize), (f32, f32, f32, f32)>,
) -> bool {
    listing_bounds.iter().any(|(panel, listing)| {
        if !live_panels.contains(panel) {
            return false;
        }
        let item_rects: Vec<_> = item_bounds
            .iter()
            .filter(|((item_panel, _), _)| item_panel == panel)
            .map(|(_, bounds)| *bounds)
            .collect();
        point_is_blank_listing(point, *listing, &item_rects)
    })
}

fn quick_commands_popup_origin(
    anchor: Option<(f32, f32)>,
    main_size: (f32, f32),
    popup_size: (f32, f32),
) -> (f32, f32) {
    let margin = 8.0;
    let max_left = (main_size.0 - popup_size.0 - margin).max(margin);
    let max_top = (main_size.1 - popup_size.1 - margin).max(margin);
    let desired = anchor.map_or(
        ((main_size.0 - popup_size.0 - 12.0).max(margin), margin),
        |(x, y)| (x + 12.0, y + 12.0),
    );
    (
        desired.0.clamp(margin, max_left),
        desired.1.clamp(margin, max_top),
    )
}

fn clear_saved_state(settings: &mut config::Settings, category: &str) {
    match category {
        "bookmarks" => {
            settings.bookmarks.clear();
            settings.bookmark_labels.clear();
        }
        "recents" => {
            settings.recents.clear();
            settings.recent_items.clear();
        }
        "folder-views" => settings.folder_views.clear(),
        _ => {}
    }
}

fn adjacent_panel(leaves: &[PanelId], active: PanelId, delta: isize) -> Option<PanelId> {
    let index = leaves.iter().position(|panel| *panel == active)?;
    let neighbor = index.checked_add_signed(delta)?;
    leaves.get(neighbor).copied()
}

fn inherited_folder_value<T: Copy>(
    folder_views: &HashMap<String, config::FolderViewSettings>,
    path: &Path,
    select: impl Fn(&config::FolderViewSettings) -> Option<T>,
) -> Option<T> {
    let mut cursor = Some(path.to_path_buf());
    let mut is_current = true;
    while let Some(path) = cursor {
        let key = path.to_string_lossy().to_lowercase();
        if let Some(preferences) = folder_views.get(&key) {
            let scope = preferences.scope.as_deref().unwrap_or("hierarchy");
            if is_current || scope == "hierarchy" {
                if let Some(value) = select(preferences) {
                    return Some(value);
                }
            }
        }
        cursor = path.parent().map(Path::to_path_buf);
        is_current = false;
    }
    None
}

// light theme (Sirius-style)
fn bg_main(p: config::Resolved) -> Rgba {
    p.main
}
fn bg_sidebar(p: config::Resolved) -> Rgba {
    p.sidebar
}
fn bg_tabbar(p: config::Resolved) -> Rgba {
    p.tabbar
}
fn bg_tab_active(p: config::Resolved) -> Rgba {
    p.tab_active
}
fn bg_hover(p: config::Resolved) -> Rgba {
    p.hover
}
fn window_control_hover(p: config::Resolved) -> Rgba {
    if bg_tabbar(p).r > 0.5 {
        rgb(0xd6d6d6)
    } else {
        bg_hover(p)
    }
}
fn border_c(p: config::Resolved) -> Rgba {
    p.border
}
fn text_main(p: config::Resolved) -> Rgba {
    p.text
}
fn text_dim(p: config::Resolved) -> Rgba {
    p.dim
}
fn text_faint(p: config::Resolved) -> Rgba {
    p.faint
}
fn accent(p: config::Resolved) -> Rgba {
    p.accent
}
/// Errors and destructive actions.
fn danger() -> Rgba {
    rgb(0xc43e3e)
}
/// Work waiting for the user, such as a Move asking about name clashes.
fn warning() -> Rgba {
    rgb(0xd19a1f)
}
fn folder_yellow(p: config::Resolved) -> Rgba {
    p.folder
}
/// Window ground behind the panel and Inspector cards.
fn bg_ground(p: config::Resolved) -> Rgba {
    p.ground
}
/// Fill for selected listing rows.
fn bg_selection(p: config::Resolved) -> Rgba {
    p.selection
}
/// The current location in the sidebar, lifted off the ground.
fn bg_sidebar_active(p: config::Resolved) -> Rgba {
    config::mix(bg_ground(p), bg_main(p), 0.55)
}
/// Every other Details row when alternating row colors are on.
fn bg_alt_row(p: config::Resolved) -> Rgba {
    config::mix(bg_main(p), text_main(p), 0.025)
}
/// Back tab of the folder glyph.
fn folder_tab(p: config::Resolved) -> Rgba {
    p.folder_tab
}

/// Switch gpui-kit's light or dark theme, then repaint its inputs, menus
/// and buttons from the active Drift palette so they match the window.
/// Call after the palette changes.
fn apply_kit_theme(dark: bool, p: config::Resolved, cx: &mut App) {
    Theme::change(
        if dark {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        },
        None,
        cx,
    );
    let hsla = |color: Rgba| -> Hsla { color.into() };
    let accent_hover = config::mix(p.accent, p.main, 0.15);
    let accent_active = config::mix(p.accent, p.text, 0.15);
    let hover_strong = config::mix(p.hover, p.text, 0.06);
    Theme::update(cx, |theme| {
        let c = &mut theme.colors;
        c.background = hsla(p.main);
        c.foreground = hsla(p.text);
        c.border = hsla(p.border);
        c.input = hsla(p.border);
        c.ring = hsla(p.accent);
        c.caret = hsla(p.accent);
        c.link = hsla(p.accent);
        c.selection = hsla(p.accent).opacity(0.3);
        c.accent = hsla(p.hover);
        c.accent_foreground = hsla(p.text);
        c.popover = hsla(p.main);
        c.popover_foreground = hsla(p.text);
        c.muted = hsla(p.hover);
        c.muted_foreground = hsla(p.dim);
        c.list = hsla(p.main);
        c.list_hover = hsla(p.hover);
        c.list_active = hsla(p.selection);
        c.list_active_border = hsla(p.accent);
        c.secondary = hsla(p.hover);
        c.secondary_hover = hsla(hover_strong);
        c.secondary_active = hsla(hover_strong);
        c.secondary_foreground = hsla(p.text);
        // The accent is light in dark schemes, so text on it uses the card
        // color rather than white.
        c.primary = hsla(p.accent);
        c.primary_hover = hsla(accent_hover);
        c.primary_active = hsla(accent_active);
        c.primary_foreground = hsla(p.main);
        c.button_primary = hsla(p.accent);
        c.button_primary_hover = hsla(accent_hover);
        c.button_primary_active = hsla(accent_active);
        c.button_primary_foreground = hsla(p.main);
        c.switch = hsla(p.border);
        c.slider_bar = hsla(p.accent);
        c.slider_thumb = hsla(p.main);
        c.progress_bar = hsla(p.accent);
    });
}

fn apply_motion_setting(cx: &mut App, animations_enabled: bool) {
    cx.set_reduce_motion(!animations_enabled);
    Theme::update(cx, |theme| {
        // Drift's own animations and the component theme share one set of
        // tiers, so tuning or disabling motion is a single-place change.
        theme.motion = if animations_enabled {
            MotionTokens {
                duration_fast: motion::DURATION_FAST,
                duration_normal: motion::DURATION_NORMAL,
                duration_slow: motion::DURATION_SLOW,
                ..Default::default()
            }
        } else {
            MotionTokens {
                duration_instant: Duration::ZERO,
                duration_fast: Duration::ZERO,
                duration_normal: Duration::ZERO,
                duration_slow: Duration::ZERO,
                spring_control: gpui_kit::base::Spring::new(Duration::ZERO),
                spring_move: gpui_kit::base::Spring::new(Duration::ZERO),
                distance_short: rems(0.0),
                distance_medium: rems(0.0),
                ..Default::default()
            }
        };
    });
}

fn is_image_name(name: &str) -> bool {
    let extension = name.rsplit('.').next().unwrap_or("");
    Img::extensions()
        .iter()
        .any(|supported| supported.eq_ignore_ascii_case(extension))
}

/// Whether the inspector offers its reading controls — wrap, whitespace, line
/// numbers, and filter — for a listing entry. Text and code previews are read
/// directly while image, document, and icon previews have no text surface. The
/// toolbar and the command palette both ask here so their controls stay in step.
fn has_text_controls(name: &str, is_folder: bool) -> bool {
    !is_folder && !is_image_name(name) && preview::supports_text(name)
}

fn thumbnail_policy(path: &Path, settings: &config::Settings) -> bool {
    if fs::volume::is_network_location(path) {
        settings.load_thumbnails_network
    } else if fs::volume::is_local_disk_path(path) {
        settings.load_thumbnails_local_disks
    } else {
        settings.load_thumbnails_removable
    }
}

fn thumbnail_policy_optional(path: Option<&Path>, settings: &config::Settings) -> bool {
    path.is_some_and(|path| thumbnail_policy(path, settings))
}

fn thumbnail_policy_portable(
    item: &portable_devices::PortableItemRef,
    settings: &config::Settings,
) -> bool {
    if crate::webdav::is_server_device(&item.device_id) {
        settings.load_thumbnails_network
    } else {
        settings.load_thumbnails_removable
    }
}

/// Icon plus tint for a file or folder. Common file types receive a semantic
/// glyph while image files use their actual thumbnail where available.
fn file_icon_for(name: &str, is_folder: bool, palette: config::Resolved) -> (IconName, Rgba) {
    if is_folder {
        return match name {
            "Music" => (IconName::Disc3, rgb(0xd9534f)),
            "Pictures" => (IconName::Image, rgb(0x3b82f6)),
            "Videos" => (IconName::Clapperboard, rgb(0x8e5bd6)),
            "Desktop" | "This PC" => (IconName::Monitor, rgb(0x3b82f6)),
            "Downloads" => (IconName::Download, rgb(0x22a355)),
            "Documents" => (IconName::FileText, text_dim(palette)),
            "Favorites" => (IconName::Star, folder_yellow(palette)),
            "$Recycle.Bin" => (IconName::Trash, rgb(0x888888)),
            _ => (IconName::Folder, folder_yellow(palette)),
        };
    }
    if is_image_name(name) {
        return (IconName::FileImage, rgb(0x6b7280));
    }
    match name
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_lowercase()
        .as_str()
    {
        "mp4" | "mkv" | "avi" | "mov" | "wmv" => (IconName::Clapperboard, rgb(0x8e5bd6)),
        "mp3" | "flac" | "wav" | "ogg" | "m4a" => (IconName::Disc3, rgb(0xd9534f)),
        "zip" | "7z" | "rar" | "tar" | "gz" | "bz2" | "xz" | "zst" | "cab" | "iso" => {
            (IconName::FileArchive, rgb(0x9a6b3f))
        }
        "csv" | "xls" | "xlsx" | "ods" => (IconName::FileSpreadsheet, rgb(0x25805a)),
        "ppt" | "pptx" | "odp" => (IconName::Presentation, rgb(0xd45b35)),
        "exe" | "com" | "msi" | "appx" | "msix" => (IconName::AppWindow, rgb(0x2f65b0)),
        "dll" | "sys" | "ocx" => (IconName::FileCog, rgb(0x68778c)),
        "bat" | "cmd" | "ps1" | "psm1" | "sh" | "bash" | "zsh" => {
            (IconName::FileTerminal, rgb(0x32855e))
        }
        "ttf" | "otf" | "woff" | "woff2" => (IconName::FileType, rgb(0x7655a6)),
        "lnk" | "url" => (IconName::Link, rgb(0x4382a7)),
        "doc" | "docx" | "odt" | "rtf" | "pdf" => (IconName::FileText, rgb(0x2f65b0)),
        "rs" | "js" | "jsx" | "ts" | "tsx" | "py" | "go" | "java" | "kt" | "c" | "h" | "cpp"
        | "cs" | "rb" | "php" | "swift" | "html" | "htm" | "css" | "scss" | "json" | "toml"
        | "yaml" | "yml" | "xml" | "sql" | "md" => (IconName::FileCode, rgb(0x6f65a8)),
        _ if preview::supports(name) => (IconName::FileText, text_dim(palette)),
        _ => (IconName::File, rgb(0x3b82f6)),
    }
}

/// Renders a shell bitmap — a document's first page or the file's large icon —
/// at its native size, centred.
#[derive(Clone)]
enum NamePrompt {
    Rename {
        paths: Vec<PathBuf>,
        index: usize,
    },
    NewFolder(PathBuf),
    NewFile(PathBuf),
    /// Rename an item on a portable device.
    PortableRename(portable_devices::PortableItemRef),
    /// Rename selected device items one after another.
    PortableRenameSequence {
        items: Vec<portable_devices::PortableItemRef>,
        index: usize,
    },
    /// Create a folder in a portable-device folder.
    PortableNewFolder(portable_devices::PortableItemRef),
    /// Create an empty file in a portable-device folder.
    PortableNewFile(portable_devices::PortableItemRef),
}

struct BatchRenameContext {
    panel: PanelId,
    tab: Option<TabId>,
    directory: PathBuf,
    operations: Vec<(PathBuf, PathBuf)>,
    unchanged: usize,
    select_completed: bool,
}

#[derive(Clone)]
struct FileDrag {
    paths: Vec<PathBuf>,
    /// The members of `paths` known to be folders, filled by the drag source
    /// from the rows it lists so drop targets never have to stat the disk.
    folders: Vec<PathBuf>,
    /// Items on a phone or camera. They have no filesystem paths.
    portable: Vec<portable_transfer::PortableSource>,
}

/// Payload for dragging a sidebar bookmark row to reorder it.
#[derive(Clone)]
struct BookmarkDrag {
    index: usize,
    label: String,
}

#[derive(Clone)]
struct DetailsColumnDrag {
    panel_id: PanelId,
    column: String,
}

#[derive(Clone)]
struct DetailsColumnMenu {
    panel_id: PanelId,
    column: String,
}

#[derive(Clone, Copy)]
enum DetailsColumnAction {
    ShiftLeft,
    ShiftRight,
    SizeColumn,
    SizeAllColumns,
    CloseColumn,
    RestoreDefault,
    RestoreFactory,
}

#[derive(Clone)]
pub(crate) struct ColumnResizeDrag {
    panel_id: PanelId,
    column: String,
    start_x: f32,
    start_width: f32,
}

#[derive(Clone)]
pub(crate) struct SplitDrag {
    target: SplitDragTarget,
    dir: SplitDir,
    start_position: f32,
    start_ratio: f32,
    extent: f32,
}

#[derive(Clone)]
pub(crate) struct SelectionSweep {
    panel_id: PanelId,
    start_idx: usize,
    last_idx: usize,
    select: bool,
    start_x: f32,
    start_y: f32,
    order: Vec<usize>,
}

#[derive(Clone)]
pub(crate) struct TreeSelectionSweep {
    panel_id: PanelId,
    start_idx: usize,
    last_idx: usize,
    select: bool,
    start_x: f32,
    start_y: f32,
    order: Vec<PathBuf>,
}

#[derive(Clone)]
pub(crate) struct RectangleSelection {
    panel_id: PanelId,
    start_x: f32,
    start_y: f32,
    current_x: f32,
    current_y: f32,
    initial_selection: Vec<crate::model::Location>,
    tree_initial_selection: Option<Vec<PathBuf>>,
    additive: bool,
    moved: bool,
}

#[derive(Clone)]
enum SplitDragTarget {
    Panel(Vec<bool>),
    Inspector(PanelId),
}

pub(crate) struct DirectoryRetryComplete {
    path: PathBuf,
    generation: u64,
    show_hidden: bool,
    show_system_files: bool,
    result: fs::DirectoryReadResult,
}

struct GoToReadComplete {
    path: PathBuf,
    generation: u64,
    show_hidden: bool,
    show_system_files: bool,
    result: fs::DirectoryReadResult,
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
enum GoToSection {
    Recents,
    Bookmarks,
    Storage,
    Places,
}

impl GoToSection {
    fn label(self) -> &'static str {
        match self {
            Self::Recents => "Recents",
            Self::Bookmarks => "Bookmarks",
            Self::Storage => "Storage",
            Self::Places => "Places",
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::Recents => "recents",
            Self::Bookmarks => "bookmarks",
            Self::Storage => "storage",
            Self::Places => "places",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct GoToSuggestion {
    label: String,
    path: String,
    detail: String,
    is_folder: bool,
    section: Option<GoToSection>,
}

impl GoToSuggestion {
    fn path(path: String, label: String, detail: String, is_folder: bool) -> Self {
        Self {
            label,
            path,
            detail,
            is_folder,
            section: None,
        }
    }

    fn in_section(
        path: String,
        label: String,
        detail: String,
        is_folder: bool,
        section: GoToSection,
    ) -> Self {
        Self {
            label,
            path,
            detail,
            is_folder,
            section: Some(section),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GoToTargetKind {
    Folder,
    File,
    Other,
}

#[derive(Clone, PartialEq, Eq)]
struct SearchQueryKey {
    root: PathBuf,
    query: String,
    extension: Option<String>,
    offset: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum DirectoryStamp {
    Readable(Vec<DirectoryEntryStamp>),
    Unavailable(std::io::ErrorKind),
}

#[derive(Clone, PartialEq)]
struct FolderTotals {
    bytes: u64,
    folders: u64,
    files: u64,
    /// False when part of the folder could not be read, so the counts are a
    /// lower bound (shown with "≥").
    complete: bool,
}

/// Display strings for one row. They are formatted once when the row is built
/// and only read while painting, sorting and filtering.
#[derive(Clone, PartialEq)]
struct EntryView {
    name: SharedString,
    kind: SharedString,
    created: SharedString,
    modified: SharedString,
    accessed: SharedString,
    /// Deleted timestamp for virtual Recycle Bin entries; `--` otherwise.
    deleted: SharedString,
    /// Original folder for virtual Recycle Bin entries; `--` otherwise.
    original_location: SharedString,
    folders: SharedString,
    files: SharedString,
    filesystem: SharedString,
    free_space: SharedString,
    size: SharedString,
    volume_usage: SharedString,
    folder_usage: SharedString,
}

/// One row of a panel: the view strings plus the raw values they were made from.
#[derive(Clone, PartialEq)]
struct FileEntry {
    view: EntryView,
    /// An explicit target for virtual rows such as discovered network shares.
    path: Option<PathBuf>,
    /// WPD object identity for portable-device rows. These are never OS paths.
    portable_target: Option<portable_devices::PortableItemRef>,
    created_secs: Option<u64>,
    accessed_secs: Option<u64>,
    deleted_secs: Option<u64>,
    mord: u64,
    modified_time: Option<SystemTime>,
    size_bytes: Option<u64>,
    size_mb: f32,
    folder_totals: Option<FolderTotals>,
    /// Total and available bytes for a volume row.
    volume_bytes: Option<(u64, u64)>,
    is_folder: bool,
    cloud_status: cloud_sync::CloudFileStatus,
}

pub(crate) struct PendingExternalRefresh {
    changed: HashSet<PathBuf>,
    inactive_tab_snapshots: Vec<listing_refresh::InactiveTabRefresh>,
    selections: HashMap<PanelId, listing_refresh::ExternalSelectionSnapshot>,
}

fn row_target_path(current_dir: Option<&Path>, entry: &FileEntry) -> Option<PathBuf> {
    if entry.portable_target.is_some() {
        return None;
    }
    // Recycle Bin rows carry shell item IDs in `entry.path`; those are not
    // filesystem paths and must never reach ordinary file operations.
    if current_dir.is_some_and(fs::is_recycle_bin_path) {
        return None;
    }
    entry
        .path
        .clone()
        .or_else(|| current_dir.map(|dir| dir.join(entry.view.name.as_ref())))
        .or_else(|| fs::resolve_place(entry.view.name.as_ref()))
}

fn recycle_bin_allows_action(id: &str) -> bool {
    matches!(
        id,
        "file.restore-trash"
            | "file.restore-trash-all"
            | "file.undo"
            | "file.redo"
            | "file.empty-trash"
            | "refresh"
            | "navigation.up"
            | "navigation.back"
            | "navigation.forward"
            | "file.copy-path"
            | "file.copy-path-smart"
            | "selection.toggle-cursor"
            | "selection.cursor-up"
            | "selection.cursor-down"
    ) || !(id.starts_with("file.")
        || id.starts_with("rename.")
        || matches!(id, "preview.toggle" | "inspector.toggle"))
}

/// Files handed to another app by drag. Items inside archives are extracted
/// first, because other apps cannot read inside an archive. GPUI asks for this
/// only when a drag leaves Drift, so drags between panels never extract.
fn external_drag_files(paths: &[PathBuf]) -> Option<ExternalDragPayload> {
    let paths = if paths.iter().any(|path| archives::is_member(path)) {
        let (members, mut regular): (Vec<PathBuf>, Vec<PathBuf>) = paths
            .iter()
            .cloned()
            .partition(|path| archives::is_member(path));
        let (_, staged) = archives::stage(&members).ok()?;
        regular.extend(staged.into_iter().map(|(_, staged)| staged));
        regular
    } else {
        paths.to_vec()
    };
    Some(ExternalDragPayload::Files(FileDragPaths::new(
        paths.into_iter().map(|path| {
            let is_dir = path.is_dir();
            (path, is_dir)
        }),
    )))
}

/// Archives are read-only: commands that would create, rename, move or delete
/// items inside one are refused there.
fn archive_location_allows_action(id: &str) -> bool {
    !matches!(
        id,
        "file.cut"
            | "file.compress"
            | "file.delete"
            | "file.permanent-delete"
            | "file.duplicate"
            | "file.new-folder"
            | "file.new-file"
            | "file.paste"
            | "file.paste-shortcut"
            | "file.move-next-panel"
            | "file.move-previous-panel"
    ) && !id.starts_with("rename.")
}

fn server_location_allows_action(id: &str) -> bool {
    if id.starts_with("file.") {
        return matches!(
            id,
            "file.open"
                | "file.pin"
                | "file.copy-path"
                | "file.copy-path-smart"
                | "file.properties"
                | "file.reveal"
                | "file.undo"
                | "file.redo"
        );
    }
    !id.starts_with("rename.")
        && !matches!(id, "search.open" | "search.fuzzy" | "listing.subfolders")
}

fn is_recycle_bin_input(value: &str) -> bool {
    value.eq_ignore_ascii_case("$Recycle.Bin") || fs::is_recycle_bin_path(Path::new(value))
}

fn character_key_action_control(
    selected: config::CharacterKeyAction,
    cx: &mut Context<Drift>,
) -> AnyElement {
    use config::CharacterKeyAction as Key;
    let (label, next) = match selected {
        Key::SelectTypedItem => ("Character keys: Select Typed Item", Key::TriggerHotkey),
        Key::TriggerHotkey => ("Character keys: Trigger Hotkey", Key::TypeInFilter),
        Key::TypeInFilter => ("Character keys: Type In Filter", Key::SelectTypedItem),
    };
    div()
        .id("character-key-action")
        .flex()
        .flex_row()
        .items_center()
        .gap_1()
        .cursor_pointer()
        .on_click(cx.listener(move |this, _, _, cx| {
            this.settings.character_key_action = next;
            this.save_settings();
            cx.notify();
        }))
        .child(label)
        .into_any_element()
}

#[derive(Clone)]
struct PendingContextMenu {
    panel_id: PanelId,
    background: Option<PathBuf>,
}

#[derive(Clone, Default)]
pub(crate) struct ListingRefreshState {
    directory: Option<PathBuf>,
    selected_paths: HashSet<PathBuf>,
    selection_anchor_path: Option<PathBuf>,
    preview_path: Option<PathBuf>,
}

struct TreeRowsOptions<'a> {
    sort_key: SortKey,
    sort_ascending: bool,
    folder_order: FolderOrder,
    recent_items: &'a [String],
    recents: &'a [String],
}

struct Drift {
    panels: std::collections::HashMap<PanelId, PanelView>,
    tree: PanelNode,
    tab_ui: tab_ui::TabUi,
    location_info_cache: location_info::Cache,
    active: PanelId,
    /// Issues panel IDs. Owned here, so an ID is never reused (P3.7).
    panel_ids: ids::IdGen<PanelId>,
    /// Issues tab IDs for every panel. Owned here, so IDs are unique across panels.
    tab_ids: ids::IdGen<tabs::TabId>,
    backend: Box<dyn fs::FsBackend>,
    datasets: std::collections::HashMap<String, Vec<FileEntry>>,
    previews: state::previews::Previews,
    thumbnails: state::thumbnails::Thumbnails,
    photo_dimensions: state::photo_dimensions::PhotoDimensions,
    photo_layouts: state::photo_layouts::PhotoLayouts,
    git: state::git::Git,
    shell_assets: state::shell_assets::ShellAssets,
    size_update_task: Option<Task<()>>,
    system_theme_is_dark: bool,
    clock: Arc<dyn clock::Clock>,
    next_system_theme_check: Instant,
    navigation: navigation::NavigationState,
    launch_rx: Option<Receiver<launch::LaunchRequest>>,
    settings: config::Settings,
    /// Where settings.json and layouts.json are read and written.
    config_store: config::ConfigStore,
    /// Colors for the current scheme, rebuilt whenever the settings change.
    palette: config::Resolved,
    keymap: commands::Keymap,
    search_state: state::search::Search,
    goto_state: state::goto::GoTo,
    rename: state::rename::Rename,
    operations_hub: state::operations_hub::OperationsHub,
    session: state::session::Session,
    gestures: state::gestures::Gestures,
    layout_cache: state::layout_cache::LayoutCache,
    keys: state::keys::KeyInput,
    directory_watch: state::watch::DirectoryWatch,
    pickers: state::pickers::Pickers,
    chrome: state::chrome::Chrome,
    locations: state::locations::Locations,
    sidebar_state: state::sidebar::Sidebar,
    servers: state::servers::Servers,
    inspector_state: state::inspector::Inspector,
    settings_ui: state::settings_ui::SettingsUi,
    context_menus: state::context_menus::ContextMenus,
    pending_context_menu: Option<PendingContextMenu>,
    details_columns_menu_open: Option<DetailsColumnMenu>,
    details_horizontal_scroll: DetailsColumnScrolls,
    /// The panel whose address field is being edited in place. The go-to
    /// input then sits over that field with its suggestions beneath it.
    breadcrumb_press: Option<BreadcrumbPress>,
    breadcrumb_hold_task: Option<Task<()>>,
    search_scroll: ScrollHandle,
    search_scroll_target: Option<usize>,
    overlays: Overlays,
    /// Hover peek for a panel's view selector. Shown only while no overlay is open.
    view_peek: Option<PanelId>,
    sidebar: text_field::TextField,
    search: text_field::TextField,
    context: text_field::TextField,
    options: text_field::TextField,
    list_viewport_bounds: ListViewportBounds,
    confirm_clear: Option<&'static str>,
    search_offset: usize,
    search_sel: usize,
    search_selected_path: Option<PathBuf>,
    terminal_program: text_field::TextField,
    shell_action_name: text_field::TextField,
    shell_action_program: text_field::TextField,
    shell_action_args: text_field::TextField,
    _subs: Vec<Subscription>,
}

fn is_modifier_only_key(key: &str) -> bool {
    matches!(
        key.to_ascii_lowercase().as_str(),
        "ctrl" | "control" | "shift" | "alt" | "win" | "super" | "meta" | "function"
    )
}

/// Chooses the settings field that one installer flag turns on.
type ShellSettingSelector = fn(&mut config::WindowsShellSettings) -> &mut bool;

/// Installer flags, each turning on one optional Windows shell hook. The
/// installer passes a flag only when its task is ticked, so every hook stays
/// off unless the user chose it.
const INSTALLER_HOOKS: [(&str, shell_integration::Hook, ShellSettingSelector); 4] = [
    (
        "--installer-enable-path",
        shell_integration::Hook::AddToPath,
        |s| &mut s.add_to_path,
    ),
    (
        "--installer-enable-win-e",
        shell_integration::Hook::WinE,
        |s| &mut s.win_e,
    ),
    (
        "--installer-enable-open-folders",
        shell_integration::Hook::OpenFolders,
        |s| &mut s.open_folders,
    ),
    (
        "--installer-enable-context-menu",
        shell_integration::Hook::ContextMenu,
        |s| &mut s.context_menu,
    ),
];

/// Run by the installer. Turns one shell hook on through the shell-hook
/// machinery, so uninstall can remove it, and records the choice so the next
/// launch does not undo it. Re-running is safe.
fn enable_shell_hook_for_installer(
    hook: shell_integration::Hook,
    select: ShellSettingSelector,
) -> Result<(), shell_integration::ShellError> {
    shell_integration::set_hook(hook, true)?;
    let path = config::ConfigStore::from_env().settings_path();
    let mut settings = config::load_from(&path);
    *select(&mut settings.windows_shell) = true;
    config::save_to(&path, &settings);
    Ok(())
}

#[cfg(debug_assertions)]
fn extract_verification_instance_arg(args: &mut Vec<std::ffi::OsString>) -> bool {
    let requested = args.iter().any(|arg| arg == "--verification-instance");
    args.retain(|arg| arg != "--verification-instance");
    requested
}

#[cfg(debug_assertions)]
fn enable_verification_instance() -> Option<config::ConfigStore> {
    use std::time::{SystemTime, UNIX_EPOCH};

    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    // A config folder the caller already chose (DRIFT_CONFIG_DIR) is kept, so a
    // check can start from prepared settings (a scheme, a layout). Otherwise
    // the verification instance gets a fresh folder of its own.
    let store = if std::env::var_os("DRIFT_CONFIG_DIR").is_none() {
        let dir =
            std::env::temp_dir().join(format!("drift-verification-{}-{nonce}", std::process::id()));
        Some(config::ConfigStore::new(dir))
    } else {
        None
    };
    shell_integration::skip_integration();
    store
}

fn confirm_destructive_action(title: &str, detail: &str, owner: usize) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, IDYES};
        let title = std::ffi::OsStr::new(title)
            .encode_wide()
            .chain(Some(0))
            .collect::<Vec<_>>();
        let detail = std::ffi::OsStr::new(detail)
            .encode_wide()
            .chain(Some(0))
            .collect::<Vec<_>>();
        // SAFETY: title and detail are NUL-terminated UTF-16 buffers that live until MessageBoxW returns. owner is a window handle or null, which the API accepts.
        unsafe {
            MessageBoxW(
                owner as _,
                detail.as_ptr(),
                title.as_ptr(),
                operation_recovery::confirmation_flags(),
            ) == IDYES
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (title, detail, owner);
        false
    }
}

/// `ShortName (path) - Drift`; virtual locations show only the short name.
fn format_window_title(short: &str, display: Option<&str>) -> String {
    match display {
        Some(path) => format!("{short} ({path}) - Drift"),
        None => format!("{short} - Drift"),
    }
}

/// Payload for dragging a tab from one panel to another.
#[derive(Clone)]
struct TabDrag {
    from: PanelId,
    tab: TabId,
    label: String,
}

/// Floating ghost rendered under the cursor during a tab drag.
#[derive(Clone)]
struct TabDragGhost(String, config::Resolved);

impl Render for drag_cue::FileDragGhost {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        // Only internal drags show this ghost, so their default is Move.
        let effect = drag_effect(window.modifiers(), fs::TransferMode::Move);
        div()
            .id("file-drag-ghost")
            .test_support()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .px_3()
            .py_1()
            .rounded_md()
            .bg(accent(self.palette))
            .text_color(rgb(0xffffff))
            .text_sm()
            .child(Icon::new(effect.icon()).small())
            .child(effect.ghost_label(self.items))
    }
}

impl Render for TabDragGhost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_3()
            .py_1()
            .rounded_md()
            .bg(accent(self.1))
            .text_color(rgb(0xffffff))
            .text_sm()
            .child(self.0.clone())
    }
}

fn new_input(
    window: &mut Window,
    cx: &mut Context<Drift>,
    placeholder: &str,
) -> Entity<InputState> {
    cx.new(|cx| InputState::new(window, cx).placeholder(placeholder))
}

fn watch_input(
    window: &mut Window,
    cx: &mut Context<Drift>,
    ent: &Entity<InputState>,
    set: fn(&mut Drift, String),
) -> Subscription {
    cx.subscribe_in(
        ent,
        window,
        move |this: &mut Drift, s, e: &InputEvent, _, cx| {
            if matches!(e, InputEvent::Change) {
                set(this, s.read(cx).value().to_string());
                cx.notify();
            }
        },
    )
}

impl Drift {
    fn new(window: &mut Window, cx: &mut Context<Self>, services: services::Services) -> Self {
        window.set_window_title("Drift");
        Self::new_with(window, cx, services)
    }

    fn new_with(window: &mut Window, cx: &mut Context<Self>, services: services::Services) -> Self {
        let services::Services {
            mut backend,
            clock,
            config: config_store,
            devices,
            servers,
        } = services;
        cx.on_release(|this, cx| {
            for image in this.thumbnails.cache.clear() {
                cx.drop_image(image, None);
            }
        })
        .detach();
        let cloud_storage_roots_rx = {
            #[cfg(test)]
            {
                // GPUI test apps are short-lived and use mock backends. Avoid
                // starting a WinRT provider query for every test window.
                None
            }
            #[cfg(not(test))]
            {
                let (tx, rx) = mpsc::channel();
                thread::Builder::new()
                    .name("drift-cloud-storage-roots".into())
                    .spawn(move || {
                        let _ = tx.send(cloud_sync::discover_sync_roots());
                    })
                    .ok()
                    .map(|_| rx)
            }
        };
        let tooltip_layer = cx.new(|_| tooltip::TooltipLayer::new());
        let sidebar_filter = new_input(window, cx, "Filter Quick Access...");
        let tab_switcher_filter = new_input(window, cx, "Search tabs...");
        let palette_filter = new_input(window, cx, "Type a command...");
        let palette_scroll = ScrollHandle::new();
        let quick_commands_scroll = ScrollHandle::new();
        let context_menu_scroll = ScrollHandle::new();
        let tab_switcher_scroll = ScrollHandle::new();
        let goto_filter = new_input(window, cx, "Open or expand a folder...");
        let goto_scroll = ScrollHandle::new();
        let search_scroll = ScrollHandle::new();
        let search_filter = new_input(window, cx, "Search current folder and subfolders...");
        let context_filter = new_input(window, cx, "Search actions...");
        let options_filter = new_input(window, cx, "Select an option...");
        let rename_find = new_input(window, cx, "Find...");
        let rename_replace = new_input(window, cx, "Replace with...");
        let name_input = new_input(window, cx, "Name");
        let layout_save_input = new_input(
            window,
            cx,
            "Type a new or existing layout name to update...",
        );
        let layout_load_input = new_input(window, cx, "Select a layout...");
        let terminal_program_input = new_input(window, cx, "Program path");
        let shell_action_name_input = new_input(window, cx, "Name in the file menu");
        let shell_action_program_input = new_input(window, cx, "Program path");
        let shell_action_args_input = new_input(window, cx, "Arguments; use {paths} for selection");
        let s1 = watch_input(window, cx, &sidebar_filter, |this, v| {
            this.sidebar.set_text(v)
        });
        let bookmark_rename_input = new_input(window, cx, "Bookmark name");
        let s_bm_rename = cx.subscribe_in(
            &bookmark_rename_input,
            window,
            |this: &mut Drift, _, event: &InputEvent, window, cx| {
                // Enter commits. Losing focus (a click elsewhere) commits too.
                if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                    this.commit_bookmark_rename(window, cx);
                }
            },
        );
        // Coming back to Drift checks the bookmarks again: a folder may have
        // been deleted or renamed in another app meanwhile.
        let s_bm_activation =
            cx.observe_window_activation(window, |this: &mut Drift, window, _| {
                if window.is_window_active() {
                    this.request_bookmark_check();
                }
            });
        let s14 = watch_input(window, cx, &tab_switcher_filter, |this, v| {
            this.pickers.tab_switcher.set_text(v);
            this.pickers.tab_switcher_sel = 0;
            this.pickers.tab_switcher_scroll.scroll_to_item(0);
        });
        let s2 = watch_input(window, cx, &palette_filter, |this, v| {
            this.pickers.palette.set_text(v);
            this.pickers.palette_sel = 0;
            this.pickers.palette_scroll.scroll_to_item(0);
        });
        let s3 = watch_input(window, cx, &goto_filter, |this, v| {
            if this.goto_state.query.text() != v {
                this.invalidate_goto_search_query();
            }
            this.goto_state.selection_active = !v.is_empty() && !v.ends_with(['\\', '/']);
            this.goto_state.query.set_text(v);
            this.goto_state.sel = 0;
            this.goto_state.scroll.scroll_to_item(0);
        });
        let s4 = watch_input(window, cx, &search_filter, |this, v| {
            this.search.set_text(v);
            this.search_offset = 0;
            this.search_sel = 0;
            this.search_selected_path = None;
            this.search_scroll_target = Some(0);
        });
        let s5 = watch_input(window, cx, &context_filter, |this, v| {
            this.context.set_text(v);
            this.context_menu_filter_changed();
        });
        let s6 = watch_input(window, cx, &rename_find, |this, v| {
            this.rename.find.set_text(v)
        });
        let s7 = watch_input(window, cx, &rename_replace, |this, v| {
            this.rename.replace.set_text(v)
        });
        let s8 = watch_input(window, cx, &name_input, |this, v| {
            this.rename.name.set_text(v);
            this.rename.error = None;
        });
        let s_layout_save = watch_input(window, cx, &layout_save_input, |this, v| {
            this.layout_save_text_changed(v);
        });
        let s_layout_load = watch_input(window, cx, &layout_load_input, |this, v| {
            this.layout_save_text_changed(v);
        });
        let s9 = cx.subscribe_in(
            &terminal_program_input,
            window,
            |this: &mut Drift, state, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    let value = state.read(cx).value().to_string();
                    this.terminal_program.set_text(value.clone());
                    this.settings.terminal_custom_program = value;
                    this.save_settings();
                    cx.notify();
                }
            },
        );
        let s10 = watch_input(window, cx, &shell_action_name_input, |this, v| {
            this.shell_action_name.set_text(v)
        });
        let s11 = watch_input(window, cx, &shell_action_program_input, |this, v| {
            this.shell_action_program.set_text(v)
        });
        let s12 = watch_input(window, cx, &shell_action_args_input, |this, v| {
            this.shell_action_args.set_text(v)
        });
        let s13 = watch_input(window, cx, &options_filter, |this, v| {
            this.options.set_text(v)
        });
        let (operation_tx, operation_rx) = mpsc::channel();
        let (directory_poll_tx, directory_poll_rx) = directory_watch::start(clock.clone());
        let (directory_retry_tx, directory_retry_rx) = mpsc::channel();
        let content_index = content_index::new_content_index_worker(SearchIndex::new());
        let goto_index = goto_index::new_goto_index_worker(
            SearchIndex::with_limits(500_000, 160_000),
            devices.clone(),
        );
        let portable_search = portable_search::new_portable_search_worker(devices.clone());
        let mut portable_device_worker =
            portable_devices::PortableDeviceWorker::new(devices.clone(), clock.clone());
        portable_device_worker.request_discovery();
        let mut datasets = std::collections::HashMap::new();
        let drive_inventory = fs::drive_inventory();
        datasets.insert("This PC".into(), drive_inventory.entries.clone());
        let mut settings = config::load_from(&config_store.settings_path());
        for path in settings.recents.iter().chain(&settings.recent_items) {
            if let Some((root, _)) = fs::network_share_target(path) {
                let root = root.to_string_lossy().into_owned();
                if !settings
                    .known_network_shares
                    .iter()
                    .any(|saved| saved.eq_ignore_ascii_case(&root))
                {
                    settings.known_network_shares.push(root);
                }
            }
        }
        let spacing_slider = cx.new(|_| {
            gpui_kit::component::slider::SliderState::new()
                .min(0.0)
                .max(2.0)
                .step(1.0)
                .default_value(option_controls::density_value(settings.density))
        });
        let spacing_subscription = cx.subscribe_in(
            &spacing_slider,
            window,
            |this: &mut Drift, _, event: &gpui_kit::component::slider::SliderEvent, _, cx| {
                use gpui_kit::component::slider::SliderEvent;
                match event {
                    SliderEvent::Change(value) => {
                        let density = match value.end() as u32 {
                            0 => config::Density::Compact,
                            2 => config::Density::Spacious,
                            _ => config::Density::Comfortable,
                        };
                        this.settings_ui.spacing_setting_value = value.end();
                        if this.settings.density != density {
                            this.settings.density = density;
                            cx.notify();
                        }
                    }
                    SliderEvent::Release(_) => this.save_settings(),
                }
            },
        );
        let system_theme_is_dark = config::system_prefers_dark();
        let valid_favorite_actions: HashSet<String> = palette_actions()
            .into_iter()
            .map(|(action, _)| action.to_string())
            .collect();
        let valid_shell_actions: HashSet<u64> = settings
            .shell_actions
            .iter()
            .map(|action| action.id)
            .collect();
        settings.favorite_commands.retain(|id| {
            valid_favorite_actions.contains(id)
                || id
                    .strip_prefix("shell:")
                    .and_then(|value| value.parse::<u64>().ok())
                    .is_some_and(|action_id| valid_shell_actions.contains(&action_id))
        });
        if settings.scheme.is_empty() {
            settings.scheme = "system".to_string();
        }
        let mut startup_recovery_message = None;
        let mut startup_preferences_changed = false;
        let saved_startup_layout_exists = settings
            .saved_layouts
            .iter()
            .any(|layout| layout.name == settings.startup_layout);
        if settings.startup_mode == config::StartupMode::SavedLayout && !saved_startup_layout_exists
        {
            startup_recovery_message = Some(format!(
                "Startup layout '{}' was not found. Opened the last saved workspace instead.",
                settings.startup_layout
            ));
            settings.startup_mode = config::StartupMode::LastSession;
            settings.active_saved_layout = None;
            startup_preferences_changed = true;
        }
        let startup_folder_target = if settings.startup_mode == config::StartupMode::Folder {
            let folder = settings.startup_folder.trim();
            if folder.is_empty()
                || (!Path::new(folder).is_absolute()
                    && fs::unc_server_path(Path::new(folder)).is_none())
            {
                startup_recovery_message = Some(
                    "The startup folder is empty or invalid. Opened the last saved workspace instead."
                        .to_string(),
                );
                settings.startup_mode = config::StartupMode::LastSession;
                settings.active_saved_layout = None;
                startup_preferences_changed = true;
                None
            } else {
                Some(PathBuf::from(folder))
            }
        } else {
            None
        };
        let startup_tree = match settings.startup_mode {
            config::StartupMode::SavedLayout => settings
                .saved_layouts
                .iter()
                .find(|layout| layout.name == settings.startup_layout)
                .map(|layout| layout.tree.clone())
                .or_else(|| config::load_layout_from(&config_store.layouts_path())),
            config::StartupMode::Folder => None,
            config::StartupMode::LastSession => {
                config::load_layout_from(&config_store.layouts_path())
            }
        };
        if settings.startup_mode == config::StartupMode::SavedLayout
            && settings
                .saved_layouts
                .iter()
                .any(|layout| layout.name == settings.startup_layout)
        {
            settings.active_saved_layout = Some(settings.startup_layout.clone());
        } else if settings.startup_mode == config::StartupMode::Folder {
            settings.active_saved_layout = None;
        }
        let palette = settings.palette();
        apply_kit_theme(settings.is_dark(), palette, cx);
        apply_motion_setting(cx, settings.animations_enabled);
        backend.set_calculate_network_folder_sizes(settings.calculate_network_folder_sizes);
        backend.set_calculate_local_folder_sizes(
            settings.calculate_ssd_folder_sizes,
            settings.calculate_hdd_folder_sizes,
        );
        // Unknown command IDs stay in settings.keymap (and in the Keymap, for
        // the options panel to report) so a save does not drop them.
        let keymap = commands::Keymap::from_saved(&settings.keymap);
        let closed_tabs: Vec<config::ClosedTab> =
            settings.closed_tabs.iter().take(20).cloned().collect();
        let active_saved_layout = settings.active_saved_layout.clone();
        let sidebar_collapsed = settings.sidebar_collapsed;
        let closed_groups = settings.sidebar_closed_groups.clone();
        let group_closed = |name: &str| closed_groups.iter().any(|group| group == name);
        let sidebar_display_width = if !settings.quick_access_visible {
            0.0
        } else if sidebar_collapsed {
            SIDEBAR_COLLAPSED_WIDTH
        } else {
            config::clamp_sidebar_width(settings.sidebar_width)
        };
        let focus_handle = cx.focus_handle();
        let terminal_program_text = settings.terminal_custom_program.clone();
        let mut panels = std::collections::HashMap::new();
        let mut panel_ids = ids::IdGen::new();
        let mut tab_ids = ids::IdGen::new();
        let tree = {
            let mut store = panels::Store {
                datasets: &mut datasets,
                backend: &mut backend,
                listing: fs::ListingOptions {
                    show_hidden: settings.show_hidden,
                    show_system_files: settings.show_system_files,
                },
                portable: Some(&mut portable_device_worker),
                async_directory_reads: true,
            };
            match startup_tree {
                Some(saved) => Self::build_layout(
                    window,
                    cx,
                    &mut store,
                    &mut panels,
                    &mut panel_ids,
                    &mut tab_ids,
                    &saved,
                ),
                None => {
                    let id = panel_ids.issue();
                    let initial_path = startup_folder_target.as_ref().map_or_else(
                        || "Primary Disk (C:)".to_string(),
                        |path| path.to_string_lossy().into_owned(),
                    );
                    panels.insert(
                        id,
                        PanelView::build(window, cx, id, &initial_path, &mut store, &mut tab_ids),
                    );
                    PanelNode::Leaf(id)
                }
            }
        };
        let mut first = Vec::new();
        tree.leaf_ids(&mut first);
        let startup_active_panel = if settings.startup_mode == config::StartupMode::SavedLayout {
            settings
                .saved_layouts
                .iter()
                .find(|layout| layout.name == settings.startup_layout)
                .and_then(|layout| layout.active_panel)
        } else {
            None
        };
        let active = panel_from_ordinal(&first, startup_active_panel)
            .or_else(|| first.first().copied())
            .unwrap_or_default();
        let network_shares = fs::merge_network_shares(Vec::new(), &settings.known_network_shares);
        let hide_bookmarks = group_closed("Bookmarks");
        let hide_recents = group_closed("Recents");
        let hide_storage = group_closed("Storage");
        let hide_cloud_storage = group_closed("Cloud Storage");
        let hide_places = group_closed("Places");
        let spacing_setting_value = spacing_slider.read(cx).value().end();
        let mut app = Self {
            clock: Arc::clone(&clock),
            panels,
            tree,
            tab_ui: Default::default(),
            location_info_cache: location_info::Cache::new(clock.clone()),
            active,
            panel_ids,
            tab_ids,
            backend,
            datasets,
            previews: state::previews::Previews::new(devices.clone()),
            thumbnails: state::thumbnails::Thumbnails::new(
                settings.asset_cache_limit_bytes(),
                devices.clone(),
            ),
            photo_dimensions: state::photo_dimensions::PhotoDimensions::new(),
            photo_layouts: state::photo_layouts::PhotoLayouts::new(),
            git: state::git::Git::new(),
            shell_assets: state::shell_assets::ShellAssets::new(settings.asset_cache_limit_bytes()),
            size_update_task: None,
            system_theme_is_dark,
            next_system_theme_check: clock.now() + clock::SYSTEM_THEME_POLL_INTERVAL,
            navigation: navigation::NavigationState::new(),
            launch_rx: None,
            palette,
            config_store,
            settings,
            keymap,
            search_state: state::search::Search::new(content_index, goto_index, portable_search),
            pending_context_menu: None,
            details_columns_menu_open: None,
            details_horizontal_scroll: Rc::new(RefCell::new(HashMap::new())),
            breadcrumb_press: None,
            breadcrumb_hold_task: None,
            search_scroll,
            search_scroll_target: None,
            overlays: Overlays::default(),
            view_peek: None,
            sidebar: text_field::TextField::new(sidebar_filter),
            goto_state: state::goto::GoTo::new(
                text_field::TextField::new(goto_filter),
                goto_scroll,
            ),
            search: text_field::TextField::new(search_filter),
            context: text_field::TextField::new(context_filter),
            options: text_field::TextField::new(options_filter),
            list_viewport_bounds: Rc::new(RefCell::new(HashMap::new())),
            confirm_clear: None,
            search_offset: 0,
            search_sel: 0,
            search_selected_path: None,
            rename: state::rename::Rename::new(rename_find, rename_replace, name_input),
            operations_hub: state::operations_hub::OperationsHub::new(operation_tx, operation_rx),
            gestures: state::gestures::Gestures::new(),
            layout_cache: state::layout_cache::LayoutCache::default(),
            keys: state::keys::KeyInput::new(),
            pickers: state::pickers::Pickers::new(
                palette_filter,
                tab_switcher_filter,
                palette_scroll,
                tab_switcher_scroll,
                quick_commands_scroll,
            ),
            directory_watch: state::watch::DirectoryWatch::new(
                directory_poll_tx,
                directory_poll_rx,
                directory_retry_tx,
                directory_retry_rx,
                clock.now(),
            ),
            chrome: state::chrome::Chrome::new(
                tooltip_layer,
                focus_handle,
                startup_recovery_message,
            ),
            session: state::session::Session::new(
                active_saved_layout,
                closed_tabs,
                layout_save_input,
                layout_load_input,
            ),
            locations: state::locations::Locations::new(
                drive_inventory,
                network_shares,
                portable_device_worker,
                devices,
                cloud_storage_roots_rx,
            ),
            sidebar_state: state::sidebar::Sidebar::new(
                bookmark_rename_input,
                sidebar_collapsed,
                sidebar_display_width,
                hide_bookmarks,
                hide_recents,
                hide_storage,
                hide_cloud_storage,
                hide_places,
            ),
            servers: state::servers::Servers::new(servers),
            inspector_state: state::inspector::Inspector::new(),
            settings_ui: state::settings_ui::SettingsUi::new(spacing_slider, spacing_setting_value),
            context_menus: state::context_menus::ContextMenus::new(context_menu_scroll),
            terminal_program: text_field::TextField::with_text(
                terminal_program_input,
                terminal_program_text,
            ),
            shell_action_name: text_field::TextField::new(shell_action_name_input),
            shell_action_program: text_field::TextField::new(shell_action_program_input),
            shell_action_args: text_field::TextField::new(shell_action_args_input),
            _subs: vec![
                spacing_subscription,
                s1,
                s2,
                s3,
                s4,
                s5,
                s6,
                s7,
                s8,
                s_layout_save,
                s_layout_load,
                s9,
                s10,
                s11,
                s12,
                s13,
                s14,
                s_bm_rename,
                s_bm_activation,
            ],
        };
        let ids: Vec<PanelId> = app.panels.keys().copied().collect();
        for id in ids {
            app.apply_folder_preferences(id);
            app.cache_column_ancestors(id);
            let active_snapshot = app.panels.get(&id).and_then(|panel| {
                panel
                    .tabs
                    .state(panel.active_tab)
                    .and_then(Clone::clone)
                    .filter(|snapshot| snapshot.path == panel.current)
            });
            if let Some(snapshot) = active_snapshot {
                app.restore_tab_snapshot(id, &snapshot, window, cx);
            }
        }
        if let Some(path) = startup_folder_target {
            app.session.startup_recovery_targets.insert(active, path);
        }
        if startup_preferences_changed {
            app.save_settings();
        }
        app.datasets.insert("This PC".into(), app.this_pc_entries());
        app.start_network_share_discovery();
        // Extracted archive copies from earlier sessions are removed off the UI thread.
        let _ = thread::Builder::new()
            .name("drift-archive-cache".into())
            .spawn(|| {
                archives::cleanup_cache();
                portable_ui::cleanup_cache();
                preview::cleanup_cache();
            });
        apply_window_round_corners(window, app.settings.round_corners);
        app
    }

    fn drive_entries(&self) -> Vec<FileEntry> {
        let network_drives: Vec<_> = self.locations.network_drives.values().cloned().collect();
        fs::logical_drives_with_network(
            self.locations.drive_inventory.entries.clone(),
            &network_drives,
        )
    }

    fn cloud_status_for_path(
        &self,
        path: &Path,
        status: cloud_sync::CloudFileStatus,
    ) -> cloud_sync::CloudFileStatus {
        if status.is_cloud_file() {
            return status;
        }
        if self
            .locations
            .cloud_storage_roots
            .iter()
            .any(|root| cloud_sync::path_is_within(path, &root.path))
        {
            cloud_sync::CloudFileStatus::unknown()
        } else {
            status
        }
    }

    fn path_short_label(&self, key: &str) -> String {
        let bytes = key.as_bytes();
        if bytes.len() == 3 && bytes[1] == b':' && (bytes[2] == b'\\' || bytes[2] == b'/') {
            let letter = (bytes[0] as char).to_ascii_uppercase();
            if let Some(drive) = self.locations.network_drives.get(&letter) {
                return drive.label.clone();
            }
            if let Some(entry) = self.locations.drive_inventory.entries.iter().find(|entry| {
                entry
                    .path
                    .as_ref()
                    .is_some_and(|path| path.to_string_lossy().eq_ignore_ascii_case(key))
            }) {
                return entry.view.name.to_string();
            }
        }
        PanelView::short_label(key)
    }

    /// OS window title for a location: `ShortName (path) - Drift`. Profile paths show the home-relative display path.
    fn window_title_for(&self, key: &str) -> String {
        if key == "This PC"
            || (!PathBuf::from(key).is_absolute() && fs::unc_server_path(Path::new(key)).is_none())
        {
            let short = if key == "This PC" {
                "This PC".to_string()
            } else {
                self.path_short_label(key)
            };
            return format_window_title(&short, None);
        }
        let short = self.path_short_label(key);
        let display = panels::home_relative_display(key, panels::profile_home().as_deref())
            .unwrap_or_else(|| key.to_string());
        format_window_title(&short, Some(&display))
    }
}

/// Under `cargo run`, Drift is a GUI-subsystem child with no console, and
/// cargo ignores Ctrl+C while it waits for its child, so Ctrl+C in the
/// terminal did nothing. Join cargo's console and exit on Ctrl+C instead.
/// Only when cargo started us: a Drift launched from a shell outlives that
/// shell's later Ctrl+C presses.
#[cfg(windows)]
fn exit_on_cargo_run_ctrl_c() {
    use windows_sys::Win32::System::Console::{
        AttachConsole, SetConsoleCtrlHandler, ATTACH_PARENT_PROCESS,
    };
    unsafe extern "system" fn on_ctrl(_event: u32) -> windows_sys::core::BOOL {
        std::process::exit(130)
    }
    if std::env::var_os("CARGO_MANIFEST_DIR").is_none() {
        return;
    }
    // SAFETY: both calls take plain values; `on_ctrl` is a `'static` function
    // with the handler signature Windows expects.
    unsafe {
        if AttachConsole(ATTACH_PARENT_PROCESS) != 0 {
            SetConsoleCtrlHandler(Some(on_ctrl), 1);
        }
    }
}

fn main() {
    crash_log::install();
    startup_trace::mark("process_start");
    #[cfg(windows)]
    exit_on_cargo_run_ctrl_c();
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    #[cfg(debug_assertions)]
    let (args, verification_instance, verification_config) = {
        let mut args = args;
        let requested = extract_verification_instance_arg(&mut args);
        let verification_config = if requested {
            enable_verification_instance()
        } else {
            None
        };
        (args, requested, verification_config)
    };
    #[cfg(not(debug_assertions))]
    let (verification_instance, verification_config) = (false, None::<config::ConfigStore>);
    let config_store = verification_config.unwrap_or_else(config::ConfigStore::from_env);
    if args.iter().any(|arg| arg == "--shell-context-menu-worker") {
        shell_worker::run_shell_context_menu_worker();
        return;
    }
    if args.iter().any(|arg| arg == "--installer-cleanup-shell") {
        if instance::is_running() {
            eprintln!("Close Drift before removing its Windows shell hooks.");
            std::process::exit(1);
        }
        if let Err(error) = shell_integration::apply_all(&config::WindowsShellSettings::default()) {
            eprintln!("Could not restore Drift's Windows shell hooks: {error}");
            std::process::exit(1);
        }
        return;
    }
    if let Some((_, hook, select)) = INSTALLER_HOOKS
        .iter()
        .find(|(flag, _, _)| args.iter().any(|arg| arg == *flag))
    {
        if let Err(error) = enable_shell_hook_for_installer(*hook, *select) {
            eprintln!("Could not enable the Windows shell hook: {error}");
            std::process::exit(1);
        }
        return;
    }
    // Older versions started a Win+E keyboard listener at sign-in. Windows now
    // handles Win+E through the registry, so a leftover Run entry just exits.
    if args.iter().any(|arg| arg == "--win-e-listener") {
        return;
    }
    // Compatibility mode can hide Cloud Files placeholder attributes from
    // applications Windows identifies as legacy. Drift handles placeholders
    // directly, so expose them before any directory reads begin.
    let _ = cloud_sync::expose_placeholder_metadata();
    let request = launch::parse_launch_args(args);
    // A verification instance must never hand its launch to the user's
    // running Drift, or a test would drive their real window.
    let launch_rx = if verification_instance {
        None
    } else {
        match instance::start_or_forward(&request) {
            instance::InstanceAction::Primary(receiver) => Some(receiver),
            instance::InstanceAction::Forwarded => return,
            instance::InstanceAction::Independent => None,
        }
    };
    // A startup layout that recorded its window wins over the last session's
    // window placement.
    let (startup_window_bounds, startup_layout_window) =
        if request.target == launch::LaunchTarget::NewWindow {
            (None, None)
        } else {
            let settings = config::load_from(&config_store.settings_path());
            let layout_window = (settings.startup_mode == config::StartupMode::SavedLayout)
                .then(|| {
                    settings
                        .saved_layouts
                        .iter()
                        .find(|layout| layout.name == settings.startup_layout)
                        .and_then(|layout| layout.window.clone())
                })
                .flatten();
            (settings.window_bounds, layout_window)
        };
    application()
        .with_assets(app_assets::DriftAssets)
        .run(move |cx| {
            init(cx);
            if !verification_instance {
                window_raise::install();
            }
            let (startup_window_bounds, startup_display) = match &startup_layout_window {
                Some(layout) => {
                    let (bounds, display) = Drift::layout_window_options(layout, cx);
                    (Some(bounds), display)
                }
                None => (
                    startup_window_bounds
                        .as_ref()
                        .map(|bounds| bounds.to_window_bounds(cx)),
                    None,
                ),
            };
            open_window(
                WindowOptions {
                    window_bounds: startup_window_bounds,
                    display_id: startup_display,
                    ..TitleBar::window_options()
                },
                cx,
                move |window, cx| {
                    startup_trace::mark("window_open");
                    let view = cx.new(|cx| {
                        let mut app =
                            Drift::new(window, cx, services::Services::real(config_store.clone()));
                        app.launch_rx = launch_rx;
                        app.apply_persisted_shell_integrations();
                        if request.target == launch::LaunchTarget::NewWindow {
                            app.apply_new_window_request(&request, window, cx);
                        } else {
                            // Only the startup window takes the startup
                            // layout's sidebar, as with its window placement.
                            app.apply_startup_layout_sidebar();
                            app.apply_launch_request(&request, cx);
                        }
                        app
                    });
                    let appearance_subscription = view.update(cx, |_, cx| {
                        cx.observe_window_appearance(window, |this, _, cx| {
                            if this.settings.scheme == "system" {
                                this.apply_settings(cx);
                            }
                        })
                    });
                    view.update(cx, |this, _| this._subs.push(appearance_subscription));
                    let close_view = view.clone();
                    window.on_window_should_close(cx, move |window, cx| {
                        close_view.update(cx, |this, _| {
                            if this.session.persist_session_layout {
                                this.save_layout();
                                this.settings.window_bounds =
                                    Some(config::SavedWindowBounds::from_window_bounds(
                                        window.window_bounds(),
                                    ));
                                this.save_settings();
                            }
                        });
                        true
                    });
                    let handle = view.read(cx).chrome.focus_handle.clone();
                    window.focus(&handle, cx);
                    view
                },
            )
            .unwrap_or_else(|error| {
                crash_log::record_failure(&format!("Could not open the main window: {error}"));
                std::process::exit(1)
            });
        });
}

mod backends;
mod bookmarks;
mod drag_drop;
mod goto_search;
mod layout;
mod listing_chrome;
mod misc;
mod refresh;
mod rename;
mod shortcuts;
mod transfers;
mod views;

use super::listing_sort::sort_entry;
use super::render::{
    file_detail_rows, filter_field_width, folder_summary, git_diff_paths_match,
    image_geometry_tracker, image_minimap_overlay, image_scroll_offset_from_minimap,
    minimap_image_rect, minimap_marker, ViewPreviewKind, CONTENT_ZOOM_MAX, CONTENT_ZOOM_MIN,
    CONTENT_ZOOM_PRESETS, VIEW_SELECTOR_CHOICES,
};
use super::{
    active_panel_ordinal, adjacent_panel, clear_saved_state, has_text_controls,
    inherited_folder_value, is_modifier_only_key, is_recycle_bin_input, panel_from_ordinal,
    point_is_blank_live_listing, recycle_bin_allows_action, row_target_path, Drift, FileEntry,
    GroupBy, ImageMinimapBounds, SortKey, TabPlacement, TabSplitEdge, ViewMode,
};
use crate::commands::{
    default_keymap, fuzzy_command_score, shortcut_sequence_candidates, shortcuts_overlap,
    KEY_SEQUENCE_TIMEOUT,
};
use crate::directory_watch::directory_stamp;
use crate::drag_cue::drag_effect;
use crate::file_operations::PendingTransfer;
use crate::fs::validate_file_name;
use crate::fs::ListingPort;
use crate::listing_sort::group_label;
use crate::operation_lifecycle::transfer_destination_is_within_source;
use crate::overlay::Overlay;
use crate::panels::PanelId;
use crate::path_remapping::remap_path_prefix;
use crate::test_support::TestPath;
use crate::{config, fs, GridCardLayout};
use gpui_kit::component::ActiveTheme;
use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{
    div, init, App, AppContext, Focusable, InputEvent, InteractiveElement, IntoElement,
    MouseButton, MouseDownEvent, MouseUpEvent, ParentElement, Render, ScrollHandle, Styled,
    TestAppContext, TestSupportExt, Window, WindowOptions,
};
use gpui_kit::{point, px, size, AnyWindowHandle, Bounds, Entity, SharedString, WindowBounds};

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::{cell::RefCell, rc::Rc};

thread_local! {
    /// The config folder of the test running on this thread. Each test runs on
    /// its own thread and sets this in `isolated_config`, so tests never share
    /// a folder and no process-wide lock or environment variable is needed.
    static TEST_CONFIG_DIR: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
}

struct MinimapLayoutProbe {
    geometry: Rc<RefCell<HashMap<super::PanelId, ImageMinimapBounds>>>,
    scroll: ScrollHandle,
}

impl Render for MinimapLayoutProbe {
    fn render(
        &mut self,
        _window: &mut Window,
        _cx: &mut gpui_kit::Context<Self>,
    ) -> impl IntoElement {
        div().size_full().child(
            div()
                .id("image-viewport")
                .test_support()
                .relative()
                .w(px(320.0))
                .h(px(240.0))
                .child(div().absolute().inset_0())
                .child(image_geometry_tracker(
                    self.geometry.clone(),
                    PanelId::from(0),
                ))
                .child(
                    div()
                        .id("minimap-host")
                        .absolute()
                        .top_2()
                        .right_2()
                        .w(px(96.0))
                        .h(px(72.0))
                        .child(
                            div()
                                .id("map-content")
                                .test_support()
                                .relative()
                                .size_full()
                                .child(div().id("minimap-image").size_full())
                                .child(image_minimap_overlay(
                                    self.geometry.clone(),
                                    PanelId::from(0),
                                    self.scroll.clone(),
                                    crate::config::Palette::tidewater().resolve(),
                                )),
                        ),
                ),
        )
    }
}

/// Right-button drag between panels: no transfer on release, a drop menu
/// instead. `choice` is the menu element to click, or a key to press.
fn right_drag_to_other_panel(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    view: &Entity<Drift>,
    choice: &'static str,
) {
    use gpui_kit::{MouseDownEvent, MouseMoveEvent, MouseUpEvent};
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let from = window.find("p0-row-0").bounds().center();
        let to = window.find("p1-content-background").bounds().center();
        window.dispatch_event(
            MouseDownEvent {
                button: MouseButton::Right,
                position: from,
                modifiers: Default::default(),
                click_count: 1,
                first_mouse: false,
            }
            .to_platform_input(),
            cx,
        );
        window.render_frame(cx);
        for step in 0..=8 {
            let fraction = step as f32 / 8.0;
            window.dispatch_event(
                MouseMoveEvent {
                    position: point(
                        from.x + (to.x - from.x) * fraction,
                        from.y + (to.y - from.y) * fraction,
                    ),
                    pressed_button: Some(MouseButton::Right),
                    modifiers: Default::default(),
                }
                .to_platform_input(),
                cx,
            );
            window.render_frame(cx);
        }
        assert!(window.try_find("right-drag-ghost").is_some());
        assert_eq!(
            view.read(cx)
                .panel_drag_hint(PanelId::from(1), window.modifiers())
                .as_deref(),
            Some("Release to choose what to do with 1 item: move, copy or create shortcuts")
        );
        window.dispatch_event(
            MouseUpEvent {
                button: MouseButton::Right,
                position: to,
                modifiers: Default::default(),
                click_count: 1,
            }
            .to_platform_input(),
            cx,
        );
        window.render_frame(cx);
        assert!(window.try_find("right-drag-ghost").is_none());
        assert!(
            !view.read(cx).overlays.is(Overlay::ContextMenu),
            "a right drag must not open the item context menu"
        );
        assert!(
            window.try_find("drop-menu").is_some(),
            "release opens the drop menu"
        );
        if choice.starts_with("drop-menu-") {
            window.click(choice, cx);
        } else {
            window.press(choice, cx);
        }
        window.render_frame(cx);
        assert!(window.try_find("drop-menu").is_none());
    })
    .unwrap();
}

/// Point this test at a fresh temp config folder so UI tests never touch the
/// real config folder (or each other). Returns that folder.
pub(super) fn isolated_config(tag: &str) -> TestPath {
    let dir = TestPath::new(std::env::temp_dir().join(format!(
        "drift-cfg-ui-{}-{}",
        std::process::id(),
        tag
    )));
    TEST_CONFIG_DIR.with(|slot| *slot.borrow_mut() = Some(dir.to_path_buf()));
    dir
}

/// The config store for the test running on this thread (see `isolated_config`).
pub(super) fn test_config_store() -> config::ConfigStore {
    let dir = TEST_CONFIG_DIR
        .with(|slot| slot.borrow().clone())
        .expect("call isolated_config before building the app");
    config::ConfigStore::new(dir)
}

pub(super) fn fixture_dir(tag: &str) -> TestPath {
    let dir = TestPath::new(std::env::temp_dir().join(format!(
        "drift-test-{}-{}",
        std::process::id(),
        tag
    )));
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    std::fs::write(dir.join("a.txt"), "alpha\nbeta\n").unwrap();
    std::fs::write(dir.join(".hidden"), "x").unwrap();
    // Navigation expands 8.3 short components (`%TEMP%` carries
    // `SAMPLE~1`); hand out the long form so seeded mock datasets and
    // navigation keys agree.
    dir.into_long_path()
}

pub(super) fn tab_test_window(
    cx: &mut TestAppContext,
    backend: Box<dyn fs::FsBackend>,
) -> (AnyWindowHandle, Entity<Drift>) {
    tab_test_window_with_devices(cx, backend, crate::portable_devices::default_backend())
}

/// `tab_test_window` with a chosen portable device backend (P3.4), so a test
/// can attach a mock phone to its own window.
pub(super) fn tab_test_window_with_devices(
    cx: &mut TestAppContext,
    backend: Box<dyn fs::FsBackend>,
    devices: std::sync::Arc<dyn crate::portable_devices::PortableBackend>,
) -> (AnyWindowHandle, Entity<Drift>) {
    cx.update(init);
    cx.update(|cx| Theme::change(ThemeMode::Light, None, cx));
    cx.update(|cx| {
        let mut view = None;
        let window = cx
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(0.0), px(0.0)),
                        size(px(1280.0), px(800.0)),
                    ))),
                    ..Default::default()
                },
                |window, cx| {
                    let v = cx.new(|cx| {
                        let mut app = Drift::new_with(
                            window,
                            cx,
                            crate::services::Services {
                                devices: devices.clone(),
                                ..crate::services::Services::with_backend(
                                    backend,
                                    test_config_store(),
                                )
                            },
                        );
                        // This thread blocks on job results; an owned Shell
                        // operation would wait on it.
                        app.operations_hub.own_shell_prompts = false;
                        app
                    });
                    view = Some(v.clone());
                    v
                },
            )
            .unwrap();
        (window.into(), view.unwrap())
    })
}

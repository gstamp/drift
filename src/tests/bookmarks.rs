use super::*;
use crate::commands::Command;
use crate::panels::PanelId;
use crate::recent_locations::same_bookmark_path;
use gpui_kit::{App, Entity};

#[test]
fn default_keymap_binds_bookmark_toggle_to_ctrl_d_only() {
    let keymap = default_keymap();
    assert_eq!(
        keymap.get(&Command::BookmarkToggle).map(String::as_str),
        Some("ctrl-d")
    );
    assert_eq!(
        Command::from_id("bookmark.toggle"),
        Some(Command::BookmarkToggle)
    );
    let bound_to_ctrl_d = keymap
        .iter()
        .filter(|(_, binding)| binding.split(" | ").any(|stroke| stroke == "ctrl-d"))
        .count();
    assert_eq!(bound_to_ctrl_d, 1, "ctrl-d must belong to one command");
}

#[test]
fn bookmark_paths_compare_as_windows_paths() {
    assert!(same_bookmark_path(
        r"C:\Users\Me\Docs\",
        r"c:\users\me\docs"
    ));
    assert!(same_bookmark_path(r"C:\Docs", r"C:\Docs\"));
    assert!(same_bookmark_path(r"C:\", r"c:\"));
    // A drive root keeps its separator, so `C:` names something else.
    assert!(!same_bookmark_path(r"C:\", "C:"));
    assert!(!same_bookmark_path(r"C:\Docs", r"C:\Docs2"));
}

fn menu_labels(view: &Entity<Drift>, cx: &App) -> Vec<String> {
    view.read(cx)
        .filtered_context_menu_entries()
        .iter()
        .map(|entry| entry.label.clone())
        .collect()
}

#[gpui_kit::test]
fn bookmark_toggle_bookmarks_the_current_folder_and_removes_it_again(cx: &mut TestAppContext) {
    let _config = isolated_config("bookmark-toggle");
    let dir = fixture_dir("bookmark-toggle");
    let name = dir
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let rows = fs::RealBackend::new().read_dir(&dir, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&dir, rows)));
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &dir, cx);
            this.run_action("bookmark.toggle", window, cx);
            let stored = dir.to_string_lossy().into_owned();
            assert_eq!(this.settings.bookmarks, [stored]);
            assert!(this.is_bookmarked(&dir));
            assert_eq!(
                this.chrome.status_message.as_deref(),
                Some(format!("Bookmarked \"{name}\"").as_str())
            );

            this.run_action("bookmark.toggle", window, cx);
            assert!(this.settings.bookmarks.is_empty());
            assert!(!this.is_bookmarked(&dir));
            assert_eq!(
                this.chrome.status_message.as_deref(),
                Some(format!("Removed bookmark \"{name}\"").as_str())
            );
        });
    })
    .unwrap();
}

#[gpui_kit::test]
fn bookmark_removal_finds_a_stored_entry_that_differs_only_in_case_and_slash(
    cx: &mut TestAppContext,
) {
    let _config = isolated_config("bookmark-variant");
    let dir = fixture_dir("bookmark-variant");
    let rows = fs::RealBackend::new().read_dir(&dir, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&dir, rows)));
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &dir, cx);
            this.settings.bookmarks = vec![format!("{}\\", dir.to_string_lossy().to_uppercase())];
            assert!(this.is_bookmarked(&dir));

            this.run_action("bookmark.toggle", window, cx);
            assert!(this.settings.bookmarks.is_empty());
        });
    })
    .unwrap();
}

#[gpui_kit::test]
fn bookmark_toggle_refuses_virtual_locations(cx: &mut TestAppContext) {
    let _config = isolated_config("bookmark-this-pc");
    let dir = fixture_dir("bookmark-this-pc");
    let rows = fs::RealBackend::new().read_dir(&dir, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&dir, rows)));
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate(PanelId::from(0), "This PC", cx);
            this.run_action("bookmark.toggle", window, cx);
            assert!(this.settings.bookmarks.is_empty());
            assert_eq!(
                this.chrome.status_message.as_deref(),
                Some("Open a folder to bookmark it")
            );
        });
    })
    .unwrap();
}

#[gpui_kit::test]
fn bookmark_entries_in_context_menus_follow_the_bookmark_state(cx: &mut TestAppContext) {
    let _config = isolated_config("bookmark-menus");
    let dir = fixture_dir("bookmark-menus");
    let sub = dir.join("sub");
    let rows = fs::RealBackend::new().read_dir(&dir, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&dir, rows)));
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &dir, cx);
            this.show_background_context_menu(
                PanelId::from(0),
                dir.to_path_buf(),
                (200.0, 200.0),
                window,
                cx,
            );
        });
        window.render_frame(cx);
        assert!(menu_labels(&view, cx).contains(&"Add to Bookmarks".to_string()));

        view.update(cx, |this, cx| {
            this.set_context_menu(None);
            this.run_action("bookmark.toggle", window, cx);
            this.show_background_context_menu(
                PanelId::from(0),
                dir.to_path_buf(),
                (200.0, 200.0),
                window,
                cx,
            );
        });
        window.render_frame(cx);
        assert!(menu_labels(&view, cx).contains(&"Remove from Bookmarks".to_string()));

        // A single selected folder gets the item-menu bookmark entry.
        view.update(cx, |this, cx| {
            this.set_context_menu(None);
            this.select_path_in_panel(PanelId::from(0), &sub, cx);
            this.defer_context_menu(PanelId::from(0), None, cx);
            this.open_pending_context_menu((200.0, 200.0), window, cx);
        });
        window.render_frame(cx);
        assert!(menu_labels(&view, cx).contains(&"Add to Bookmarks".to_string()));
        assert!(!menu_labels(&view, cx)
            .iter()
            .any(|label| label.contains("Quick Access")));

        // `file.pin` bookmarks the selected folder, not the current one.
        view.update(cx, |this, cx| {
            this.set_context_menu(None);
            this.run_action("file.pin", window, cx);
            assert!(this.is_bookmarked(&sub));
            this.select_path_in_panel(PanelId::from(0), &sub, cx);
            this.defer_context_menu(PanelId::from(0), None, cx);
            this.open_pending_context_menu((200.0, 200.0), window, cx);
        });
        window.render_frame(cx);
        assert!(menu_labels(&view, cx).contains(&"Remove from Bookmarks".to_string()));
    })
    .unwrap();
}

#[gpui_kit::test]
fn address_bookmark_button_toggles_the_current_folder(cx: &mut TestAppContext) {
    let _config = isolated_config("bookmark-button");
    let dir = fixture_dir("bookmark-button");
    let rows = fs::RealBackend::new().read_dir(&dir, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&dir, rows)));
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &dir, cx);
        });
        window.render_frame(cx);
        let button = window.find("p0-bookmark");
        // The button ends the address field, after the path and filter.
        let address = window.find("p0-address").bounds();
        assert!(button.bounds().right() <= address.right());
        assert!(button.bounds().left() > address.left() + address.size.width / 2.0);

        window.click("p0-bookmark", cx);
        assert!(view.read(cx).is_bookmarked(&dir));
        assert!(view.read(cx).panels[&PanelId::from(0)]
            .current_path
            .is_some());
        window.render_frame(cx);
        window.click("p0-bookmark", cx);
        assert!(!view.read(cx).is_bookmarked(&dir));
        assert!(view.read(cx).settings.bookmarks.is_empty());
    })
    .unwrap();
}

#[gpui_kit::test]
fn address_bookmark_button_is_absent_on_this_pc(cx: &mut TestAppContext) {
    let _config = isolated_config("bookmark-button-pc");
    let dir = fixture_dir("bookmark-button-pc");
    let rows = fs::RealBackend::new().read_dir(&dir, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&dir, rows)));
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &dir, cx);
        });
        window.render_frame(cx);
        assert!(window.try_find("p0-bookmark").is_some());
        view.update(cx, |this, cx| {
            this.panel_navigate(PanelId::from(0), "This PC", cx);
        });
        window.render_frame(cx);
        assert!(window.try_find("p0-bookmark").is_none());
    })
    .unwrap();
}

#[gpui_kit::test]
fn adding_a_bookmark_records_an_animation_that_expires(cx: &mut TestAppContext) {
    let _config = isolated_config("bookmark-motion");
    let dir = fixture_dir("bookmark-motion");
    let rows = fs::RealBackend::new().read_dir(&dir, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&dir, rows)));
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &dir, cx);
            assert!(this.chrome.bookmark_motion.is_none());

            // Any route into `toggle_bookmark` records the animation.
            this.run_action("bookmark.toggle", window, cx);
            let motion = this.chrome.bookmark_motion.as_ref().unwrap();
            assert!(motion.added);
            assert_eq!(motion.path.to_string_lossy(), dir.to_string_lossy());
            assert_eq!(motion.toggle, 1);
            let started = motion.started;

            let halfway = started + std::time::Duration::from_millis(200);
            assert!(this.tick_bookmark_motion(halfway, false));
            assert!(this.chrome.bookmark_motion.is_some());
            let done = started + std::time::Duration::from_millis(450);
            assert!(!this.tick_bookmark_motion(done, false));
            assert!(this.chrome.bookmark_motion.is_none());

            // Removing replaces it with a shorter one, with a new identity.
            this.run_action("bookmark.toggle", window, cx);
            let motion = this.chrome.bookmark_motion.as_ref().unwrap();
            assert!(!motion.added);
            assert_eq!(motion.toggle, 2);

            // With motion off nothing is left running.
            this.run_action("bookmark.toggle", window, cx);
            assert!(!this.tick_bookmark_motion(std::time::Instant::now(), true));
            assert!(this.chrome.bookmark_motion.is_none());
        });
    })
    .unwrap();
}

#[gpui_kit::test]
fn bookmark_animation_renders_and_then_leaves_no_overlay(cx: &mut TestAppContext) {
    let _config = isolated_config("bookmark-motion-render");
    let dir = fixture_dir("bookmark-motion-render");
    let rows = fs::RealBackend::new().read_dir(&dir, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&dir, rows)));
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &dir, cx);
        });
        window.render_frame(cx);
        window.click("p0-bookmark", cx);
        window.render_frame(cx);
        window.render_frame(cx);
        // The new sidebar row has been measured, so the icon can fly to it.
        assert!(view.read(cx).bookmark_flight().is_some());
        view.update(cx, |this, _| {
            let started = this.chrome.bookmark_motion.as_ref().unwrap().started;
            this.tick_bookmark_motion(started + std::time::Duration::from_secs(1), false);
            assert!(this.bookmark_flight().is_none());
        });
    })
    .unwrap();
}

fn right_click(window: &mut gpui_kit::Window, cx: &mut App, at: gpui_kit::Point<gpui_kit::Pixels>) {
    use gpui_kit::{MouseButton, MouseDownEvent, MouseUpEvent};
    window.dispatch_event(
        MouseDownEvent {
            button: MouseButton::Right,
            position: at,
            modifiers: Default::default(),
            click_count: 1,
            first_mouse: false,
        }
        .to_platform_input(),
        cx,
    );
    window.dispatch_event(
        MouseUpEvent {
            button: MouseButton::Right,
            position: at,
            modifiers: Default::default(),
            click_count: 1,
        }
        .to_platform_input(),
        cx,
    );
    window.render_frame(cx);
}

fn three_bookmarks(this: &mut Drift, dir: &std::path::Path) -> Vec<String> {
    let stored: Vec<String> = ["a", "b", "c"]
        .iter()
        .map(|name| dir.join(name).to_string_lossy().into_owned())
        .collect();
    this.settings.bookmarks = stored.clone();
    stored
}

#[gpui_kit::test]
fn right_clicking_a_bookmark_opens_a_menu_and_never_removes_it(cx: &mut TestAppContext) {
    let _config = isolated_config("bookmark-menu");
    let dir = fixture_dir("bookmark-menu");
    let rows = fs::RealBackend::new().read_dir(&dir, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&dir, rows)));
    cx.update_window(window, |_, window, cx| {
        let stored = view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &dir, cx);
            three_bookmarks(this, &dir)
        });
        window.render_frame(cx);
        let at = window.find("bm-1").bounds().center();
        right_click(window, cx, at);
        assert_eq!(view.read(cx).settings.bookmarks, stored);
        assert!(view.read(cx).overlays.is(Overlay::SidebarBookmarkMenu));
        window.find("sidebar-bookmark-open");
        window.find("sidebar-bookmark-open-tab");
        window.find("sidebar-bookmark-remove");
        // Escape-style dismissal leaves the bookmark alone.
        view.update(cx, |this, cx| {
            this.set_sidebar_bookmark_menu(None);
            cx.notify();
        });
        window.render_frame(cx);
        assert!(window.try_find("sidebar-bookmark-popup").is_none());
        assert_eq!(view.read(cx).settings.bookmarks, stored);
    })
    .unwrap();
}

#[gpui_kit::test]
fn removing_a_bookmark_from_the_menu_offers_undo_at_the_same_index(cx: &mut TestAppContext) {
    let _config = isolated_config("bookmark-undo");
    let dir = fixture_dir("bookmark-undo");
    let rows = fs::RealBackend::new().read_dir(&dir, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&dir, rows)));
    cx.update_window(window, |_, window, cx| {
        let stored = view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &dir, cx);
            three_bookmarks(this, &dir)
        });
        window.render_frame(cx);
        assert!(window.try_find("status-undo").is_none());
        let at = window.find("bm-1").bounds().center();
        right_click(window, cx, at);
        window.click("sidebar-bookmark-remove", cx);
        window.render_frame(cx);
        assert_eq!(
            view.read(cx).settings.bookmarks,
            [stored[0].clone(), stored[2].clone()]
        );
        assert_eq!(
            view.read(cx).chrome.status_message.as_deref(),
            Some("Removed bookmark \"b\"")
        );
        window.click("status-undo", cx);
        window.render_frame(cx);
        assert_eq!(view.read(cx).settings.bookmarks, stored);
        assert_eq!(
            view.read(cx).chrome.status_message.as_deref(),
            Some("Restored bookmark \"b\"")
        );
        assert!(window.try_find("status-undo").is_none());

        // A later status message makes the offer stale.
        view.update(cx, |this, cx| {
            this.remove_bookmark_at(0, cx);
            this.chrome.status_message = Some("Something else".into());
            cx.notify();
        });
        window.render_frame(cx);
        assert!(window.try_find("status-undo").is_none());
    })
    .unwrap();
}

#[gpui_kit::test]
fn bookmark_menu_moves_bookmarks_up_and_down(cx: &mut TestAppContext) {
    let _config = isolated_config("bookmark-move");
    let dir = fixture_dir("bookmark-move");
    let rows = fs::RealBackend::new().read_dir(&dir, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&dir, rows)));
    cx.update_window(window, |_, window, cx| {
        let stored = view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &dir, cx);
            three_bookmarks(this, &dir)
        });
        window.render_frame(cx);
        let at = window.find("bm-1").bounds().center();
        right_click(window, cx, at);
        window.click("sidebar-bookmark-up", cx);
        window.render_frame(cx);
        assert_eq!(
            view.read(cx).settings.bookmarks,
            [stored[1].clone(), stored[0].clone(), stored[2].clone()]
        );

        // `b` is now first, so Move Up is disabled and does nothing.
        let at = window.find("bm-0").bounds().center();
        right_click(window, cx, at);
        window.click("sidebar-bookmark-up", cx);
        window.render_frame(cx);
        assert_eq!(
            view.read(cx).settings.bookmarks,
            [stored[1].clone(), stored[0].clone(), stored[2].clone()]
        );
        view.update(cx, |this, cx| {
            this.set_sidebar_bookmark_menu(None);
            cx.notify();
        });
        window.render_frame(cx);

        let at = window.find("bm-0").bounds().center();
        right_click(window, cx, at);
        window.click("sidebar-bookmark-down", cx);
        window.render_frame(cx);
        // `b` moved down past `a`, restoring the original order.
        assert_eq!(view.read(cx).settings.bookmarks, stored);
    })
    .unwrap();
}

#[gpui_kit::test]
fn empty_bookmarks_show_a_hint_until_one_exists(cx: &mut TestAppContext) {
    let _config = isolated_config("bookmark-hint");
    let dir = fixture_dir("bookmark-hint");
    let rows = fs::RealBackend::new().read_dir(&dir, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&dir, rows)));
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &dir, cx);
            this.settings.bookmarks.clear();
            cx.notify();
        });
        window.render_frame(cx);
        window.find("bm-empty-hint");
        assert!(window.try_find("bm-0").is_none());
        view.update(cx, |this, cx| {
            this.settings.bookmarks = vec![dir.join("a").to_string_lossy().into_owned()];
            cx.notify();
        });
        window.render_frame(cx);
        assert!(window.try_find("bm-empty-hint").is_none());
        window.find("bm-0");
    })
    .unwrap();
}

/// A folder `sub`, a file `f.txt` and a second folder `other` inside `dir`.
fn drop_fixture(name: &str) -> (crate::test_support::TestPath, PathBuf) {
    let root = fixture_dir(name);
    let source = root.join("source");
    std::fs::create_dir_all(source.join("sub")).unwrap();
    std::fs::create_dir_all(source.join("other")).unwrap();
    std::fs::write(source.join("f.txt"), "x").unwrap();
    (root, source)
}

#[gpui_kit::test]
fn dropping_files_on_the_bookmarks_header_adds_only_new_folders(cx: &mut TestAppContext) {
    let _config = isolated_config("bookmark-drop");
    let (root, source) = drop_fixture("bookmark-drop");
    let rows = fs::RealBackend::new().read_dir(&source, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&source, rows)));
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panels
                .get_mut(&PanelId::from(0))
                .unwrap()
                .view_options
                .view = crate::ViewMode::Details;
            this.panel_navigate_path(PanelId::from(0), &source, cx);
            this.settings.bookmarks.clear();
            this.panel_select_all(PanelId::from(0), cx);
        });
        window.render_frame(cx);
        // Drag the selection (two folders and a file) onto the header.
        window.drag_to("p0-row-0", "hdr-bm", cx);
        window.render_frame(cx);
        let this = view.read(cx);
        let mut added: Vec<_> = this.settings.bookmarks.iter().map(PathBuf::from).collect();
        added.sort();
        assert_eq!(added, [source.join("other"), source.join("sub")]);
        assert_eq!(
            this.chrome.status_message.as_deref(),
            Some("Bookmarked 2 folders")
        );

        // Dropping them again adds nothing.
        let before = this.settings.bookmarks.clone();
        window.drag_to("p0-row-0", "hdr-bm", cx);
        window.render_frame(cx);
        assert_eq!(view.read(cx).settings.bookmarks, before);
    })
    .unwrap();
    drop(root);
}

#[gpui_kit::test]
fn dropping_on_a_bookmark_row_inserts_before_it_and_skips_files(cx: &mut TestAppContext) {
    let _config = isolated_config("bookmark-drop-row");
    let (root, source) = drop_fixture("bookmark-drop-row");
    let rows = fs::RealBackend::new().read_dir(&source, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&source, rows)));
    cx.update_window(window, |_, _, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &source, cx);
            let stored = three_bookmarks(this, &source);
            // Files, missing paths and already-bookmarked folders are ignored.
            let paths = [
                source.join("f.txt"),
                source.join("missing"),
                source.join("a"),
                source.join("sub"),
                source.join("sub"),
            ];
            let folders = [source.join("a"), source.join("sub")];
            let added = this.add_bookmarks_from_drop(&paths, &folders, Some(1));
            assert_eq!(added, 1);
            assert_eq!(
                this.settings.bookmarks,
                [
                    stored[0].clone(),
                    source.join("sub").to_string_lossy().into_owned(),
                    stored[1].clone(),
                    stored[2].clone()
                ]
            );
            assert_eq!(
                this.chrome.status_message.as_deref(),
                Some("Bookmarked \"sub\"")
            );
            // Only files: nothing is added, and the user is told why.
            assert_eq!(
                this.add_bookmarks_from_drop(&[source.join("f.txt")], &[], None),
                0
            );
            assert_eq!(
                this.chrome.status_message.as_deref(),
                Some("Only folders can be bookmarked")
            );
            // Only folders that are already bookmarked.
            assert_eq!(
                this.add_bookmarks_from_drop(&[source.join("a")], &[source.join("a")], None),
                0
            );
            assert_eq!(
                this.chrome.status_message.as_deref(),
                Some("Already bookmarked")
            );
        });
    })
    .unwrap();
    drop(root);
}

#[gpui_kit::test]
fn dragging_a_bookmark_reorders_and_a_click_does_not(cx: &mut TestAppContext) {
    let _config = isolated_config("bookmark-reorder");
    let dir = fixture_dir("bookmark-reorder");
    let rows = fs::RealBackend::new().read_dir(&dir, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&dir, rows)));
    cx.update_window(window, |_, window, cx| {
        let stored = view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &dir, cx);
            three_bookmarks(this, &dir)
        });
        window.render_frame(cx);
        // Onto the last row: takes its place.
        window.drag_to("bm-0", "bm-2", cx);
        window.render_frame(cx);
        assert_eq!(
            view.read(cx).settings.bookmarks,
            [stored[1].clone(), stored[2].clone(), stored[0].clone()]
        );
        // Onto the header: goes to the top.
        window.drag_to("bm-2", "hdr-bm", cx);
        window.render_frame(cx);
        assert_eq!(
            view.read(cx).settings.bookmarks,
            [stored[0].clone(), stored[1].clone(), stored[2].clone()]
        );
        // Back up from the bottom to the middle.
        window.drag_to("bm-2", "bm-1", cx);
        window.render_frame(cx);
        assert_eq!(
            view.read(cx).settings.bookmarks,
            [stored[0].clone(), stored[2].clone(), stored[1].clone()]
        );
        // A plain click navigates and leaves the order alone.
        let before = view.read(cx).settings.bookmarks.clone();
        window.click("bm-1", cx);
        window.render_frame(cx);
        assert_eq!(view.read(cx).settings.bookmarks, before);
    })
    .unwrap();
}

/// Opens the Rename row for the bookmark at `index` through its context menu.
fn begin_bookmark_rename(window: &mut gpui_kit::Window, cx: &mut App, index: usize) {
    let at = window.find(format!("bm-{index}")).bounds().center();
    right_click(window, cx, at);
    window.click("sidebar-bookmark-rename", cx);
    window.render_frame(cx);
}

#[gpui_kit::test]
fn renaming_a_bookmark_sets_and_clears_its_label(cx: &mut TestAppContext) {
    let _config = isolated_config("bookmark-rename");
    let dir = fixture_dir("bookmark-rename");
    let rows = fs::RealBackend::new().read_dir(&dir, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&dir, rows)));
    // Input events reach the view when an update ends, so each step is its own.
    let stored = cx
        .update_window(window, |_, window, cx| {
            let stored = view.update(cx, |this, cx| {
                this.panel_navigate_path(PanelId::from(0), &dir, cx);
                three_bookmarks(this, &dir)
            });
            window.render_frame(cx);
            begin_bookmark_rename(window, cx, 1);
            let this = view.read(cx);
            assert_eq!(
                this.sidebar_state.bookmark_rename.as_deref(),
                Some(stored[1].as_str())
            );
            // The row now holds the input, pre-filled with the folder name.
            let input = this.sidebar_state.bookmark_rename_input.clone();
            assert_eq!(input.read(cx).value().as_ref(), "b");
            window.input("Work", cx);
            stored
        })
        .unwrap();
    cx.update_window(window, |_, window, cx| window.press("enter", cx))
        .unwrap();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let this = view.read(cx);
        assert!(this.sidebar_state.bookmark_rename.is_none());
        assert_eq!(
            this.settings
                .bookmark_labels
                .get(&stored[1])
                .map(String::as_str),
            Some("Work")
        );
        assert_eq!(this.sidebar_bookmark_label(&stored[1]), "Work");
        assert_eq!(this.sidebar_bookmark_label(&stored[0]), "a");
        // Saved to disk, so it survives a restart.
        let saved = crate::config::load_from(&this.config_store.settings_path());
        assert_eq!(saved.bookmark_labels, this.settings.bookmark_labels);

        // The Go To list shows the label too.
        view.update(cx, |this, _| {
            let labels: Vec<_> = this
                .goto_suggestions()
                .into_iter()
                .filter(|s| s.section == Some(crate::GoToSection::Bookmarks))
                .map(|s| s.label)
                .collect();
            assert!(labels.contains(&"Work".to_string()), "{labels:?}");
        });

        // Remove then Undo keeps the label.
        view.update(cx, |this, cx| {
            this.remove_bookmark_at(1, cx);
            assert!(this.settings.bookmark_labels.is_empty());
            this.undo_bookmark_removal();
            assert_eq!(this.sidebar_bookmark_label(&stored[1]), "Work");
        });

        // Escape cancels without changing anything.
        window.render_frame(cx);
        begin_bookmark_rename(window, cx, 1);
        window.input("Nope", cx);
    })
    .unwrap();
    cx.update_window(window, |_, window, cx| window.press("escape", cx))
        .unwrap();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(view.read(cx).sidebar_state.bookmark_rename.is_none());
        assert_eq!(view.read(cx).sidebar_bookmark_label(&stored[1]), "Work");

        // An empty name clears back to the folder name.
        begin_bookmark_rename(window, cx, 1);
        let input = view.read(cx).sidebar_state.bookmark_rename_input.clone();
        input.update(cx, |state, cx| state.set_value("", window, cx));
    })
    .unwrap();
    cx.update_window(window, |_, window, cx| window.press("enter", cx))
        .unwrap();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(view.read(cx).sidebar_bookmark_label(&stored[1]), "b");
        assert!(view.read(cx).settings.bookmark_labels.is_empty());

        // Clearing the bookmarks drops labels too.
        view.update(cx, |this, _| {
            this.set_bookmark_label(&stored[0], "A!");
            assert_eq!(this.settings.bookmark_labels.len(), 1);
            crate::clear_saved_state(&mut this.settings, "bookmarks");
            assert!(this.settings.bookmark_labels.is_empty());
        });
    })
    .unwrap();
}

#[test]
fn settings_load_with_and_without_bookmark_labels() {
    let settings = crate::config::Settings {
        bookmarks: vec!["C:\\a".into()],
        ..Default::default()
    };
    let mut value = serde_json::to_value(&settings).unwrap();
    assert!(
        value.get("bookmark_labels").is_none(),
        "empty labels are not written"
    );
    // A settings file from before labels existed loads with none.
    let without: crate::config::Settings = serde_json::from_value(value.clone()).unwrap();
    assert!(without.bookmark_labels.is_empty());
    value["bookmark_labels"] = serde_json::json!({"C:\\a": "Work"});
    let with: crate::config::Settings = serde_json::from_value(value).unwrap();
    assert_eq!(
        with.bookmark_labels.get("C:\\a").map(String::as_str),
        Some("Work")
    );
    let back: crate::config::Settings =
        serde_json::from_str(&serde_json::to_string(&with).unwrap()).unwrap();
    assert_eq!(back.bookmark_labels, with.bookmark_labels);
}

fn archive_fixture(name: &str) -> (crate::test_support::TestPath, PathBuf, PathBuf) {
    let root = fixture_dir(name);
    let archive = root.join("pack.zip");
    crate::archives::tests::write_zip(&archive, &[("bin/tool.exe", b"MZ")]);
    let inside = archive.join("bin");
    (root, archive, inside)
}

#[gpui_kit::test]
fn archives_cannot_be_bookmarked_by_any_route(cx: &mut TestAppContext) {
    let _config = isolated_config("bookmark-archive");
    let (root, archive, inside) = archive_fixture("bookmark-archive");
    let (window, view) = tab_test_window(cx, Box::new(fs::RealBackend::new()));
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            assert!(!crate::recent_locations::can_bookmark(&inside));
            assert!(crate::recent_locations::can_bookmark(&root));
            this.panel_navigate_path(PanelId::from(0), &inside, cx);
            assert!(this.bookmark_target(PanelId::from(0)).is_none());
            // The selected-folder command and the current-folder command agree.
            this.run_action("file.pin", window, cx);
            assert!(this.settings.bookmarks.is_empty());
            assert_eq!(
                this.chrome.status_message.as_deref(),
                Some("Open a folder to bookmark it")
            );
            // So does a drop of a folder inside the archive.
            assert_eq!(
                this.add_bookmarks_from_drop(
                    std::slice::from_ref(&inside),
                    std::slice::from_ref(&inside),
                    None,
                ),
                0
            );
            assert!(this.settings.bookmarks.is_empty());

            // The archive's parent folder is fine, and the cache follows the panel.
            this.panel_navigate_path(PanelId::from(0), &root, cx);
            assert_eq!(
                this.bookmark_target(PanelId::from(0)),
                Some(root.to_path_buf())
            );
            this.panel_navigate_path(PanelId::from(0), &archive, cx);
            assert!(this.bookmark_target(PanelId::from(0)).is_none());
        });
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_folder_selected_inside_an_archive_gets_no_bookmark_entry(cx: &mut TestAppContext) {
    let _config = isolated_config("bookmark-archive-menu");
    let (root, archive, inside) = archive_fixture("bookmark-archive-menu");
    let (window, view) = tab_test_window(cx, Box::new(fs::RealBackend::new()));
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &archive, cx);
            this.select_path_in_panel(PanelId::from(0), &inside, cx);
            this.defer_context_menu(PanelId::from(0), None, cx);
            this.open_pending_context_menu((200.0, 200.0), window, cx);
        });
        window.render_frame(cx);
        let labels = menu_labels(&view, cx);
        assert!(
            !labels.contains(&"Add to Bookmarks".to_string()),
            "{labels:?}"
        );
    })
    .unwrap();
    drop(root);
}

#[gpui_kit::test]
fn the_panel_menu_entry_is_m_bookmark_and_hidden_where_it_cannot_act(cx: &mut TestAppContext) {
    let _config = isolated_config("bookmark-panel-menu");
    let (root, _archive, inside) = archive_fixture("bookmark-panel-menu");
    let (window, view) = tab_test_window(cx, Box::new(fs::RealBackend::new()));
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &root, cx);
            this.panels.get_mut(&PanelId::from(0)).unwrap().show_menu = true;
        });
        window.render_frame(cx);
        window.render_frame(cx);
        window.find("mwrap-m-bookmark");
        assert!(window.try_find("mwrap-m-pin").is_none());
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &inside, cx);
            this.panels.get_mut(&PanelId::from(0)).unwrap().show_menu = true;
        });
        window.render_frame(cx);
        assert!(window.try_find("mwrap-m-bookmark").is_none());
        assert!(window.try_find("mwrap-m-open").is_some());
    })
    .unwrap();
}

#[gpui_kit::test]
fn renaming_or_moving_a_folder_keeps_its_bookmark_label_and_undo(cx: &mut TestAppContext) {
    let _config = isolated_config("bookmark-remap");
    let dir = fixture_dir("bookmark-remap");
    let rows = fs::RealBackend::new().read_dir(&dir, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&dir, rows)));
    cx.update_window(window, |_, _, cx| {
        view.update(cx, |this, cx| {
            let stored = three_bookmarks(this, &dir);
            this.set_bookmark_label(&stored[0], "Work");
            this.set_bookmark_label(&stored[1], "Play");
            this.remove_bookmark_at(1, cx);
            // `a` is renamed; the removed `b` waits in Undo and is renamed too.
            let new_a = dir.join("a2");
            let new_b = dir.join("b2");
            this.remap_paths_after_moves(&[
                (dir.join("a"), new_a.clone()),
                (dir.join("b"), new_b.clone()),
            ]);
            let new_a = new_a.to_string_lossy().into_owned();
            assert_eq!(this.settings.bookmarks[0], new_a);
            assert_eq!(this.sidebar_bookmark_label(&new_a), "Work");
            assert_eq!(this.settings.bookmark_labels.len(), 1);
            this.undo_bookmark_removal();
            let new_b = new_b.to_string_lossy().into_owned();
            assert_eq!(this.settings.bookmarks[1], new_b);
            assert_eq!(this.sidebar_bookmark_label(&new_b), "Play");
        });
    })
    .unwrap();
}

#[test]
fn loading_settings_drops_labels_that_match_no_bookmark_and_fixes_their_case() {
    let mut settings = crate::config::Settings {
        bookmarks: vec![r"C:\Work".into(), r"C:\Play".into()],
        bookmark_labels: [
            (r"c:\work".to_string(), "Job".to_string()),
            (r"C:\Gone".to_string(), "Orphan".to_string()),
            (r"C:\Play".to_string(), "Fun".to_string()),
        ]
        .into(),
        ..Default::default()
    };
    crate::config::normalize_bookmarks(&mut settings);
    assert_eq!(settings.bookmark_labels.len(), 2);
    assert_eq!(
        settings.bookmark_labels.get(r"C:\Work").map(String::as_str),
        Some("Job")
    );
    assert_eq!(
        settings.bookmark_labels.get(r"C:\Play").map(String::as_str),
        Some("Fun")
    );
}

#[gpui_kit::test]
fn a_rename_cannot_outlive_its_input(cx: &mut TestAppContext) {
    let _config = isolated_config("bookmark-rename-stuck");
    let dir = fixture_dir("bookmark-rename-stuck");
    let rows = fs::RealBackend::new().read_dir(&dir, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&dir, rows)));
    cx.update_window(window, |_, window, cx| {
        let stored = view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &dir, cx);
            three_bookmarks(this, &dir)
        });
        window.render_frame(cx);

        // Removing the bookmark being renamed ends the rename.
        begin_bookmark_rename(window, cx, 1);
        assert!(view.read(cx).bookmark_rename_showing());
        view.update(cx, |this, cx| this.remove_bookmark_at(1, cx));
        assert!(view.read(cx).sidebar_state.bookmark_rename.is_none());
        view.update(cx, |this, _| this.undo_bookmark_removal());
        window.render_frame(cx);

        // So does hiding the group.
        begin_bookmark_rename(window, cx, 1);
        view.update(cx, |this, cx| {
            this.toggle_sidebar_group("Bookmarks");
            cx.notify();
        });
        window.render_frame(cx);
        assert!(view.read(cx).sidebar_state.bookmark_rename.is_none());
        view.update(cx, |this, cx| {
            this.toggle_sidebar_group("Bookmarks");
            cx.notify();
        });
        window.render_frame(cx);

        // And collapsing the sidebar, where Rename is not even offered.
        begin_bookmark_rename(window, cx, 0);
        view.update(cx, |this, cx| {
            this.sidebar_state.collapsed = true;
            cx.notify();
        });
        window.render_frame(cx);
        assert!(view.read(cx).sidebar_state.bookmark_rename.is_none());
        let at = window.find("bm-0").bounds().center();
        right_click(window, cx, at);
        window.find("sidebar-bookmark-remove");
        assert!(window.try_find("sidebar-bookmark-rename").is_none());
        let _ = stored;
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_sidebar_filter_that_hides_the_row_ends_the_rename(cx: &mut TestAppContext) {
    let _config = isolated_config("bookmark-rename-filter");
    let dir = fixture_dir("bookmark-rename-filter");
    let rows = fs::RealBackend::new().read_dir(&dir, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&dir, rows)));
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &dir, cx);
            three_bookmarks(this, &dir);
        });
        window.render_frame(cx);
        begin_bookmark_rename(window, cx, 2);
        view.update(cx, |this, cx| {
            this.sidebar.set_text("zzz-no-match".into());
            cx.notify();
        });
        window.render_frame(cx);
        assert!(view.read(cx).sidebar_state.bookmark_rename.is_none());
    })
    .unwrap();
}

#[gpui_kit::test]
fn drag_state_is_cleared_when_a_bookmark_drag_ends_anywhere(cx: &mut TestAppContext) {
    let _config = isolated_config("bookmark-drag-state");
    let dir = fixture_dir("bookmark-drag-state");
    let rows = fs::RealBackend::new().read_dir(&dir, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&dir, rows)));
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &dir, cx);
            three_bookmarks(this, &dir);
        });
        window.render_frame(cx);
        // Dropped on the bookmark's own row: no reorder, but the drag is over.
        window.drag_to("bm-0", "bm-0", cx);
        window.render_frame(cx);
        assert!(view.read(cx).sidebar_state.bookmark_drag_from.is_none());
        // Dropped on empty space.
        window.drag_to("bm-1", "p0-content-background", cx);
        window.render_frame(cx);
        assert!(view.read(cx).sidebar_state.bookmark_drag_from.is_none());
    })
    .unwrap();
}

/// Bookmarks for `dir\sub` (a real folder) and `dir\gone` (none), then a check
/// run to completion.
fn bookmark_kept_and_gone(
    cx: &mut TestAppContext,
    window: gpui_kit::AnyWindowHandle,
    view: &Entity<Drift>,
    dir: &std::path::Path,
) -> (String, String) {
    let kept = dir.join("sub").to_string_lossy().into_owned();
    let gone = dir.join("gone").to_string_lossy().into_owned();
    cx.update_window(window, |_, _, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), dir, cx);
            this.settings.bookmarks = vec![kept.clone(), gone.clone()];
            this.request_bookmark_check();
            this.start_due_bookmark_check(cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    (kept, gone)
}

#[gpui_kit::test]
fn a_check_marks_bookmarks_whose_folders_are_gone(cx: &mut TestAppContext) {
    let _config = isolated_config("bookmark-missing-check");
    let dir = fixture_dir("bookmark-missing-check");
    let rows = fs::RealBackend::new().read_dir(&dir, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&dir, rows)));
    let (kept, gone) = bookmark_kept_and_gone(cx, window, &view, &dir);
    cx.update_window(window, |_, window, cx| {
        let this = view.read(cx);
        assert!(!this.is_bookmark_missing(&kept));
        assert!(this.is_bookmark_missing(&gone));
        assert!(!this.chrome.bookmark_check_running);
        // The missing bookmark is kept, not dropped behind the user's back.
        assert_eq!(this.settings.bookmarks, [kept.clone(), gone.clone()]);
        window.render_frame(cx);
        window.find("bm-1");
    })
    .unwrap();

    // The folder coming back clears the mark at the next check.
    std::fs::create_dir_all(&gone).unwrap();
    cx.update_window(window, |_, _, cx| {
        view.update(cx, |this, cx| {
            this.request_bookmark_check();
            this.start_due_bookmark_check(cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, _, cx| {
        assert!(!view.read(cx).is_bookmark_missing(&gone));
    })
    .unwrap();
}

#[gpui_kit::test]
fn opening_a_missing_bookmark_offers_removal_instead_of_navigating(cx: &mut TestAppContext) {
    let _config = isolated_config("bookmark-missing-open");
    let dir = fixture_dir("bookmark-missing-open");
    let rows = fs::RealBackend::new().read_dir(&dir, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&dir, rows)));
    let (kept, _gone) = bookmark_kept_and_gone(cx, window, &view, &dir);
    let before = cx
        .update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.click("bm-1", cx);
            view.read(cx).panels[&PanelId::from(0)].current.clone()
        })
        .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        assert_eq!(
            view.read(cx).panels[&PanelId::from(0)].current,
            before,
            "a missing folder must not be opened"
        );
        assert_eq!(
            view.read(cx).chrome.status_message.as_deref(),
            Some("\"gone\" no longer exists")
        );
        window.render_frame(cx);
        window.click("status-remove-missing-bookmark", cx);
        window.render_frame(cx);
        assert_eq!(
            view.read(cx).settings.bookmarks,
            std::slice::from_ref(&kept)
        );
        // Removal goes through the usual path, so Undo is on offer.
        assert!(window.try_find("status-undo").is_some());
        assert!(window.try_find("status-remove-missing-bookmark").is_none());
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_missing_bookmark_whose_folder_returns_opens_normally(cx: &mut TestAppContext) {
    let _config = isolated_config("bookmark-missing-returns");
    let dir = fixture_dir("bookmark-missing-returns");
    let rows = fs::RealBackend::new().read_dir(&dir, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&dir, rows)));
    let (_, gone) = bookmark_kept_and_gone(cx, window, &view, &dir);
    std::fs::create_dir_all(&gone).unwrap();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("bm-1", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, _, cx| {
        let this = view.read(cx);
        assert!(!this.is_bookmark_missing(&gone));
        assert_eq!(
            this.panels[&PanelId::from(0)].current_path.as_deref(),
            Some(std::path::Path::new(&gone))
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn folder_reads_of_bookmarks_update_the_missing_marks(cx: &mut TestAppContext) {
    let _config = isolated_config("bookmark-missing-reads");
    let dir = fixture_dir("bookmark-missing-reads");
    let rows = fs::RealBackend::new().read_dir(&dir, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&dir, rows)));
    let (kept, gone) = bookmark_kept_and_gone(cx, window, &view, &dir);
    cx.update_window(window, |_, _, cx| {
        view.update(cx, |this, _| {
            // A failed read of a bookmark asks for a check.
            this.note_bookmark_read(std::path::Path::new(&kept), true);
            assert!(this.chrome.bookmark_check_due);
            // A good read of one marked missing clears the mark at once, in
            // any letter case.
            this.note_bookmark_read(std::path::Path::new(&gone.to_uppercase()), false);
            assert!(!this.is_bookmark_missing(&gone));
            // Reads of folders that aren't bookmarks change nothing.
            this.chrome.bookmark_check_due = false;
            this.note_bookmark_read(&dir.join("elsewhere"), true);
            assert!(!this.chrome.bookmark_check_due);
        });
    })
    .unwrap();
}

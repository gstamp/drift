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
        assert!(menu_labels(&view, cx).contains(&"Bookmark this folder".to_string()));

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
        assert!(menu_labels(&view, cx).contains(&"Remove bookmark".to_string()));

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

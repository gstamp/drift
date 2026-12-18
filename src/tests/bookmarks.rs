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

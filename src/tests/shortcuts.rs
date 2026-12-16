use super::*;
use crate::commands::Command;
use crate::panels::PanelId;

#[gpui_kit::test]
fn mouse_side_buttons_step_panel_history(cx: &mut TestAppContext) {
    let _config = isolated_config("mouse-side-buttons");
    let dir = fixture_dir("mouse-side-buttons");
    let sub = dir.join("sub");
    let rows = fs::RealBackend::new().read_dir(&dir, crate::fs::ListingOptions::default());
    let sub_rows = fs::RealBackend::new().read_dir(&sub, crate::fs::ListingOptions::default());
    let backend = fs::MockBackend::seeded(&dir, rows).with_directory(&sub, sub_rows);
    let (window, view) = tab_test_window(cx, Box::new(backend));
    let press = |cx: &mut TestAppContext, direction, at_listing: bool| {
        cx.update_window(window, |_, window, cx| {
            let position = if at_listing {
                window.find("p0-content-background").bounds().center()
            } else {
                // The left edge is sidebar, outside every panel.
                point(px(4.0), window.bounds().size.height / 2.0)
            };
            window.dispatch_event(
                MouseDownEvent {
                    button: MouseButton::Navigate(direction),
                    position,
                    modifiers: Default::default(),
                    click_count: 1,
                    first_mouse: false,
                }
                .to_platform_input(),
                cx,
            );
            window.render_frame(cx);
        })
        .unwrap();
        // History navigation probes the folder off the UI thread.
        cx.run_until_parked();
        cx.read(|cx| view.read(cx).panels[&PanelId::from(0)].current_path.clone())
    };
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &dir, cx);
            this.panel_navigate_path(PanelId::from(0), &sub, cx);
        });
        window.render_frame(cx);
    })
    .unwrap();
    use gpui_kit::NavigationDirection::{Back, Forward};
    assert_eq!(
        press(cx, Back, true),
        Some(dir.to_path_buf()),
        "Back over the listing"
    );
    assert_eq!(
        press(cx, Forward, true),
        Some(sub.clone()),
        "Forward over the listing"
    );
    assert_eq!(
        press(cx, Back, false),
        Some(dir.to_path_buf()),
        "Back outside a panel"
    );
    assert_eq!(
        press(cx, Forward, false),
        Some(sub.clone()),
        "Forward outside a panel"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn shortcut_conflicts_are_case_insensitive_and_keep_keypad_distinct() {
    assert!(shortcuts_overlap("CTRL-K, F5", "ctrl-k"));
    assert!(shortcuts_overlap("Ctrl-Numpad1", "ctrl-numpad1"));
    assert!(!shortcuts_overlap("Ctrl-1", "Ctrl-Numpad1"));
}

#[test]
fn sequence_dispatch_replays_a_mismatched_or_expired_stroke() {
    let now = std::time::Instant::now();
    let pending = Some(("ctrl-k", now));
    assert_eq!(
        shortcut_sequence_candidates(pending, "f5", now),
        vec!["ctrl-k, f5", "f5"]
    );
    assert_eq!(
        shortcut_sequence_candidates(
            pending,
            "f5",
            now + KEY_SEQUENCE_TIMEOUT + std::time::Duration::from_millis(1)
        ),
        vec!["f5"]
    );
}

#[test]
fn clear_commands_change_only_their_own_saved_state() {
    let mut settings = config::Settings::default();
    settings.bookmarks.push("C:\\bookmarked".into());
    settings.recents.push("C:\\recent".into());
    settings.recent_items.push("C:\\recent\\file.txt".into());
    settings.folder_views.insert(
        "c:\\folder".into(),
        config::FolderViewSettings {
            show_files: Some(false),
            ..Default::default()
        },
    );
    settings.track_recents = false;

    clear_saved_state(&mut settings, "recents");
    assert!(settings.recents.is_empty());
    assert!(settings.recent_items.is_empty());
    assert_eq!(settings.bookmarks, ["C:\\bookmarked"]);
    assert_eq!(settings.folder_views.len(), 1);
    assert!(!settings.track_recents);

    clear_saved_state(&mut settings, "bookmarks");
    assert!(settings.bookmarks.is_empty());
    assert_eq!(settings.folder_views.len(), 1);

    clear_saved_state(&mut settings, "folder-views");
    assert!(settings.folder_views.is_empty());
}

#[test]
fn modifier_keys_are_not_shortcut_strokes_by_themselves() {
    for key in ["ctrl", "control", "shift", "alt", "win", "super", "meta"] {
        assert!(is_modifier_only_key(key));
    }
    assert!(!is_modifier_only_key("numpad1"));
    assert!(!is_modifier_only_key("f11"));
}

#[test]
fn numbered_tab_shortcuts_include_the_distinct_keypad_keys() {
    let keymap = default_keymap();
    assert_eq!(keymap[&Command::TabSearch], "ctrl-shift-a");
    assert_eq!(keymap[&Command::TabNext], "ctrl-tab");
    let select = [
        Command::TabSelect1,
        Command::TabSelect2,
        Command::TabSelect3,
        Command::TabSelect4,
        Command::TabSelect5,
        Command::TabSelect6,
        Command::TabSelect7,
        Command::TabSelect8,
        Command::TabSelect9,
    ];
    for (index, command) in select.iter().enumerate() {
        let number = index + 1;
        assert_eq!(
            keymap[command],
            format!("ctrl-{number} | ctrl-numpad{number}")
        );
    }
    assert!(keymap.contains_key(&Command::TabFirst));
    assert!(keymap.contains_key(&Command::TabLast));
}

#[test]
fn shortcut_suffix_is_hidden_in_display_names() {
    assert_eq!(
        crate::display_file_name("Example App.lnk", false, true),
        "Example App"
    );
    assert_eq!(
        crate::display_file_name("Report.LNK", false, true),
        "Report"
    );
    assert_eq!(
        crate::display_file_name("notes.txt", false, true),
        "notes.txt"
    );
    assert_eq!(crate::display_file_name("notes.txt", false, false), "notes");
    assert_eq!(
        crate::display_file_name("Folder.lnk", true, true),
        "Folder.lnk"
    );
}

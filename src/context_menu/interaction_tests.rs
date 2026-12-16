//! Interaction coverage for expandable file menus.
use crate::fs::ListingPort as _;
use crate::overlay::Overlay;
use crate::panels::PanelId;
use crate::tests::{fixture_dir, isolated_config, tab_test_window};
use crate::{fs, ViewMode};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{App, AppContext, Focusable, TestAppContext};

#[gpui_kit::test]
fn context_submenus_expand_nest_filter_and_restore_focus(cx: &mut TestAppContext) {
    let _config = isolated_config("context-submenus");
    let dir = fixture_dir("context-submenus");
    let rows = fs::RealBackend::new().read_dir(&dir, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&dir, rows)));
    fn command(
        label: &str,
        children: Option<Vec<fs::ShellContextCommand>>,
    ) -> fs::ShellContextCommand {
        fs::ShellContextCommand {
            label: label.into(),
            shortcut: None,
            verb: (label == "7z").then(|| "test.7z".into()),
            command_offset: 1,
            category: String::new(),
            children,
            enabled: true,
            checked: false,
            separator_before: false,
            icon_png: None,
        }
    }
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.set_context_menu(Some(
                crate::SearchableContextMenu::test_background(dir.to_path_buf())
                    .with_test_shell_commands(vec![command(
                        "7-Zip",
                        Some(vec![
                            command("Extract here", None),
                            command("Open archive", Some(vec![command("7z", None)])),
                        ]),
                    )]),
            ));
            this.rebuild_file_context_menu();
            window.focus(&this.context.input.read(cx).focus_handle(cx), cx);
            cx.notify();
        });
        window.render_frame(cx);
        let index = |label: &str, cx: &App| {
            view.read(cx)
                .filtered_context_menu_entries()
                .iter()
                .position(|entry| entry.label == label)
                .unwrap()
        };
        assert!(!view
            .read(cx)
            .filtered_context_menu_entries()
            .iter()
            .any(|entry| entry.label == "Extract here"));
        let zip = index("7-Zip", cx);
        let popup_top = window.find("context-menu-popup").bounds().top();
        window.click(format!("ctx-action-{zip}"), cx);
        window.render_frame(cx);
        assert_eq!(window.find("context-menu-popup").bounds().top(), popup_top);
        assert!(view.read(cx).overlays.is(Overlay::ContextMenu));
        assert!(view
            .read(cx)
            .context
            .input
            .read(cx)
            .focus_handle(cx)
            .is_focused(window));
        assert_eq!(
            view.read(cx).filtered_context_menu_entries()[zip + 1].label,
            "Extract here"
        );
        window.press("down", cx);
        window.render_frame(cx);
        // Windows can repeat a pointer event at the same position after a key press.
        window.hover(format!("ctx-action-{zip}"), cx);
        window.render_frame(cx);
        assert_eq!(view.read(cx).context_menus.sel, zip + 1);
        window.press("up", cx);
        window.render_frame(cx);
        assert_eq!(view.read(cx).context_menus.sel, zip);
        let archive = index("Open archive", cx);
        window.click(format!("ctx-action-{archive}"), cx);
        window.render_frame(cx);
        assert_eq!(
            view.read(cx).filtered_context_menu_entries()[archive + 1].label,
            "7z"
        );
        window.press("left", cx);
        window.render_frame(cx);
        assert!(!view
            .read(cx)
            .filtered_context_menu_entries()
            .iter()
            .any(|entry| entry.label == "7z"));
        window.press("left", cx);
        window.render_frame(cx);
        assert_eq!(view.read(cx).context_menus.sel, zip);
        assert!(!view
            .read(cx)
            .filtered_context_menu_entries()
            .iter()
            .any(|entry| entry.label == "Extract here"));
        view.update(cx, |this, cx| {
            this.context.set_text("7z".into());
            this.context_menu_filter_changed();
            cx.notify();
        });
        window.render_frame(cx);
        assert_eq!(
            view.read(cx)
                .filtered_context_menu_entries()
                .iter()
                .map(|entry| entry.label.as_str())
                .collect::<Vec<_>>(),
            ["7-Zip", "Open archive", "7z"]
        );
        assert_eq!(
            view.read(cx).context_menus.sel,
            2,
            "search selects the matching command, not its parent group"
        );
        window.hover("ctx-action-2", cx);
        window.render_frame(cx);
        assert_eq!(view.read(cx).context_menus.sel, 2);
        window.click("ctx-pin-2", cx);
        window.render_frame(cx);
        assert!(
            view.read(cx).overlays.is(Overlay::ContextMenu),
            "pinning must not invoke the shell command"
        );
        assert!(view
            .read(cx)
            .settings
            .pinned_shell_actions
            .iter()
            .any(|pin| pin.verb == "test.7z"));
        view.update(cx, |this, cx| {
            this.context.reset_text();
            this.context_menu_filter_changed();
            this.context_menus.sel = 0;
            cx.notify();
        });
        window.render_frame(cx);
        assert!(
            index("7z", cx) < index("7-Zip", cx),
            "pinning must expose a shortcut before its collapsed parent"
        );
        let layout = index("View", cx);
        window.click(format!("ctx-action-{layout}"), cx);
        window.render_frame(cx);
        let details = index("Details", cx);
        window.click(format!("ctx-action-{details}"), cx);
        window.render_frame(cx);
        assert!(!view.read(cx).overlays.is(Overlay::ContextMenu));
        assert!(view.read(cx).panels[&PanelId::from(0)].view_options.view == ViewMode::Details);
        assert!(view.read(cx).chrome.focus_handle.is_focused(window));
    })
    .unwrap();
    let _ = std::fs::remove_dir_all(dir);
}

/// The Recycle Bin has its own menu: restore and empty, with no Windows shell
/// query. It opens from the sidebar entry and from rows inside the bin.
#[gpui_kit::test]
fn recycle_bin_menus_offer_restore_and_empty(cx: &mut TestAppContext) {
    let _config = isolated_config("recycle-bin-menu");
    let dir = fixture_dir("recycle-bin-menu");
    let mut rows = fs::RealBackend::new().read_dir(&dir, crate::fs::ListingOptions::default());
    // Recycle Bin rows carry a shell item ID in `path`.
    for (index, row) in rows.iter_mut().enumerate() {
        row.path = Some(std::path::PathBuf::from(format!(
            r"C:\$Recycle.Bin\S-1-5-21\$R{index:03}"
        )));
    }
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&dir, rows)));
    let labels = |cx: &App| {
        view.read(cx)
            .filtered_context_menu_entries()
            .iter()
            .map(|entry| entry.label.clone())
            .collect::<Vec<_>>()
    };
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &dir, cx);
            // Fold the groups above Places so the Recycle Bin row is on screen.
            this.sidebar_state.hide_recents = true;
            this.sidebar_state.hide_bookmarks = true;
            this.sidebar_state.hide_storage = true;
            this.sidebar_state.hide_cloud_storage = true;
            cx.notify();
        });
        window.render_frame(cx);

        // Sidebar entry: the panel stays where it is.
        window.right_click("wrap-$Recycle.Bin", cx);
        window.render_frame(cx);
        assert!(view.read(cx).overlays.is(Overlay::ContextMenu));
        assert_eq!(labels(cx), ["Restore all items", "Empty Recycle Bin..."]);
        assert!(
            view.read(cx).panels[&PanelId::from(0)]
                .current_path
                .as_deref()
                == Some(&*dir)
        );
        window.press("escape", cx);
        window.render_frame(cx);
        assert!(!view.read(cx).overlays.is(Overlay::ContextMenu));

        // A row inside the bin (rows stand in for shell item IDs here).
        view.update(cx, |this, cx| {
            this.panels.get_mut(&PanelId::from(0)).unwrap().current_path =
                Some(std::path::PathBuf::from(fs::RECYCLE_BIN_PATH));
            this.panel_context_row(PanelId::from(0), 0, cx);
            this.open_pending_context_menu((200.0, 200.0), window, cx);
        });
        window.render_frame(cx);
        assert!(view.read(cx).overlays.is(Overlay::ContextMenu));
        assert_eq!(labels(cx), ["Restore", "Empty Recycle Bin...", "Refresh"]);

        // Blank space inside the bin.
        view.update(cx, |this, cx| {
            this.set_context_menu(None);
            this.show_background_context_menu(
                PanelId::from(0),
                std::path::PathBuf::from(fs::RECYCLE_BIN_PATH),
                (200.0, 200.0),
                window,
                cx,
            );
        });
        window.render_frame(cx);
        assert_eq!(
            labels(cx),
            ["Restore all items", "Empty Recycle Bin...", "Refresh"]
        );
    })
    .unwrap();
    let _ = std::fs::remove_dir_all(dir);
}

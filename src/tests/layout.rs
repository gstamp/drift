use super::*;
use crate::panels::PanelId;
use crate::EntryView;

#[gpui_kit::test]
fn saved_layout_navigates_to_the_restored_active_tab_path(cx: &mut TestAppContext) {
    let _config = isolated_config("saved-layout-breadcrumb-restore");
    let parent = fixture_dir("saved-layout-breadcrumb-restore");
    let parent = parent.to_string_lossy().into_owned();
    let child = Path::new(&parent)
        .join("sub")
        .to_string_lossy()
        .into_owned();
    let mut snapshot = crate::Drift::empty_tab_snapshot(parent.clone());
    snapshot.breadcrumb_path = Some(child.clone());
    let saved = config::SerNode::Leaf {
        path: Some(parent.clone()),
        tabs: vec![parent],
        active_tab: 0,
        preview_ratio: config::DEFAULT_PREVIEW_RATIO,
        tab_states: vec![Some(snapshot)],
    };
    let (window, view) = tab_test_window(cx, Box::new(fs::RealBackend::new()));

    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            let mut panels = HashMap::new();
            let mut panel_ids = crate::ids::IdGen::new();
            let _tree = {
                let mut store = crate::panels::Store {
                    datasets: &mut this.datasets,
                    backend: &mut this.backend,
                    listing: crate::fs::ListingOptions::default(),
                    portable: Some(&mut this.locations.portable_device_worker),
                    async_directory_reads: true,
                };
                crate::Drift::build_layout(
                    window,
                    cx,
                    &mut store,
                    &mut panels,
                    &mut panel_ids,
                    &mut crate::ids::IdGen::new(),
                    &saved,
                )
            };
            assert_eq!(panels.get(&PanelId::from(0)).unwrap().current, child);
        });
    })
    .unwrap();
}

#[gpui_kit::test]
fn saved_layout_replaces_missing_folders_with_their_nearest_existing_ancestor(
    cx: &mut TestAppContext,
) {
    let _config = isolated_config("saved-layout-missing-folder");
    let root = fixture_dir("saved-layout-missing-folder");
    let missing = root.join("gone").join("deeper");
    let missing_key = missing.to_string_lossy().into_owned();
    let root_key = root.to_string_lossy().into_owned();
    let missing_drive = "Q:\\definitely\\not\\here".to_string();
    let saved = config::SerNode::Leaf {
        path: Some(missing_key.clone()),
        tabs: vec![missing_key.clone(), missing_drive],
        active_tab: 0,
        preview_ratio: config::DEFAULT_PREVIEW_RATIO,
        tab_states: vec![Some(crate::Drift::empty_tab_snapshot(missing_key)), None],
    };
    let (window, view) = tab_test_window(cx, Box::new(fs::RealBackend::new()));

    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            let mut panels = HashMap::new();
            let mut panel_ids = crate::ids::IdGen::new();
            let mut store = crate::panels::Store {
                datasets: &mut this.datasets,
                backend: &mut this.backend,
                listing: crate::fs::ListingOptions::default(),
                portable: Some(&mut this.locations.portable_device_worker),
                async_directory_reads: true,
            };
            crate::Drift::build_layout(
                window,
                cx,
                &mut store,
                &mut panels,
                &mut panel_ids,
                &mut crate::ids::IdGen::new(),
                &saved,
            );
            let panel = panels.get(&PanelId::from(0)).unwrap();
            assert_eq!(panel.current, root_key);
            assert_eq!(panel.tabs.get(0), Some(&root_key));
            assert_eq!(
                panel.tabs.get(1).map(String::as_str),
                Some(fs::default_root().to_string_lossy().as_ref())
            );
        });
    })
    .unwrap();
}

#[gpui_kit::test]
fn saved_layout_restores_archive_tabs_and_falls_back_when_the_archive_is_gone(
    cx: &mut TestAppContext,
) {
    let _config = isolated_config("saved-layout-archive");
    let root = fixture_dir("saved-layout-archive");
    let archive = root.join("pack.zip");
    crate::archives::tests::write_zip(&archive, &[("bin/tool.exe", b"MZ")]);
    let inside = archive.join("bin").to_string_lossy().into_owned();
    let gone = root
        .join("deleted.zip")
        .join("docs")
        .to_string_lossy()
        .into_owned();
    let saved = config::SerNode::Leaf {
        path: Some(inside.clone()),
        tabs: vec![inside.clone(), gone],
        active_tab: 0,
        preview_ratio: config::DEFAULT_PREVIEW_RATIO,
        tab_states: vec![None, None],
    };
    let (window, view) = tab_test_window(cx, Box::new(fs::RealBackend::new()));
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            let mut panels = HashMap::new();
            let mut panel_ids = crate::ids::IdGen::new();
            let mut store = crate::panels::Store {
                datasets: &mut this.datasets,
                backend: &mut this.backend,
                listing: crate::fs::ListingOptions::default(),
                portable: Some(&mut this.locations.portable_device_worker),
                async_directory_reads: false,
            };
            crate::Drift::build_layout(
                window,
                cx,
                &mut store,
                &mut panels,
                &mut panel_ids,
                &mut crate::ids::IdGen::new(),
                &saved,
            );
            let panel = panels.get(&PanelId::from(0)).unwrap();
            assert_eq!(panel.current, inside);
            let names: Vec<_> = this.datasets[&inside]
                .iter()
                .map(|row| row.view.name.to_string())
                .collect();
            assert_eq!(names, vec!["tool.exe"]);
            assert_eq!(
                panel.tabs.get(1).map(String::as_str),
                Some(root.to_string_lossy().as_ref())
            );
        });
    })
    .unwrap();
}

#[test]
fn archive_folders_report_changes_when_the_archive_file_changes() {
    let root = fixture_dir("archive-stamp");
    let archive = root.join("pack.zip");
    crate::archives::tests::write_zip(&archive, &[("bin/a.txt", b"a")]);
    let bin = archive.join("bin");
    let before = crate::directory_watch::directory_stamp(&bin);
    assert!(matches!(before, crate::DirectoryStamp::Readable(_)));
    assert_eq!(crate::directory_watch::directory_stamp(&bin), before);
    std::thread::sleep(std::time::Duration::from_millis(20));
    crate::archives::tests::write_zip(&archive, &[("bin/a.txt", b"a"), ("bin/b.txt", b"bb")]);
    assert_ne!(crate::directory_watch::directory_stamp(&bin), before);
    // A folder that disappears from the archive becomes unavailable.
    crate::archives::tests::write_zip(&archive, &[("other.txt", b"o")]);
    assert!(matches!(
        crate::directory_watch::directory_stamp(&bin),
        crate::DirectoryStamp::Unavailable(_)
    ));
}

#[gpui_kit::test]
fn system_theme_poll_updates_the_observer_without_changing_panel_state(cx: &mut TestAppContext) {
    let _config_dir = isolated_config("system-theme-poll");
    let (window, view) = tab_test_window(cx, Box::new(fs::RealBackend::new()));
    let _ = window;
    let current_dark = config::system_prefers_dark();
    let panel_state_before = view.read_with(cx, |this, _| {
        let panel = this.panels.get(&this.active).unwrap();
        (
            this.active,
            panel.current.clone(),
            panel.selection.clone(),
            panel.tabs.len(),
        )
    });

    cx.update(|cx| {
        view.update(cx, |this, _| {
            this.settings.scheme = "system".to_string();
            this.system_theme_is_dark = !current_dark;
            this.next_system_theme_check =
                std::time::Instant::now() - std::time::Duration::from_secs(1);
        });
        Theme::change(
            if current_dark {
                ThemeMode::Light
            } else {
                ThemeMode::Dark
            },
            None,
            cx,
        );
    });

    let changed = cx.update(|cx| view.update(cx, |this, cx| this.poll_system_theme(cx)));
    assert!(changed);
    assert_eq!(
        cx.update(|cx| Theme::global(cx).is_dark()),
        current_dark,
        "System theme polling should update GPUI's active theme"
    );
    let expected_system_palette = view.read_with(cx, |this, _| this.settings.palette().main);
    let live_palette = view.read_with(cx, |this, _| this.palette.main);
    assert_eq!(live_palette, expected_system_palette);
    let panel_state_after = view.read_with(cx, |this, _| {
        let panel = this.panels.get(&this.active).unwrap();
        (
            this.active,
            panel.current.clone(),
            panel.selection.clone(),
            panel.tabs.len(),
        )
    });
    assert_eq!(panel_state_after, panel_state_before);

    cx.update(|cx| {
        view.update(cx, |this, _| {
            this.settings.scheme = "sirius".to_string();
            this.system_theme_is_dark = !current_dark;
            this.next_system_theme_check =
                std::time::Instant::now() - std::time::Duration::from_secs(1);
            this.palette = this.settings.palette();
        });
        Theme::change(
            if current_dark {
                ThemeMode::Light
            } else {
                ThemeMode::Dark
            },
            None,
            cx,
        );
    });
    let named_scheme_changed =
        cx.update(|cx| view.update(cx, |this, cx| this.poll_system_theme(cx)));
    assert!(!named_scheme_changed);
    assert_eq!(
        cx.update(|cx| Theme::global(cx).is_dark()),
        !current_dark,
        "A named scheme should not be overwritten by the system observer"
    );
    assert_eq!(
        view.read_with(cx, |this, _| this.palette.main),
        view.read_with(cx, |this, _| this.settings.palette().main)
    );
}

#[test]
fn saved_active_panel_uses_leaf_order_not_transient_ids() {
    let sparse_saved_ids = vec![PanelId::from(2), PanelId::from(7), PanelId::from(11)];
    let ordinal = active_panel_ordinal(&sparse_saved_ids, PanelId::from(11));
    assert_eq!(ordinal, Some(2));
    let rebuilt_ids = vec![PanelId::from(0), PanelId::from(1), PanelId::from(2)];
    assert_eq!(
        panel_from_ordinal(&rebuilt_ids, ordinal),
        Some(PanelId::from(2))
    );
    assert_eq!(panel_from_ordinal(&rebuilt_ids, Some(9)), None);
    assert_eq!(
        adjacent_panel(&sparse_saved_ids, PanelId::from(7), -1),
        Some(PanelId::from(2))
    );
    assert_eq!(
        adjacent_panel(&sparse_saved_ids, PanelId::from(7), 1),
        Some(PanelId::from(11))
    );
    assert_eq!(
        adjacent_panel(&sparse_saved_ids, PanelId::from(2), -1),
        None
    );
    assert_eq!(
        adjacent_panel(&sparse_saved_ids, PanelId::from(11), 1),
        None
    );
}

#[gpui_kit::test]
fn quick_access_toggle_hides_and_restores_the_whole_sidebar(cx: &mut TestAppContext) {
    let _config = isolated_config("quick-access-toggle");
    let dir = fixture_dir("quick-access-toggle");
    std::fs::create_dir_all(&dir).unwrap();
    let rows = fs::RealBackend::new().read_dir(&dir, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&dir, rows)));
    cx.update(|cx| {
        assert!(view.read(cx).settings.quick_access_visible);
        assert_eq!(view.read(cx).sidebar_target_width(), crate::SIDEBAR_WIDTH);
    });

    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.run_action("sidebar.quick-access.toggle", window, cx);
        });
        assert!(!view.read(cx).settings.quick_access_visible);
        assert_eq!(view.read(cx).sidebar_target_width(), 0.0);

        view.update(cx, |this, cx| {
            this.run_action("sidebar.quick-access.toggle", window, cx);
        });
        assert!(view.read(cx).settings.quick_access_visible);
        assert_eq!(view.read(cx).sidebar_target_width(), crate::SIDEBAR_WIDTH);
    })
    .unwrap();
}

#[gpui_kit::test]
fn storage_sidebar_shows_portable_devices_and_opens_typed_roots(cx: &mut TestAppContext) {
    let _config = isolated_config("portable-storage-sidebar");
    let (window, view) = tab_test_window(cx, Box::new(fs::RealBackend::new()));
    let device = crate::portable_devices::PortableDevice {
        id: "test-pixel-device".into(),
        name: "Pixel 9a".into(),
        manufacturer: Some("Google".into()),
        kind: crate::portable_devices::DeviceKind::Portable,
    };
    let root = device.root();
    let root_key = root.key();

    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.locations
                .portable_device_worker
                .set_devices_for_test(vec![device]);
            this.settings.quick_access_visible = true;
            this.sidebar_state.hide_storage = false;
            this.sidebar_state.hide_recents = true;
            this.sidebar_state.hide_bookmarks = true;
            this.sidebar_state.hide_places = true;
            cx.notify();
        });
        window.render_frame(cx);
        assert!(window.try_find("portable-device-0").is_some());

        window.click("portable-device-0", cx);
        let app = view.read(cx);
        let panel = &app.panels[&app.active];
        assert_eq!(panel.current, root_key);
        assert!(panel.current_path.is_none());
        assert_eq!(
            crate::portable_devices::parse_location_key(&panel.current),
            Some(root)
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn visited_unc_shares_survive_restart_and_recents_being_disabled(cx: &mut TestAppContext) {
    let _config = isolated_config("remember-network-shares");
    let path = Path::new(r"\\server\Backups\Folder");
    let (handle, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(path, Vec::new())));
    cx.update_window(handle, |_, _, cx| {
        view.update(cx, |this, cx| {
            this.settings
                .set_recent_storage(config::RecentStorage::Never);
            this.panel_navigate_path(PanelId::from(0), path, cx);
            assert_eq!(
                this.settings.known_network_shares,
                vec![r"\\server\Backups"]
            );
            this.remember_network_share(Path::new(r"\\SERVER\backups\Other"));
            assert_eq!(
                this.settings.known_network_shares,
                vec![r"\\server\Backups"]
            );
            assert!(this.settings.recents.is_empty());
            assert!(this
                .this_pc_entries()
                .iter()
                .any(|entry| entry.path.as_deref() == Some(Path::new(r"\\server\Backups"))));
        });
    })
    .unwrap();
    let saved = config::load_from(&crate::tests::test_config_store().settings_path());
    assert_eq!(saved.known_network_shares, vec![r"\\server\Backups"]);
    let (_, reopened) = tab_test_window(
        cx,
        Box::new(fs::MockBackend::seeded(Path::new(r"C:\"), Vec::new())),
    );
    cx.update(|cx| {
        assert!(reopened
            .read(cx)
            .locations
            .network_shares
            .iter()
            .any(|entry| entry.path.as_deref() == Some(Path::new(r"\\server\Backups"))))
    });
}

#[gpui_kit::test]
fn options_choice_menu_selects_directly_and_keeps_dialog_open(cx: &mut TestAppContext) {
    let _config = isolated_config("options-choice");
    let dir = fixture_dir("options-choice");
    let rows = fs::RealBackend::new().read_dir(&dir, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&dir, rows)));
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.open_overlay(Overlay::Options);
            cx.notify();
        });
        window.render_frame(cx);
        window.click("quick-option-color-scheme", cx);
        window.press("down", cx);
        window.press("enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, _, cx| {
        // System is first in the list, so one step down picks Tidewater.
        assert_eq!(view.read(cx).settings.scheme, "tidewater");
        assert!(view.read(cx).overlays.is(Overlay::Options));
        assert_eq!(
            config::load_from(&crate::tests::test_config_store().settings_path()).scheme,
            "tidewater"
        );
    })
    .unwrap();
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui_kit::test]
fn popups_isolate_content_and_restore_focus_on_dismissal(cx: &mut TestAppContext) {
    let _config = isolated_config("popup-boundaries");
    let dir = fixture_dir("popup-boundaries");
    let template = fs::RealBackend::new()
        .read_dir(&dir, crate::fs::ListingOptions::default())
        .into_iter()
        .next()
        .unwrap();
    let rows = (0..100)
        .map(|index| FileEntry {
            view: EntryView {
                name: format!("row-{index:03}.txt").into(),
                ..template.view.clone()
            },
            path: Some(dir.join(format!("row-{index:03}.txt"))),
            is_folder: false,
            ..template.clone()
        })
        .collect();
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&dir, rows)));
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &dir, cx);
            this.panels
                .get_mut(&PanelId::from(0))
                .unwrap()
                .view_options
                .view = ViewMode::Details;
            this.settings.single_click_to_open = false;
            cx.notify();
        });
        window.render_frame(cx);
        for mode in 0..3 {
            view.update(cx, |this, cx| {
                this.panels
                    .get_mut(&PanelId::from(0))
                    .unwrap()
                    .selection
                    .clear();
                let popup_focus = this.pickers.palette.input.read(cx).focus_handle(cx);
                window.focus(&popup_focus, cx);
                match mode {
                    0 => {
                        this.open_overlay(Overlay::Options);
                    }
                    1 => {
                        this.open_overlay(Overlay::CommandPalette);
                    }
                    _ => {
                        this.set_context_menu(Some(crate::SearchableContextMenu::test_background(
                            dir.to_path_buf(),
                        )));
                        this.rebuild_file_context_menu()
                    }
                }
                cx.notify();
            });
            window.render_frame(cx);
            let popup = match mode {
                0 => "quick-options-dialog",
                1 => "palette-popup",
                _ => "context-menu-popup",
            };
            if mode == 1 {
                assert!(
                    window.find("palette-popup").bounds().size.height > px(500.0),
                    "command viewport collapsed despite available commands"
                );
                assert!(
                    view.read(cx).pickers.palette_scroll.max_offset().y > px(0.0),
                    "command rows were clipped without a scroll range"
                );
            }
            // Padding is part of the popup, not an outside-click dismissal.
            window.click_at(popup, point(px(4.0), px(4.0)), cx);
            window.render_frame(cx);
            let open = |this: &Drift| match mode {
                0 => this.overlays.is(Overlay::Options),
                1 => this.overlays.is(Overlay::CommandPalette),
                _ => this.overlays.is(Overlay::ContextMenu),
            };
            assert!(open(view.read(cx)), "content click dismissed popup {mode}");
            let scroll = view.read(cx).tab_scroll(PanelId::from(0), "details");
            let before = scroll.offset();
            window.scroll(
                "p0-row-0",
                gpui_kit::ScrollDelta::Pixels(point(px(0.0), px(-100.0))),
                cx,
            );
            window.hover("p0-row-0", cx);
            assert_eq!(scroll.offset(), before, "popup leaked scrolling {mode}");
            let selection = view.read(cx).panel_selected_indices(PanelId::from(0));
            // Click the far right of a real file row, outside every popup.
            // Repeating the click after dismissal proves this is an actionable target.
            let row_offset = point(
                window.find("p0-row-0").bounds().size.width - px(8.0),
                px(4.0),
            );
            window.click_at("p0-row-0", row_offset, cx);
            window.render_frame(cx);
            assert!(
                !open(view.read(cx)),
                "outside click did not dismiss popup {mode}"
            );
            assert_eq!(
                view.read(cx).panel_selected_indices(PanelId::from(0)),
                selection,
                "dismiss click leaked {mode}"
            );
            assert!(
                view.read(cx).chrome.focus_handle.is_focused(window),
                "focus not restored {mode}"
            );
            window.click_at("p0-row-0", row_offset, cx);
            assert_eq!(
                view.read(cx).panel_selected_indices(PanelId::from(0)),
                vec![0]
            );
        }
    })
    .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui_kit::test]
fn app_menu_blocks_hover_on_controls_underneath(cx: &mut TestAppContext) {
    let _config = isolated_config("app-menu-occlusion");
    let dir = fixture_dir("app-menu-occlusion");
    let rows = fs::RealBackend::new().read_dir(&dir, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&dir, rows)));
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &dir, cx);
            this.settings.tooltips_enabled = true;
            this.open_overlay(Overlay::AppMenu);
            cx.notify();
        });
        window.render_frame(cx);
        // The menu overlaps the sidebar, whose group headers and places have
        // hover tooltips. None of them may react through the menu.
        for row in [
            "app-menu-goto",
            "app-menu-commands",
            "app-menu-load-layout",
            "app-menu-save-layout",
            "app-menu-options",
            "app-menu-drift-setup",
        ] {
            for x in [4.0, 60.0, 120.0, 200.0] {
                let bounds = window.find(row).bounds();
                let position = point(
                    bounds.origin.x + px(x),
                    bounds.origin.y + bounds.size.height / 2.0,
                );
                window.dispatch_event(
                    gpui_kit::MouseMoveEvent {
                        position,
                        pressed_button: None,
                        modifiers: Default::default(),
                    }
                    .to_platform_input(),
                    cx,
                );
                window.render_frame(cx);
                assert!(
                    !view
                        .read(cx)
                        .chrome
                        .tooltip_layer
                        .read(cx)
                        .has_active_trigger(),
                    "hovering {row} at x={x} reached a control under the menu"
                );
            }
        }
        assert!(view.read(cx).overlays.is(Overlay::AppMenu));
        window.click("app-menu-options", cx);
        window.render_frame(cx);
        assert!(
            view.read(cx).overlays.is(Overlay::Options),
            "menu item click was swallowed"
        );
        assert!(!view.read(cx).overlays.is(Overlay::AppMenu));
    })
    .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui_kit::test]
fn setup_dialog_exposes_each_windows_shell_hook_separately(cx: &mut TestAppContext) {
    let _config = isolated_config("setup-shell-hooks");
    let dir = fixture_dir("setup-shell-hooks");
    let rows = fs::RealBackend::new().read_dir(&dir, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&dir, rows)));
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.settings.windows_shell.win_e = true;
            this.settings.windows_shell.open_folders = true;
            this.settings.windows_shell.context_menu = false;
            this.settings.windows_shell.add_to_path = false;
            this.open_setup_dialog(cx);
            cx.notify();
        });
        window.render_frame(cx);
        for id in [
            "setup-win-e",
            "setup-open-folders",
            "setup-context-menu",
            "setup-path",
        ] {
            window.find(id);
        }

        window.click("setup-win-e", cx);
        window.render_frame(cx);
        window.click("setup-open-folders", cx);
        window.render_frame(cx);
        window.click("setup-context-menu", cx);
        window.render_frame(cx);
        window.click("setup-path", cx);
        window.render_frame(cx);

        view.read_with(cx, |this, _| {
            let draft = this.chrome.setup.as_ref().expect("setup dialog is open");
            assert!(draft.initial.win_e);
            assert!(draft.initial.open_folders);
            assert!(!draft.initial.context_menu);
            assert!(!draft.initial.add_to_path);
            assert!(!draft.choices.win_e);
            assert!(!draft.choices.open_folders);
            assert!(draft.choices.context_menu);
            assert!(draft.choices.add_to_path);
        });
    })
    .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui_kit::test]
fn sidebar_groups_and_options_do_not_change_the_listing(cx: &mut TestAppContext) {
    let _config = isolated_config("tooltip-parity-menus");
    let dir = fixture_dir("tooltip-parity-menus");
    let rows = fs::RealBackend::new().read_dir(&dir, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&dir, rows)));
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &dir, cx);
            this.set_sidebar_group_menu(Some(("Recents".into(), point(px(30.0), px(70.0)))));
            cx.notify();
        });
        window.render_frame(cx);
        let location = view.read(cx).panels[&PanelId::from(0)].current.clone();
        window.click("sidebar-group-down", cx);
        assert_eq!(view.read(cx).sidebar_group_order()[0], "Bookmarks");
        assert_eq!(view.read(cx).panels[&PanelId::from(0)].current, location);
        view.update(cx, |this, cx| {
            this.view_peek = Some(PanelId::from(0));
            cx.notify();
        });
        window.render_frame(cx);
        window.find("p0-view-popup");
        window.dispatch_event(
            gpui_kit::PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                position: point(px(400.0), px(200.0)),
                pressed_button: None,
                modifiers: Default::default(),
            }),
            cx,
        );
        assert!(view.read(cx).view_peek.is_none());
        assert_eq!(view.read(cx).panels[&PanelId::from(0)].current, location);
        view.update(cx, |this, cx| {
            this.open_overlay(Overlay::Options);
            cx.notify();
        });
        window.render_frame(cx);
        window.find("quick-options-dialog");
        assert_eq!(view.read(cx).panels[&PanelId::from(0)].current, location);
    })
    .unwrap();
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui_kit::test]
fn panel_quick_menu_opens_as_popup_without_moving_listing(cx: &mut TestAppContext) {
    let _config = isolated_config("panel-menu-popup");
    let dir = fixture_dir("panel-menu-popup");
    let rows = fs::RealBackend::new().read_dir(&dir, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&dir, rows)));

    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &dir, cx)
        });
        window.render_frame(cx);
        let row_before = window.find("p0-row-0").bounds();
        window.click("p0-menu", cx);
        window.render_frame(cx);
        let popup = window.find("p0-action-menu-popup").bounds();
        let button = window.find("p0-menu").bounds();
        let row_after = window.find("p0-row-0").bounds();
        assert_eq!(
            row_after, row_before,
            "opening the menu must not reflow rows"
        );
        assert!(popup.top() >= button.bottom() - px(1.0));
        assert!(view.read(cx).panels[&PanelId::from(0)].show_menu);

        window.press("escape", cx);
        window.render_frame(cx);
        assert!(!view.read(cx).panels[&PanelId::from(0)].show_menu);
        assert!(view.read(cx).chrome.focus_handle.is_focused(window));

        window.click("p0-menu", cx);
        window.render_frame(cx);
        window.click("p0-row-0", cx);
        window.render_frame(cx);
        assert!(!view.read(cx).panels[&PanelId::from(0)].show_menu);
        assert!(view
            .read(cx)
            .panel_selected_indices(PanelId::from(0))
            .is_empty());
    })
    .unwrap();
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui_kit::test]
fn window_title_tracks_the_active_location(cx: &mut TestAppContext) {
    let _config = isolated_config("window-title");
    let dir = fixture_dir("window-title");
    let rows = fs::RealBackend::new().read_dir(&dir, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&dir, rows)));
    cx.update_window(window, |_, _, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &dir, cx);
            let key = this.panels[&PanelId::from(0)].current.clone();
            let short = dir
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            let display = crate::panels::home_relative_display(
                &key,
                crate::panels::profile_home().as_deref(),
            )
            .unwrap_or_else(|| key.clone());
            assert_eq!(
                this.window_title_for(&key),
                format!("{short} ({display}) - Drift")
            );
            assert_eq!(this.window_title_for("This PC"), "This PC - Drift");
        });
    })
    .unwrap();
}

#[test]
fn grid_card_layout_is_compact_and_reserves_two_name_lines() {
    // Heights before this change: icon box plus four rem of text and padding.
    let rem = 16.0;
    let old = [
        ("small", 44.0),
        ("medium", 60.0),
        ("large", 84.0),
        ("extra-large", 112.0),
    ];
    for (size, old_box) in old {
        let layout = GridCardLayout::new(size, rem, 1.0);
        let old_height = old_box + rem * 4.0;
        assert!(
            layout.card_height() < old_height - 8.0,
            "{size}: card {} is not clearly shorter than {old_height}",
            layout.card_height()
        );
        assert!(
            layout.spacing < rem * 0.5,
            "{size}: row spacing not reduced"
        );
        assert!(layout.padding < rem * 0.5, "{size}: padding not reduced");
        // The name block is exactly two lines; the card height is the sum of
        // its parts, so nothing spills past the fixed card height.
        assert_eq!(layout.name_height(), layout.name_line * 2.0);
        let parts = layout.padding * 2.0
            + layout.icon_box
            + layout.inner_gap * 2.0
            + layout.name_height()
            + layout.size_line;
        assert!((layout.card_height() - parts).abs() < f32::EPSILON);
    }
    // Scaling applies uniformly to every dimension.
    let base = GridCardLayout::new("medium", rem, 1.0);
    let zoomed = GridCardLayout::new("medium", rem, 1.5);
    assert!((zoomed.card_height() - base.card_height() * 1.5).abs() < 0.01);
    assert!((zoomed.card_width - base.card_width * 1.5).abs() < 0.01);
}

#[gpui_kit::test]
fn mapped_drive_capacity_reaches_the_sidebar_before_the_network_browse(cx: &mut TestAppContext) {
    let _config = isolated_config("mapped-drive-capacity");
    let (_window, view) = tab_test_window(cx, Box::new(fs::RealBackend::new()));
    view.update(cx, |this, _| {
        // Discovery may still be running; the quick mapped-drive result must
        // land on its own.
        this.apply_mapped_drives(vec![fs::NetworkDriveInfo {
            letter: 'Q',
            label: "shared (Q:)".into(),
            remote_path: Some(PathBuf::from(r"\\server\shared")),
            usage: Some((400, 100)),
            filesystem: Some("NTFS".into()),
        }]);
        assert_eq!(
            this.locations.drive_inventory.usage_by_letter.get(&'Q'),
            Some(&(400, 100))
        );
        assert_eq!(this.path_short_label("Q:\\"), "shared (Q:)");
    });
}

#[gpui_kit::test]
fn load_layout_picker_filters_and_restores_panels_and_sidebar(cx: &mut TestAppContext) {
    let _config = isolated_config("layout-load-picker");
    let root = fixture_dir("layout-load-picker");
    let rows = fs::RealBackend::new().read_dir(&root, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&root, rows)));
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            // "Wide": two panels, a wide sidebar with Recents collapsed.
            this.run_action("panel.split-v", window, cx);
            this.settings.sidebar_width = 320.0;
            this.set_sidebar_group_hidden("Recents", true);
            this.save_named_layout("Wide".into(), false, None);
            // "Focus": one panel, no sidebar.
            this.run_action("layout.reset", window, cx);
            this.settings.quick_access_visible = false;
            this.set_sidebar_group_hidden("Recents", false);
            this.save_named_layout("Focus".into(), false, None);
        });
        assert_eq!(view.read(cx).panel_leaf_ids().len(), 1);
        let saved = view.read(cx).settings.saved_layouts[0]
            .sidebar
            .clone()
            .unwrap();
        assert!(saved.visible);
        assert_eq!(saved.width, 320.0);
        assert_eq!(saved.closed_groups, vec!["Recents".to_string()]);

        // The app menu opens the picker rather than an inline submenu.
        view.update(cx, |this, cx| {
            this.open_overlay(Overlay::AppMenu);
            cx.notify();
        });
        window.render_frame(cx);
        window.click("app-menu-load-layout", cx);
        window.render_frame(cx);
        assert!(view.read(cx).overlays.is(Overlay::LayoutSave));
        assert_eq!(
            view.read(cx).session.layout_save.mode,
            crate::layout_save::LayoutPopupMode::Load
        );
        assert!(view
            .read(cx)
            .session
            .layout_load_input
            .read(cx)
            .focus_handle(cx)
            .is_focused(window));
        window.input("wi", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let items = view.read(cx).layout_save_view().items;
        assert_eq!(items, vec![crate::layout_save::LayoutSaveItem::Existing(0)]);
        window.press("enter", cx);
        window.render_frame(cx);
        let this = view.read(cx);
        assert!(!this.overlays.is(Overlay::LayoutSave));
        assert_eq!(this.session.active_saved_layout.as_deref(), Some("Wide"));
        assert_eq!(this.panel_leaf_ids().len(), 2);
        assert!(this.settings.quick_access_visible);
        assert_eq!(this.sidebar_target_width(), 320.0);
        assert!(this.sidebar_state.hide_recents);
        assert_eq!(
            this.settings.sidebar_closed_groups,
            vec!["Recents".to_string()]
        );
    })
    .unwrap();

    // The palette command opens the same picker; an unmatched name explains
    // itself and loads nothing.
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| this.run_action("layout.load", window, cx));
        window.render_frame(cx);
        window.input("nothing", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.press("enter", cx);
        assert!(view.read(cx).overlays.is(Overlay::LayoutSave));
        assert!(view.read(cx).session.layout_save.error.is_some());
        window.press("escape", cx);
        assert!(!view.read(cx).overlays.is(Overlay::LayoutSave));
        view.update(cx, |this, cx| this.run_action("layout.load", window, cx));
        window.render_frame(cx);
        // Down then Enter picks the second layout.
        window.press("down", cx);
        window.press("enter", cx);
        window.render_frame(cx);
        let this = view.read(cx);
        assert_eq!(this.session.active_saved_layout.as_deref(), Some("Focus"));
        assert_eq!(this.panel_leaf_ids().len(), 1);
        assert!(!this.settings.quick_access_visible);
        assert!(!this.sidebar_state.hide_recents);
    })
    .unwrap();
    let _ = std::fs::remove_dir_all(root);
}

#[gpui_kit::test]
fn collapsed_sidebar_groups_are_remembered(cx: &mut TestAppContext) {
    let _config = isolated_config("sidebar-groups");
    let root = fixture_dir("sidebar-groups");
    let rows = fs::RealBackend::new().read_dir(&root, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&root, rows)));
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("hdr-recent", cx);
        window.render_frame(cx);
        assert!(view.read(cx).sidebar_state.hide_recents);
        let saved = config::load_from(&crate::tests::test_config_store().settings_path());
        assert_eq!(saved.sidebar_closed_groups, vec!["Recents".to_string()]);
        window.click("hdr-recent", cx);
        assert!(!view.read(cx).sidebar_state.hide_recents);
        let saved = config::load_from(&crate::tests::test_config_store().settings_path());
        assert!(saved.sidebar_closed_groups.is_empty());
    })
    .unwrap();
    let _ = std::fs::remove_dir_all(root);
}

#[gpui_kit::test]
fn startup_layout_sidebar_applies_only_when_asked(cx: &mut TestAppContext) {
    let _config = isolated_config("startup-layout-sidebar");
    let root = fixture_dir("startup-layout-sidebar");
    let mut settings = config::Settings {
        startup_mode: config::StartupMode::SavedLayout,
        startup_layout: "Focus".into(),
        ..config::Settings::default()
    };
    settings.saved_layouts.push(config::SavedLayout {
        name: "Focus".into(),
        tree: config::SerNode::Leaf {
            path: Some(root.to_string_lossy().into_owned()),
            tabs: Vec::new(),
            active_tab: 0,
            preview_ratio: 0.5,
            tab_states: Vec::new(),
        },
        active_panel: None,
        window: None,
        sidebar: Some(config::LayoutSidebar {
            visible: false,
            collapsed: false,
            width: 300.0,
            closed_groups: vec!["Places".into()],
        }),
    });
    config::save_to(
        &crate::tests::test_config_store().settings_path(),
        &settings,
    );
    let rows = fs::RealBackend::new().read_dir(&root, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&root, rows)));
    cx.update_window(window, |_, _, cx| {
        // A window built without the startup request (a new window) keeps
        // the saved sidebar settings.
        let this = view.read(cx);
        assert!(this.settings.quick_access_visible);
        assert!(!this.sidebar_state.hide_places);
        view.update(cx, |this, _| this.apply_startup_layout_sidebar());
        let this = view.read(cx);
        assert!(!this.settings.quick_access_visible);
        assert!(this.sidebar_state.hide_places);
        assert_eq!(this.settings.sidebar_width, 300.0);
        assert_eq!(this.sidebar_state.display_width, 0.0);
    })
    .unwrap();
    let _ = std::fs::remove_dir_all(root);
}

#[gpui_kit::test]
fn sidebar_edge_strip_takes_the_pointer_on_both_sides_and_respects_small_windows(
    cx: &mut TestAppContext,
) {
    let _config = isolated_config("sidebar-resize-limits");
    let root = fixture_dir("sidebar-resize-limits");
    let rows = fs::RealBackend::new().read_dir(&root, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&root, rows)));
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let handle = window.find("sidebar-resize-handle").bounds();
        // 2px right of the sidebar edge is over the workspace; the strip
        // must still win the hit test there.
        let position = point(handle.right() - px(1.0), handle.center().y);
        window.dispatch_event(
            gpui_kit::MouseDownEvent {
                button: MouseButton::Left,
                position,
                modifiers: Default::default(),
                click_count: 1,
                first_mouse: false,
            }
            .to_platform_input(),
            cx,
        );
        // Under the workspace, the press also started a rubber-band
        // selection in the panel.
        assert!(view.read(cx).gestures.rectangle_selection.is_none());
        assert!(view.read(cx).gestures.selection_sweep.is_none());
        assert!(view.read(cx).sidebar_state.resize.is_some());
        view.update(cx, |this, _| {
            this.finish_sidebar_resize();
        });

        // A 640px window leaves the panels at least MIN_WORKSPACE_WIDTH.
        let limit = crate::layout_chrome::sidebar_width_limit(640.0);
        assert_eq!(
            limit,
            640.0 - crate::layout_chrome::MIN_WORKSPACE_WIDTH - crate::WORKSPACE_GUTTER
        );
        view.update(cx, |this, _| {
            this.sidebar_state.window_width = 640.0;
            this.begin_sidebar_resize(200.0);
            this.update_sidebar_resize(900.0);
            this.finish_sidebar_resize();
        });
        assert_eq!(view.read(cx).settings.sidebar_width, limit.round());
        // A width saved in a big window is drawn narrower in a small one
        // but kept for when the window grows again.
        view.update(cx, |this, _| {
            this.settings.sidebar_width = 460.0;
            this.sidebar_state.window_width = 640.0;
        });
        assert_eq!(view.read(cx).sidebar_expanded_width(), limit);
        view.update(cx, |this, _| this.sidebar_state.window_width = 2000.0);
        assert_eq!(view.read(cx).sidebar_expanded_width(), 460.0);
        assert_eq!(
            view.read(cx).capture_layout_sidebar().width,
            460.0,
            "layouts save the setting, not the narrowed width"
        );
    })
    .unwrap();
    let _ = std::fs::remove_dir_all(root);
}

#[gpui_kit::test]
fn first_launch_opens_the_system_drive_with_its_rows(cx: &mut TestAppContext) {
    // A fresh install has no saved layout and no startup folder, so the first
    // panel starts at the "Primary Disk (C:)" alias. It must land on the real
    // C:\ listing, not an empty dataset keyed by the label.
    let _config = isolated_config("first-launch-default-location");
    let root = PathBuf::from("C:\\");
    let mut users = fs::entry_for_parts(
        "Users",
        true,
        0,
        None,
        None,
        None,
        crate::cloud_sync::CloudFileStatus::default(),
    );
    users.path = Some(root.join("Users"));
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&root, vec![users])));
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let app = view.read(cx);
        let panel = &app.panels[&PanelId::from(0)];
        assert_eq!(panel.current, "C:\\");
        assert_eq!(panel.current_path.as_deref(), Some(root.as_path()));
        let names: Vec<_> = panel
            .entries(&app.datasets)
            .iter()
            .map(|entry| entry.view.name.to_string())
            .collect();
        assert_eq!(names, ["Users"]);
        assert!(panel.has_visible_entries(&app.datasets));
    })
    .unwrap();
}

use super::*;
use crate::panels::PanelId;

#[test]
fn restored_tab_opens_at_its_remembered_breadcrumb_location() {
    let parent = r"C:\parent".to_string();
    let child = r"C:\parent\child".to_string();
    let mut snapshot = crate::Drift::empty_tab_snapshot(parent.clone());
    snapshot.breadcrumb_path = Some(child.clone());
    snapshot.history = vec![child.clone(), parent.clone()];
    snapshot.history_idx = Some(1);
    snapshot.selected_names.push("root-item.txt".into());

    let mut tabs = crate::tabs::Tabs::restore(
        vec![parent.clone()],
        vec![Some(snapshot)],
        &mut crate::ids::IdGen::new(),
    );
    let tab = tabs.record(0).unwrap();
    assert_eq!(tab.path, child);
    assert_eq!(tab.breadcrumb_path, child);
    let restored = tabs.state(0).unwrap().as_ref().unwrap();
    assert_eq!(restored.path, child);
    assert_eq!(restored.history_idx, Some(0));
    assert!(restored.selected_names.is_empty());

    // An explicit parent navigation remains at the parent in this session.
    tabs.set_location(0, parent.clone());
    assert_eq!(tabs.get(0), Some(&parent));
    assert_eq!(tabs.record(0).unwrap().breadcrumb_path, child);
}

#[test]
fn tree_rows_expand_folders_inside_an_archive() {
    let root = fixture_dir("tree-archive");
    let archive = root.join("pack.zip");
    crate::archives::tests::write_zip(&archive, &[("bin/tool.exe", b"MZ"), ("readme.txt", b"r")]);
    let bin = archive.join("bin");
    let mut datasets = HashMap::new();
    for directory in [&archive, &bin] {
        datasets.insert(
            directory.to_string_lossy().into_owned(),
            fs::read_directory_snapshot(directory, false, false).rows,
        );
    }
    let expanded = HashSet::from([bin.clone()]);
    let rows = crate::panel_controller::flattened_tree_rows(
        &archive,
        &datasets,
        &expanded,
        crate::TreeRowsOptions {
            sort_key: SortKey::Name,
            sort_ascending: true,
            folder_order: crate::FolderOrder::FoldersFirst,
            recent_items: &[],
            recents: &[],
        },
    );
    let paths: Vec<_> = rows
        .iter()
        .map(|(path, _, depth)| (path.clone(), *depth))
        .collect();
    assert_eq!(
        paths,
        vec![
            (bin.clone(), 0),
            (bin.join("tool.exe"), 1),
            (archive.join("readme.txt"), 0),
        ]
    );
}

#[test]
fn cloud_status_column_is_visible_and_narrow_by_default() {
    let columns = crate::details_columns::normalize_details_column_order(None);
    assert_eq!(columns.iter().position(|column| column == "name"), Some(0));
    assert_eq!(
        columns.iter().position(|column| column == "status"),
        Some(1)
    );
    assert!(!crate::details_columns::normalize_hidden_details_columns(None).contains("status"));
    assert_eq!(
        crate::details_columns::default_details_column_width("status"),
        48.0
    );
}

#[gpui_kit::test]
fn tree_filters_and_virtual_root_actions_use_the_visible_listing(cx: &mut TestAppContext) {
    let _config = isolated_config("tree-filter-root");
    let root = fixture_dir("tree-filter-root");
    let rows = fs::RealBackend::new().read_dir(&root, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&root, rows)));
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &root, cx);
            let panel = this.panels.get_mut(&PanelId::from(0)).unwrap();
            panel.view_options.view = ViewMode::Tree;
            panel.listing.file_query = "a.txt".into();
            assert_eq!(this.panel_tree_rows(PanelId::from(0)).len(), 1);
            this.panels
                .get_mut(&PanelId::from(0))
                .unwrap()
                .listing
                .show_files = false;
            assert!(this.panel_tree_rows(PanelId::from(0)).is_empty());
            let mut drive = fs::RealBackend::new()
                .read_dir(&root, crate::fs::ListingOptions::default())
                .into_iter()
                .find(|entry| entry.is_folder)
                .unwrap();
            drive.path = Some(root.to_path_buf());
            this.panel_navigate(PanelId::from(0), "This PC", cx);
            this.datasets.insert("This PC".into(), vec![drive]);
            for mode in [ViewMode::Tree, ViewMode::Columns] {
                let panel = this.panels.get_mut(&PanelId::from(0)).unwrap();
                panel.view_options.view = mode;
                panel.listing.file_query.clear();
                panel.listing.show_files = true;
                panel.listing.show_folders = true;
                panel.selection.clear();
                this.panel_move_selection(PanelId::from(0), 1, gpui_kit::Modifiers::default(), cx);
                assert_eq!(
                    this.panel_selected_rows(PanelId::from(0)),
                    vec![(root.to_path_buf(), true)]
                );
            }
            assert!(this.panel_directory(PanelId::from(0)).is_none());
            this.run_action("file.new-file", window, cx);
            assert!(
                !this.overlays.is(Overlay::NamePrompt),
                "This PC must not create a file on the default disk"
            );
        });
    })
    .unwrap();
    let _ = std::fs::remove_dir_all(root);
}

#[gpui_kit::test]
fn empty_filter_recovery_restores_visibility_and_focus(cx: &mut TestAppContext) {
    let _config = isolated_config("empty-filter");
    let root = fixture_dir("empty-filter");
    let rows = fs::RealBackend::new().read_dir(&root, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&root, rows)));
    cx.update_window(window, |_, _, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &root, cx);
            let panel = this.panels.get_mut(&PanelId::from(0)).unwrap();
            panel.listing.file_query = "unmatched".into();
            panel.listing.show_files = false;
            panel.listing.show_folders = false;
            cx.notify();
        });
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.click("p0-clear-filters", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        let app = view.read(cx);
        assert!(app.panels[&PanelId::from(0)].has_visible_entries(&app.datasets));
        assert!(app.panels[&PanelId::from(0)].listing.file_query.is_empty());
        assert!(app.chrome.focus_handle.is_focused(window));
        assert_eq!(
            app.panels[&PanelId::from(0)].current_path.as_ref(),
            Some(&root.to_path_buf())
        );
    })
    .unwrap();
    let _ = std::fs::remove_dir_all(root);
}

#[gpui_kit::test]
fn inspector_uses_explicit_nested_row_paths(cx: &mut TestAppContext) {
    let _config = isolated_config("nested-inspector");
    let root = fixture_dir("nested-inspector");
    std::fs::write(root.join("sub/a.txt"), "nested contents").unwrap();
    let mut rows =
        fs::RealBackend::new().read_dir(&root.join("sub"), crate::fs::ListingOptions::default());
    rows[0].path = Some(root.join("sub/a.txt"));
    let (window, view) =
        tab_test_window(cx, Box::new(fs::MockBackend::seeded(&root, rows.clone())));
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &root, cx);
            this.datasets
                .insert(root.to_string_lossy().into_owned(), rows);
            this.panels.get_mut(&PanelId::from(0)).unwrap().preview = Some(0);
            this.preview_pane_el(
                PanelId::from(0),
                320.0,
                None,
                crate::preview::ImageTarget::from_bounds(320.0, 400.0, 1.0),
                window,
                cx,
            );
            assert!(
                this.previews.worker.pending_keys().any(|key| {
                    key.source == crate::preview::PreviewSource::Filesystem(root.join("sub/a.txt"))
                }),
                "Inspector must request the nested file, not the same-named root file"
            );
            assert!(!this.previews.worker.pending_keys().any(|key| {
                key.source == crate::preview::PreviewSource::Filesystem(root.join("a.txt"))
            }));
        });
    })
    .unwrap();
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn external_refresh_keeps_selection_by_path_after_new_row_shifts_indices() {
    let directory = fixture_dir("external-refresh");
    std::fs::write(directory.join("File9.txt"), "selected").unwrap();
    std::fs::write(directory.join("File20.txt"), "other").unwrap();
    let before_stamp = directory_stamp(&directory);
    let before = fs::read_directory_snapshot(&directory, true, true).rows;
    let selected = before
        .iter()
        .find(|entry| entry.view.name.as_ref() == "File9.txt")
        .unwrap()
        .clone();
    std::fs::write(directory.join("AExternallyAdded.txt"), "external").unwrap();
    let after_stamp = directory_stamp(&directory);
    let after = fs::read_directory_snapshot(&directory, true, true).rows;
    let old_index = before
        .iter()
        .position(|entry| entry.view.name == selected.view.name)
        .unwrap();
    let inserted_index = after
        .iter()
        .position(|entry| entry.view.name.as_ref() == "AExternallyAdded.txt")
        .unwrap();
    let selected_after_index = after
        .iter()
        .position(|entry| entry.view.name == selected.view.name)
        .unwrap();
    let current_rows = after.iter().cloned().enumerate().collect::<Vec<_>>();
    let snapshot = crate::listing_refresh::ExternalSelectionSnapshot {
        directory: Some(directory.to_path_buf()),
        previous_rows: before.clone(),
        selected_rows: vec![selected],
        preview: None,
        expanded_rows: HashMap::new(),
        tree_selected: Vec::new(),
        tree_anchor: None,
        tree_anchor_changed: false,
    };
    let restored = crate::listing_refresh::Reconciliation::new(&HashMap::new())
        .restore_active_panel(&snapshot, &current_rows, &HashMap::new(), Vec::new(), None);
    let restored_index = restored.selected_indices[0];
    assert_ne!(before_stamp, after_stamp);
    assert!(inserted_index < selected_after_index);
    assert_ne!(old_index, selected_after_index);
    assert_eq!(restored_index, selected_after_index);
    assert_eq!(after[restored_index].view.name.as_ref(), "File9.txt");
    let _ = std::fs::remove_dir_all(directory);
}

#[gpui_kit::test]
fn image_minimap_trackers_use_their_parent_layout_bounds(cx: &mut TestAppContext) {
    let geometry = Rc::new(RefCell::new(HashMap::from([(
        PanelId::from(0),
        ImageMinimapBounds {
            image_size: (2_048.0, 1_024.0),
            ..ImageMinimapBounds::default()
        },
    )])));
    cx.update(init);
    cx.update(|cx| Theme::change(ThemeMode::Light, None, cx));
    let geometry_for_view = geometry.clone();
    let window = cx.update(|cx| {
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    point(px(0.0), px(0.0)),
                    size(px(400.0), px(300.0)),
                ))),
                ..Default::default()
            },
            |_, cx| {
                cx.new(|_| MinimapLayoutProbe {
                    geometry: geometry_for_view,
                    scroll: ScrollHandle::new(),
                })
            },
        )
        .unwrap()
        .into()
    });

    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let viewport = window.find("image-viewport").bounds();
        let map_content = window.find("map-content").bounds();
        let observed = geometry.borrow();
        assert_eq!(
            observed
                .get(&PanelId::from(0))
                .and_then(|bounds| bounds.viewport),
            Some((
                f32::from(viewport.origin.x),
                f32::from(viewport.origin.y),
                f32::from(viewport.size.width),
                f32::from(viewport.size.height),
            )),
            "viewport tracker must cover the whole image viewport"
        );
        assert_eq!(
            observed
                .get(&PanelId::from(0))
                .and_then(|bounds| bounds.map),
            Some((
                f32::from(map_content.origin.x),
                f32::from(map_content.origin.y),
                f32::from(map_content.size.width),
                f32::from(map_content.size.height),
            )),
            "minimap overlay canvas must stay aligned with its image"
        );
    })
    .unwrap();
}

#[test]
fn minimap_mapping_preserves_aspect_and_reaches_large_image_edges() {
    let landscape = minimap_image_rect((0.0, 0.0, 86.0, 62.0), (16_000.0, 8_000.0));
    assert_eq!(landscape, (0.0, 9.5, 86.0, 43.0));
    let portrait = minimap_image_rect((0.0, 0.0, 86.0, 62.0), (1_024.0, 4_096.0));
    assert_eq!(portrait, (35.25, 0.0, 15.5, 62.0));

    let marker = minimap_marker(
        landscape,
        (220.0, 700.0),
        (15_780.0, 7_300.0),
        (-15_780.0, -7_300.0),
    );
    assert_eq!(marker.0 + marker.2, landscape.0 + landscape.2);
    assert_eq!(marker.1 + marker.3, landscape.1 + landscape.3);
    assert!(marker.2 >= landscape.2 * 0.04);
    assert!(marker.3 >= landscape.3 * 0.04);
}

#[test]
fn minimap_navigation_uses_observed_bounds_and_actual_viewport_size() {
    let viewport = (44.0, 97.0, 220.0, 700.0);
    let map = (501.0, 211.0, 86.0, 62.0);
    let image_size = (16_000.0, 8_000.0);
    let max_scroll = (15_780.0, 7_300.0);
    let image = minimap_image_rect(map, image_size);

    assert_eq!(
        image_scroll_offset_from_minimap(viewport, map, image_size, max_scroll, (image.0, image.1),),
        (0.0, 0.0)
    );
    assert_eq!(
        image_scroll_offset_from_minimap(
            viewport,
            map,
            image_size,
            max_scroll,
            (image.0 + image.2, image.1 + image.3),
        ),
        max_scroll
    );
    let center = image_scroll_offset_from_minimap(
        viewport,
        map,
        image_size,
        max_scroll,
        (image.0 + image.2 * 0.5, image.1 + image.3 * 0.5),
    );
    assert_eq!(center, (7_890.0, 3_650.0));
}

#[gpui_kit::test]
fn profile_paths_collapse_in_production_breadcrumbs(cx: &mut TestAppContext) {
    let _config = isolated_config("profile-crumbs-production");
    let Some(home) = crate::panels::profile_home() else {
        return;
    };
    let desktop = home.join("Desktop");
    let rows = fs::RealBackend::new().read_dir(&desktop, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&desktop, rows)));
    cx.update_window(window, |_, _, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &desktop, cx)
        });
        let crumbs = view.read(cx).panels[&PanelId::from(0)].crumbs();
        assert_eq!(crumbs.len(), 2, "unexpected crumbs: {crumbs:?}");
        assert_eq!(crumbs[0], home.to_string_lossy());
        assert_eq!(crumbs[1], desktop.to_string_lossy());
    })
    .unwrap();
}

#[cfg(windows)]
#[test]
fn git_diff_selection_matches_windows_path_case_and_prefix_variants() {
    assert!(git_diff_paths_match(
        Path::new(r"C:\Users\Person\Project\src\main.rs"),
        Path::new(r"\\?\c:\users\person\project\src\main.rs"),
    ));
}

#[gpui_kit::test]
fn breadcrumb_popups_select_retained_child_and_keep_filter_escape_local(cx: &mut TestAppContext) {
    let _config = isolated_config("breadcrumb-popup-parity");
    let dir = fixture_dir("breadcrumb-popup-parity");
    let child = dir.join("Z retained");
    std::fs::create_dir_all(&child).unwrap();
    std::fs::create_dir_all(dir.join("A first")).unwrap();
    let mut rows = fs::RealBackend::new().read_dir(&dir, crate::fs::ListingOptions::default());
    let template = rows.iter().find(|row| row.is_folder).unwrap().clone();
    rows.extend((0..250).map(|index| {
        let mut row = template.clone();
        let name = format!("Folder {index:03}");
        row.path = Some(dir.join(&name));
        row.view.name = name.into();
        row
    }));
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&dir, rows)));
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &child, cx);
            this.navigate_breadcrumb(PanelId::from(0), &dir.to_string_lossy(), cx);
        });
        window.render_frame(cx);
        view.update(cx, |this, cx| {
            this.show_breadcrumb_menu(
                PanelId::from(0),
                dir.to_string_lossy().into_owned(),
                true,
                (1100.0, 740.0),
                window,
                cx,
            )
        });
        window.render_frame(cx);
        let popup = window.find("context-menu-popup").bounds();
        let selected = view.read(cx).context_menus.sel;
        let selected_bounds = window.find(format!("ctx-action-{selected}")).bounds();
        assert!(selected_bounds.top() >= popup.top() && selected_bounds.bottom() <= popup.bottom());
        view.update(cx, |this, cx| {
            let entries = this.filtered_context_menu_entries();
            assert_eq!(entries[this.context_menus.sel].label, "Z retained");
            assert_eq!(entries[this.context_menus.sel].shortcut, "←");
            this.context.set_text("Z retained".into());
            this.context_menu_filter_changed();
            this.context_menus.sel = 0;
            this.breadcrumb_menu_key("escape", window, cx);
            assert!(this.overlays.is(Overlay::ContextMenu));
            assert!(this.context.text().is_empty());
        });
        window.render_frame(cx);
        view.update(cx, |this, cx| {
            assert_eq!(
                this.filtered_context_menu_entries()[this.context_menus.sel].label,
                "Z retained"
            );
            this.breadcrumb_menu_key("escape", window, cx);
            assert!(!this.overlays.is(Overlay::ContextMenu));
            assert!(this.chrome.focus_handle.is_focused(window));
            this.layout_cache
                .measures(PanelId::from(0))
                .breadcrumb_bounds
                .borrow_mut()
                .clear();
            this.show_breadcrumb_menu(
                PanelId::from(0),
                dir.to_string_lossy().into_owned(),
                false,
                (1100.0, 740.0),
                window,
                cx,
            );
        });
        window.render_frame(cx);
        let popup = window.find("context-menu-popup").bounds();
        let first = window.find("ctx-action-0").bounds();
        assert!(
            first.top() - popup.top() < px(12.0),
            "action menu must not have a search header"
        );
        assert!(popup.bottom() <= px(800.0));
        assert!(
            popup.size.height >= px(250.0),
            "action menu should flip above its anchor rather than shrink to one row"
        );
        view.update(cx, |this, cx| {
            this.breadcrumb_menu_key("end", window, cx);
            assert_eq!(
                this.filtered_context_menu_entries()[this.context_menus.sel].label,
                "Path Breadcrumbs"
            );
            this.breadcrumb_menu_key("home", window, cx);
            assert_eq!(this.context_menus.sel, 0);
            this.close_overlays();
        });
    })
    .unwrap();
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui_kit::test]
fn breadcrumb_actions_use_clicked_path_for_clipboard_editor_tabs_and_splits(
    cx: &mut TestAppContext,
) {
    let _config = isolated_config("breadcrumb-actions");
    let dir = fixture_dir("breadcrumb-actions");
    let child = dir.join("Child");
    std::fs::create_dir_all(&child).unwrap();
    let rows = fs::RealBackend::new().read_dir(&dir, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&dir, rows)));
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &child, cx);
            for label in [
                "Copy Path",
                "Edit Path",
                "Open In New Tab",
                "Open In Right Split",
                "Open In Bottom Split",
            ] {
                this.show_breadcrumb_menu(
                    PanelId::from(0),
                    dir.to_string_lossy().into_owned(),
                    false,
                    (300.0, 80.0),
                    window,
                    cx,
                );
                let index = this
                    .filtered_context_menu_entries()
                    .iter()
                    .position(|entry| entry.label == label)
                    .unwrap();
                this.run_context_menu_item(index, window, cx);
                match label {
                    "Copy Path" => assert_eq!(
                        cx.read_from_clipboard()
                            .and_then(|item| item.text())
                            .unwrap(),
                        dir.to_string_lossy()
                    ),
                    "Edit Path" => {
                        assert_eq!(Path::new(&this.goto_state.query.text()), dir.path());
                        assert!(this
                            .goto_state
                            .query
                            .input
                            .read(cx)
                            .focus_handle(cx)
                            .is_focused(window));
                        this.close_overlays();
                    }
                    "Open In New Tab" => {
                        assert_eq!(this.panels[&PanelId::from(0)].tabs.len(), 2);
                        assert_eq!(
                            this.panels[&PanelId::from(0)].current,
                            dir.to_string_lossy()
                        );
                        assert_eq!(
                            this.panels[&PanelId::from(0)].tabs[0],
                            child.to_string_lossy()
                        );
                        this.panel_activate_tab(PanelId::from(0), 0, window, cx);
                    }
                    _ => {
                        assert_ne!(this.active, PanelId::from(0));
                        assert_eq!(this.panels[&this.active].current, dir.to_string_lossy());
                        assert_eq!(
                            this.panels[&PanelId::from(0)].current,
                            child.to_string_lossy()
                        );
                    }
                }
            }
            assert_eq!(this.panels.len(), 3);
        });
    })
    .unwrap();
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui_kit::test]
fn long_breadcrumb_labels_shrink_without_hiding_ancestors(cx: &mut TestAppContext) {
    let _config = isolated_config("breadcrumb-overflow");
    let dir = fixture_dir("breadcrumb-overflow");
    let parent = dir.join("Long ancestor ".to_string() + &"a".repeat(75));
    let child = parent.join("Current folder ".to_string() + &"b".repeat(65));
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&dir, Vec::new())));
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &child, cx)
        });
        window.render_frame(cx);
        let count = view.read(cx).panels[&PanelId::from(0)].crumbs().len();
        for index in 0..count {
            let bounds = window.find(format!("p0-crumb-{index}")).bounds();
            assert!(bounds.size.width > px(0.0));
            assert!(
                bounds.right() < px(1150.0),
                "all ancestors must fit before toolbar controls: {bounds:?}"
            );
        }
        let parent_index = count - 2;
        window.click(format!("p0-crumb-{parent_index}"), cx);
        assert_eq!(
            view.read(cx).panels[&PanelId::from(0)].current,
            parent.to_string_lossy()
        );
    })
    .unwrap();
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui_kit::test]
fn breadcrumb_navigation_retains_branch_and_opens_separate_menus(cx: &mut TestAppContext) {
    let _config = isolated_config("breadcrumb-parity");
    let dir = fixture_dir("breadcrumb-parity");
    let child = dir.join("Visited");
    std::fs::create_dir_all(&child).unwrap();
    for index in 0..100 {
        std::fs::create_dir_all(dir.join(format!("Folder {index:03}"))).unwrap();
    }
    std::fs::write(dir.join("example.txt"), "fixture").unwrap();
    let rows = fs::RealBackend::new().read_dir(&dir, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&dir, rows)));
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &child, cx);
        });
        window.render_frame(cx);
        let parent_index = view.read(cx).panels[&PanelId::from(0)].crumbs().len() - 2;
        window.click(format!("p0-crumb-{parent_index}"), cx);
        view.update(cx, |this, _| {
            let parent = dir.to_string_lossy().into_owned();
            let panel = &this.panels[&PanelId::from(0)];
            assert_eq!(
                panel.visited_crumbs().last().unwrap(),
                &child.to_string_lossy()
            );
            assert_eq!(panel.crumbs().last().unwrap(), &parent);
            let selected = this.panel_selected_indices(PanelId::from(0));
            assert_eq!(selected.len(), 1);
            assert_eq!(panel.selection.native_paths(), vec![child.clone()]);
            assert_eq!(
                this.panel_entries(PanelId::from(0))[selected[0]]
                    .view
                    .name
                    .as_ref(),
                "Visited"
            );
        });
        window.render_frame(cx);
    })
    .unwrap();
    cx.update_window(window, |_, window, cx| {
        // Manual test rendering does not dispatch platform frame callbacks.
        // Run the queued reveal after layout, as the native frame does.
        view.update(cx, |this, _| this.reveal_panel_selection(PanelId::from(0)));
        window.render_frame(cx);
        assert!(
            view.read(cx)
                .tab_scroll(PanelId::from(0), "details")
                .offset()
                .y
                < px(-1_000.0)
        );
        let index = view.read(cx).panels[&PanelId::from(0)].crumbs().len() - 1;
        window.click(format!("p0-crumb-dropdown-{index}"), cx);
        window.render_frame(cx);
        assert!(view.read(cx).overlays.is(Overlay::ContextMenu));
        view.update(cx, |this, cx| {
            let labels = this
                .filtered_context_menu_entries()
                .iter()
                .map(|e| e.label.clone())
                .collect::<Vec<_>>();
            assert!(labels.contains(&"Visited".into()));
            assert!(labels.contains(&"example.txt".into()));
            assert!(!labels.contains(&"Open".into()));
            this.context.set_text("Visited".into());
            assert_eq!(this.filtered_context_menu_entries().len(), 1);
            this.run_context_menu_item(0, window, cx);
            assert_eq!(
                this.panels[&PanelId::from(0)].current,
                child.to_string_lossy()
            );
            this.show_breadcrumb_menu(
                PanelId::from(0),
                dir.to_string_lossy().into_owned(),
                false,
                (300.0, 80.0),
                window,
                cx,
            );
            assert!(this
                .filtered_context_menu_entries()
                .iter()
                .any(|e| e.label == "Copy Path"));
            let toggle = this
                .filtered_context_menu_entries()
                .iter()
                .position(|e| e.label.contains("Path Breadcrumbs"))
                .unwrap();
            this.run_context_menu_item(toggle, window, cx);
            assert!(!this.settings.show_path_breadcrumbs);
            this.panel_navigate(PanelId::from(0), &dir.to_string_lossy(), cx);
        });
        window.render_frame(cx);
        window.click(format!("p0-crumb-{index}"), cx);
        assert_eq!(
            view.read(cx).panels[&PanelId::from(0)].current,
            dir.to_string_lossy()
        );
        view.update(cx, |this, cx| {
            this.run_action("navigation.folder-dropdown", window, cx)
        });
        window.render_frame(cx);
        assert!(view.read(cx).overlays.is(Overlay::ContextMenu));
        let anchor = view
            .read(cx)
            .layout_cache
            .measures(PanelId::from(0))
            .breadcrumb_dropdown_anchor
            .get();
        assert!(anchor.0 > 0.0 && anchor.1 > 0.0);
        view.update(cx, |this, _| this.close_overlays());
    })
    .unwrap();
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui_kit::test]
fn this_pc_breadcrumb_does_not_retain_a_portable_device_branch(cx: &mut TestAppContext) {
    let _config = isolated_config("this-pc-portable-breadcrumb");
    let (window, view) = tab_test_window(cx, Box::new(fs::RealBackend::new()));
    let storage =
        crate::portable_devices::PortableItemRef::device_root("test-pixel-device", "Pixel 9a")
            .child("storage:primary", "Internal shared storage");

    cx.update_window(window, |_, _, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate(PanelId::from(0), &storage.key(), cx);
            this.panel_navigate(PanelId::from(0), "This PC", cx);

            let panel = &this.panels[&PanelId::from(0)];
            assert_eq!(panel.current, "This PC");
            assert_eq!(panel.crumbs(), vec!["This PC"]);
            assert_eq!(panel.visited_crumbs(), vec!["This PC"]);
            assert!(panel.current_path.is_none());
        });
    })
    .unwrap();
}

#[gpui_kit::test]
fn breadcrumb_hold_opens_floating_selector_without_navigating_on_release(cx: &mut TestAppContext) {
    let _config = isolated_config("breadcrumb-hold");
    let dir = fixture_dir("breadcrumb-hold");
    let child = dir.join("Child");
    std::fs::create_dir_all(&child).unwrap();
    let rows = fs::RealBackend::new().read_dir(&dir, crate::fs::ListingOptions::default());
    let (handle, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&dir, rows)));
    let position = cx
        .update_window(handle, |_, window, cx| {
            window.activate_window();
            window.resize(size(px(1800.0), px(800.0)));
            window.bounds_changed(cx);
            view.update(cx, |this, cx| {
                this.panel_navigate_path(PanelId::from(0), &child, cx)
            });
            window.render_frame(cx);
            let index = view.read(cx).panels[&PanelId::from(0)].crumbs().len() - 2;
            let position = window.find(format!("p0-crumb-{index}")).bounds().center();
            window.dispatch_event(
                gpui_kit::PlatformInput::MouseDown(MouseDownEvent {
                    button: MouseButton::Left,
                    position,
                    modifiers: Default::default(),
                    click_count: 1,
                    first_mouse: false,
                }),
                cx,
            );
            position
        })
        .unwrap();
    cx.run_until_parked();
    cx.background_executor
        .advance_clock(crate::BREADCRUMB_HOLD_DELAY - std::time::Duration::from_millis(1));
    cx.run_until_parked();
    cx.update(|cx| assert!(!view.read(cx).overlays.is(Overlay::GoTo)));
    cx.background_executor
        .advance_clock(std::time::Duration::from_millis(2));
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        view.update(cx, |this, _| {
            assert!(
                this.overlays.is(Overlay::GoTo),
                "holding a label opens its editable selector"
            );
            assert_eq!(
                this.panels[&PanelId::from(0)].current_path.as_deref(),
                Some(child.as_path())
            );
            assert_eq!(Path::new(&this.goto_state.query.text()), dir.path());
            assert!(this
                .goto_completions()
                .contains(&child.to_string_lossy().into_owned()));
        });
        let popup = window.find("goto-popup").bounds();
        let bar = window.find("p0-breadcrumb-scroll").bounds();
        assert!(popup.top() > bar.bottom() && popup.top() < bar.bottom() + px(24.0));
        assert!(popup.bottom() < px(800.0));
        // The address is edited in place: the input covers the path area
        // and the suggestions line up under the address field.
        let address = window.find("p0-address").bounds();
        assert_eq!(popup.left(), address.left());
        assert_eq!(popup.size.width, address.size.width.max(px(360.0)));
        let field = window.find("goto-inline-field").bounds();
        assert_eq!(field.left(), bar.left());
        assert_eq!(field.top(), address.top());
        assert_eq!(field.right(), address.right());
        window.dispatch_event(
            gpui_kit::PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position,
                modifiers: Default::default(),
                click_count: 1,
            }),
            cx,
        );
        assert!(
            view.read(cx).overlays.is(Overlay::GoTo),
            "releasing a held label must keep the popup open"
        );
        assert_eq!(
            view.read(cx).panels[&PanelId::from(0)]
                .current_path
                .as_deref(),
            Some(child.as_path())
        );
        window.press("escape", cx);
        assert!(view.read(cx).overlays.is(Overlay::GoTo));
        assert!(view.read(cx).goto_state.query.text().is_empty());
        window.press("escape", cx);
        assert!(!view.read(cx).overlays.is(Overlay::GoTo));
        window.render_frame(cx);
        let index = view.read(cx).panels[&PanelId::from(0)].crumbs().len() - 2;
        window.click(format!("p0-crumb-{index}"), cx);
        assert_eq!(
            view.read(cx).panels[&PanelId::from(0)]
                .current_path
                .as_deref(),
            Some(dir.path())
        );
        assert!(!view.read(cx).overlays.is(Overlay::GoTo));
        window.render_frame(cx);
        window.click("p0-breadcrumb-edit", cx);
        assert!(view.read(cx).overlays.is(Overlay::GoTo));
        assert_eq!(
            Path::new(&view.read(cx).goto_state.query.text()),
            dir.path()
        );
        window.render_frame(cx);
        window.click_at("goto-dismiss", point(px(4.0), px(700.0)), cx);
        assert!(!view.read(cx).overlays.is(Overlay::GoTo));
    })
    .unwrap();
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui_kit::test]
fn filter_retention_footer_visibility_and_inspector_layout(cx: &mut TestAppContext) {
    let _config = isolated_config("tooltip-parity-controls");
    let dir = fixture_dir("tooltip-parity-controls");
    let rows = fs::RealBackend::new().read_dir(&dir, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&dir, rows)));
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &dir, cx);
            let panel = this.panels.get_mut(&PanelId::from(0)).unwrap();
            panel.listing.file_query = "not-a-match".into();
            panel.listing.filter_pinned = false;
            this.panel_navigate_path(PanelId::from(0), &dir, cx);
        });
        window.render_frame(cx);
        assert!(view.read(cx).panels[&PanelId::from(0)]
            .listing
            .file_query
            .is_empty());
        assert!(view.read(cx).panels[&PanelId::from(0)]
            .listing
            .file_filter
            .read(cx)
            .value()
            .is_empty());
        view.update(cx, |this, cx| {
            let panel = this.panels.get_mut(&PanelId::from(0)).unwrap();
            panel.listing.file_query = "keep-me".into();
            panel.listing.filter_pinned = true;
            this.panel_navigate_path(PanelId::from(0), &dir, cx);
        });
        window.render_frame(cx);
        assert_eq!(
            view.read(cx).panels[&PanelId::from(0)].listing.file_query,
            "keep-me"
        );
        view.update(cx, |this, cx| {
            let panel = this.panels.get_mut(&PanelId::from(0)).unwrap();
            panel.listing.file_query.clear();
            panel.listing.filter_reset_pending = true;
            cx.notify();
        });
        window.render_frame(cx);
        window.click("p0-folder-count", cx);
        assert!(!view.read(cx).panels[&PanelId::from(0)].listing.show_folders);
        assert!(view.read(cx).panels[&PanelId::from(0)].listing.show_files);
        window.render_frame(cx);
        window.click("p0-file-count", cx);
        assert!(!view.read(cx).panels[&PanelId::from(0)].listing.show_files);
        view.update(cx, |this, cx| {
            this.panel_set_visibility(PanelId::from(0), Some(true), Some(true), cx);
            this.set_panel_selection(PanelId::from(0), &[0], None);
            this.panel_toggle_preview(PanelId::from(0), cx);
            this.panel_zoom(PanelId::from(0), 20, cx);
            this.panels
                .get_mut(&PanelId::from(0))
                .unwrap()
                .listing
                .include_subfolders = true;
            let snapshot = this.capture_tab_snapshot(PanelId::from(0), 0).unwrap();
            assert_eq!(snapshot.content_zoom, Some(20));
            assert_eq!(snapshot.include_subfolders, Some(true));
            assert_eq!(snapshot.filter_pinned, Some(true));
            this.panels
                .get_mut(&PanelId::from(0))
                .unwrap()
                .listing
                .include_subfolders = false;
        });
        window.render_frame(cx);
        window.click("p0-inspector-layout-bottom", cx);
        assert_eq!(
            view.read(cx).panels[&PanelId::from(0)].inspector_layout,
            "bottom"
        );
        window.render_frame(cx);
        window.click("p0-inspector-layout-right", cx);
        assert_eq!(
            view.read(cx).panels[&PanelId::from(0)].inspector_layout,
            "right"
        );
    })
    .unwrap();
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui_kit::test]
fn focused_listing_filter_allows_keyboard_selection(cx: &mut TestAppContext) {
    let _config = isolated_config("filter-keyboard-selection");
    let dir = fixture_dir("filter-keyboard-selection");
    std::fs::create_dir_all(dir.join("match-folder")).unwrap();
    std::fs::write(dir.join("match-a.txt"), "a").unwrap();
    std::fs::write(dir.join("match-b.txt"), "b").unwrap();
    let rows = fs::RealBackend::new().read_dir(&dir, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&dir, rows)));
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &dir, cx);
            this.panels
                .get_mut(&PanelId::from(0))
                .unwrap()
                .selection
                .clear();
            let input = this.panels[&PanelId::from(0)].listing.file_filter.clone();
            window.focus(&input.read(cx).focus_handle(cx), cx);
        });
        window.input("match", cx);
    })
    .unwrap();
    cx.update_window(window, |_, window, cx| {
        let visible: Vec<usize> = view
            .read(cx)
            .panel_visible(PanelId::from(0))
            .iter()
            .map(|(i, _)| *i)
            .collect();
        assert_eq!(visible.len(), 3);
        window.press("down", cx);
        assert_eq!(
            view.read(cx).panel_selected_indices(PanelId::from(0)),
            vec![visible[0]]
        );
        window.press("shift-down", cx);
        assert_eq!(
            view.read(cx).panel_selected_indices(PanelId::from(0)),
            visible[..2]
        );
        window.press("shift-down", cx);
        assert_eq!(
            view.read(cx).panel_selected_indices(PanelId::from(0)),
            visible
        );
        window.press("shift-up", cx);
        assert_eq!(
            view.read(cx).panel_selected_indices(PanelId::from(0)),
            visible[..2]
        );
        assert_eq!(
            view.read(cx).panels[&PanelId::from(0)].listing.file_query,
            "match"
        );
        // Stepping into the results handed the keyboard to the listing, so
        // Space acts on files instead of adding to the query...
        assert!(view.read(cx).chrome.focus_handle.is_focused(window));
        window.press("space", cx);
        assert_eq!(
            view.read(cx).panels[&PanelId::from(0)].listing.file_query,
            "match"
        );
        // ...while letters still extend the query.
        window.input("-a", cx);
        assert_eq!(
            view.read(cx).panels[&PanelId::from(0)].listing.file_query,
            "match-a"
        );
    })
    .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui_kit::test]
fn tree_keyboard_moves_through_only_expanded_visible_rows(cx: &mut TestAppContext) {
    let _config = isolated_config("tree-keyboard");
    let dir = fixture_dir("tree-keyboard");
    let sub = dir.join("sub");
    let rows = fs::RealBackend::new().read_dir(&dir, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&dir, rows)));
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &dir, cx);
            let sub_entry = sort_entry("sub", true, None, None);
            let root_key = dir.to_string_lossy().into_owned();
            let sub_key = sub.to_string_lossy().into_owned();
            this.datasets.insert(
                root_key,
                vec![sub_entry, sort_entry("z.txt", false, None, None)],
            );
            this.datasets
                .insert(sub_key, vec![sort_entry("child.txt", false, None, None)]);
            let panel = this.panels.get_mut(&PanelId::from(0)).unwrap();
            panel.view_options.view = ViewMode::Tree;
            panel.expanded_tree_dirs.insert(sub.clone());
            panel
                .selection
                .replace_paths(vec![sub.clone()], Some(sub.clone()));

            let before: Vec<_> = this
                .panel_tree_rows(PanelId::from(0))
                .into_iter()
                .map(|(path, _, depth)| (path, depth))
                .collect();
            assert_eq!(before[0], (sub.clone(), 0));
            assert_eq!(before[1], (sub.join("child.txt"), 1));
            assert_eq!(before[2], (dir.join("z.txt"), 0));

            this.panel_move_selection(PanelId::from(0), 1, crate::Modifiers::default(), cx);
            assert_eq!(
                this.panels[&PanelId::from(0)].selection.native_paths(),
                vec![sub.join("child.txt")]
            );

            let snapshot = this.capture_tab_snapshot(PanelId::from(0), 0).unwrap();
            let panel = this.panels.get_mut(&PanelId::from(0)).unwrap();
            panel.expanded_tree_dirs.clear();
            panel.selection.clear();
            assert!(this.restore_tab_snapshot(PanelId::from(0), &snapshot, window, cx));
            assert!(this.panels[&PanelId::from(0)]
                .expanded_tree_dirs
                .contains(&sub));
            assert_eq!(
                this.panels[&PanelId::from(0)].selection.native_paths(),
                vec![sub.join("child.txt")]
            );
        });
    })
    .unwrap();
}

#[gpui_kit::test]
fn moved_tab_preserves_history_selection_filters_and_inspector(cx: &mut TestAppContext) {
    let _config = isolated_config("tab-state");
    let dir = fixture_dir("tab-state");
    let rows = fs::RealBackend::new().read_dir(&dir, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&dir, rows)));
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &dir, cx);
            let panel = this.panels.get_mut(&PanelId::from(0)).unwrap();
            panel.history.entries = vec!["This PC".into(), panel.current.clone()];
            panel.history.index = 1;
            panel.view_options.view = ViewMode::Tree;
            panel.listing.file_query = "a".into();
            panel.listing.show_filter = true;
            panel.preview_ratio = 0.42;
            panel.selection.replace_paths(vec![dir.join("a.txt")], None);
            let tab = panel.tabs.id(0).unwrap();
            this.split_tab_to_edge(
                PanelId::from(0),
                0,
                PanelId::from(0),
                TabSplitEdge::Bottom,
                window,
                cx,
            );
            let destination = &this.panels[&PanelId::from(1)];
            assert_ne!(
                destination.tabs.id(0),
                Some(tab),
                "sole-tab split must copy"
            );
            assert_eq!(destination.history.index, 1);
            assert_eq!(destination.history.entries.len(), 2);
            assert_eq!(destination.listing.file_query, "a");
            assert!(destination.view_options.view == ViewMode::Tree);
            assert_eq!(
                destination.selection.native_paths(),
                vec![dir.join("a.txt")]
            );
            assert_eq!(destination.preview_ratio, 0.42);
            let copied = destination.tabs.id(0).unwrap();
            this.apply_tab_placement(
                Some((PanelId::from(1), copied)),
                None,
                TabPlacement::Insert {
                    panel: PanelId::from(0),
                    before: None,
                },
                false,
                window,
                cx,
            )
            .unwrap();
            assert_eq!(this.panels.len(), 1);
            assert_eq!(this.panels[&PanelId::from(0)].tabs.id(1), Some(copied));
            assert_eq!(this.panels[&PanelId::from(0)].listing.file_query, "a");
        });
    })
    .unwrap();
}

#[gpui_kit::test]
fn newly_created_file_and_folder_are_queued_for_selection(cx: &mut TestAppContext) {
    let _config = isolated_config("new-item-selection");
    let parent = fixture_dir("new-item-selection");
    let rows = fs::RealBackend::new().read_dir(&parent, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&parent, rows)));
    let file = parent.join("created.txt");
    let folder = parent.join("created-folder");
    std::fs::write(&file, "created").unwrap();
    std::fs::create_dir(&folder).unwrap();
    cx.update_window(window, |_, _window, cx| {
        view.update(cx, |this, _cx| {
            this.panel_navigate_path(PanelId::from(0), &parent, _cx);
            this.select_created_path(&file);
            assert_eq!(
                this.panels[&PanelId::from(0)].pending_selection,
                Some(("created.txt".to_string(), false))
            );
            this.select_created_path(&folder);
            assert_eq!(
                this.panels[&PanelId::from(0)].pending_selection,
                Some(("created-folder".to_string(), false))
            );
        });
    })
    .unwrap();
    let _ = std::fs::remove_dir_all(parent);
}

#[gpui_kit::test]
fn left_in_an_empty_filter_goes_up_a_folder(cx: &mut TestAppContext) {
    let _config = isolated_config("filter-left-parent");
    let dir = fixture_dir("filter-left-parent");
    let child = dir.join("child");
    let grandchild = child.join("grandchild");
    std::fs::create_dir_all(&grandchild).unwrap();
    let (window, view) = tab_test_window(cx, Box::new(fs::RealBackend::new()));
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &grandchild, cx);
            let input = this.panels[&PanelId::from(0)].listing.file_filter.clone();
            window.focus(&input.read(cx).focus_handle(cx), cx);
        });
        window.render_frame(cx);
        window.press("left", cx);
        assert_eq!(
            view.read(cx).panels[&PanelId::from(0)]
                .current_path
                .as_deref(),
            Some(child.as_path())
        );
        // The box keeps focus, so Left keeps climbing.
        window.render_frame(cx);
        window.press("left", cx);
        assert_eq!(
            view.read(cx).panels[&PanelId::from(0)]
                .current_path
                .as_deref(),
            Some(dir.path())
        );
        // Once something is typed, Left edits the text instead.
        window.render_frame(cx);
        window.input("ch", cx);
        window.press("left", cx);
        assert_eq!(
            view.read(cx).panels[&PanelId::from(0)]
                .current_path
                .as_deref(),
            Some(dir.path())
        );
        assert_eq!(
            view.read(cx).panels[&PanelId::from(0)]
                .listing
                .file_filter
                .read(cx)
                .value()
                .as_ref(),
            "ch"
        );
    })
    .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

/// Baseline for P2.2 step 3: the selection survives a switch between Flat,
/// Tree and Grid views. The same entries stay selected after each switch.
#[gpui_kit::test]
fn selection_keeps_the_same_entries_across_flat_tree_and_grid(cx: &mut TestAppContext) {
    let _config = isolated_config("selection-across-views");
    let root = fixture_dir("selection-across-views");
    std::fs::write(root.join("b.txt"), "b").unwrap();
    std::fs::write(root.join("c.txt"), "c").unwrap();
    let rows = fs::RealBackend::new().read_dir(&root, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&root, rows)));
    cx.update_window(window, |_, _window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &root, cx);
            this.panel_set_view(PanelId::from(0), ViewMode::Details, cx);
            let visible: Vec<PathBuf> = this
                .panel_selected_rows(PanelId::from(0))
                .into_iter()
                .map(|(path, _)| path)
                .collect();
            assert!(visible.is_empty(), "nothing is selected on entry");

            // Flat: select the first two rows by index.
            this.panel_toggle_selection(PanelId::from(0), 0, cx);
            this.panel_toggle_selection(PanelId::from(0), 1, cx);
            let flat = this.panel_selected_rows(PanelId::from(0));
            assert_eq!(flat.len(), 2, "two rows selected in Details");

            // Grid keeps the same entries.
            this.panel_set_view(PanelId::from(0), ViewMode::Grid, cx);
            assert_eq!(
                this.panel_selected_rows(PanelId::from(0)),
                flat,
                "Grid keeps the selection"
            );

            // Tree: select one entry by path, then return to Flat.
            this.panel_set_view(PanelId::from(0), ViewMode::Tree, cx);
            assert_eq!(
                this.panel_selected_rows(PanelId::from(0)),
                flat,
                "Tree keeps the selection"
            );
            let target = root.join("c.txt");
            this.panel_select_tree_path(
                PanelId::from(0),
                &target,
                gpui_kit::Modifiers::default(),
                cx,
            );
            let tree = this.panel_selected_rows(PanelId::from(0));
            assert_eq!(tree.len(), 1, "one entry selected in Tree");
            assert_eq!(tree[0].0, target);

            this.panel_set_view(PanelId::from(0), ViewMode::Details, cx);
            assert_eq!(
                this.panel_selected_rows(PanelId::from(0)),
                tree,
                "Details keeps the Tree selection"
            );
        });
    })
    .unwrap();
    let _ = std::fs::remove_dir_all(root);
}

/// One selection serves every view. Columns shows a flat selection made in
/// Details, and a flat view drops what Tree selected inside a subfolder,
/// because that row is not in the flat listing.
#[gpui_kit::test]
fn switching_to_a_flat_view_drops_tree_rows_outside_the_folder(cx: &mut TestAppContext) {
    let _config = isolated_config("selection-prune-flat");
    let root = fixture_dir("selection-prune-flat");
    let sub = root.join("sub");
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::write(root.join("b.txt"), "b").unwrap();
    std::fs::write(sub.join("deep.txt"), "d").unwrap();
    let rows = fs::RealBackend::new().read_dir(&root, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&root, rows)));
    cx.update_window(window, |_, _window, cx| {
        view.update(cx, |this, cx| {
            let id = PanelId::from(0);
            let ctrl = gpui_kit::Modifiers {
                control: true,
                ..Default::default()
            };
            this.panel_navigate_path(id, &root, cx);
            this.panel_set_view(id, ViewMode::Details, cx);
            let b = this
                .panel_visible(id)
                .into_iter()
                .find(|(_, entry)| entry.view.name.as_ref() == "b.txt")
                .unwrap()
                .0;
            this.panel_click_row(id, b, gpui_kit::Modifiers::default(), cx);

            this.panel_set_view(id, ViewMode::Columns, cx);
            assert_eq!(
                this.panel_selected_rows(id),
                vec![(root.join("b.txt"), false)],
                "Columns shows the Details selection"
            );

            this.panel_set_view(id, ViewMode::Tree, cx);
            this.panel_select_tree_path(id, &sub.join("deep.txt"), ctrl, cx);
            assert_eq!(
                this.panels[&id].selection.native_paths(),
                vec![root.join("b.txt"), sub.join("deep.txt")],
                "Tree adds a row inside the subfolder"
            );

            this.panel_set_view(id, ViewMode::Grid, cx);
            assert_eq!(
                this.panels[&id].selection.native_paths(),
                vec![root.join("b.txt")],
                "Grid has no row for sub/deep.txt"
            );
            assert_eq!(this.panel_selected_indices(id), vec![b]);
        });
    })
    .unwrap();
    let _ = std::fs::remove_dir_all(root);
}

fn visible_passes() -> usize {
    crate::panels::VISIBLE_PASSES.with(|count| count.get())
}

#[gpui_kit::test]
fn page_down_sorts_the_listing_at_most_once(cx: &mut TestAppContext) {
    let _config = isolated_config("pagedown-passes");
    let root = fixture_dir("pagedown-passes");
    for index in 0..200 {
        std::fs::write(root.join(format!("file-{index:03}.txt")), "x").unwrap();
    }
    let rows = fs::RealBackend::new().read_dir(&root, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&root, rows)));
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &root, cx);
            this.panel_set_view(PanelId::from(0), ViewMode::Details, cx);
        });
        let focus = view.read(cx).chrome.focus_handle.clone();
        window.focus(&focus, cx);
    })
    .unwrap();
    cx.update_window(window, |_, window, cx| {
        // The key path alone: one listing sort for the move, and no second
        // sort for the reveal.
        let before = visible_passes();
        view.update(cx, |this, cx| {
            this.panel_move_selection(PanelId::from(0), 1, Default::default(), cx);
        });
        let key_path = visible_passes() - before;
        assert!(
            key_path <= 1,
            "PageDown sorted the listing {key_path} times"
        );

        // Full keypress, including the two frames `window.press` renders.
        let before = visible_passes();
        window.press("pagedown", cx);
        let press = visible_passes() - before;
        println!("PAGEDOWN_VISIBLE_PASSES key_path={key_path} press={press}");
    })
    .unwrap();
    let _ = std::fs::remove_dir_all(root);
}

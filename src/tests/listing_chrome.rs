use super::*;
use crate::panels::PanelId;
use crate::EntryView;

#[gpui_kit::test]
fn large_folder_views_virtualize_and_reveal_keyboard_selection(cx: &mut TestAppContext) {
    let _config = isolated_config("virtual-grid");
    let root = fixture_dir("virtual-grid");
    let template = fs::RealBackend::new()
        .read_dir(&root, crate::fs::ListingOptions::default())
        .into_iter()
        .find(|entry| !entry.is_folder)
        .unwrap();
    let rows = (0..10_000)
        .map(|index| FileEntry {
            view: EntryView {
                name: format!("File{index:05}.txt").into(),
                ..template.view.clone()
            },
            ..template.clone()
        })
        .collect();
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&root, rows)));
    cx.update_window(window, |_, window, cx| {
        for mode in [
            ViewMode::Grid,
            ViewMode::List,
            ViewMode::Tree,
            ViewMode::Details,
            ViewMode::Columns,
        ] {
            view.update(cx, |this, cx| {
                this.panel_navigate_path(PanelId::from(0), &root, cx);
                this.panel_set_view(PanelId::from(0), mode, cx);
                cx.notify();
            });
            window.render_frame(cx);
            window.render_frame(cx);
            let count = view.read(cx).gestures.selection_bounds.borrow().len();
            assert!(
                count > 0 && count < 200,
                "constructed {count} items for one viewport"
            );
            let focus = view.read(cx).chrome.focus_handle.clone();
            window.focus(&focus, cx);
            window.press("end", cx);
            window.render_frame(cx);
            {
                let app = view.read(cx);
                let viewport = app.list_viewport_bounds.borrow()[&PanelId::from(0)];
                let bounds = app.gestures.selection_bounds.borrow();
                let (_, item) = bounds
                    .iter()
                    .find(|((panel, index), _)| *panel == PanelId::from(0) && (*index & 0xffff_ffff) == 9_999)
                    .expect("End must construct the last item");
                assert!(
                    f32::from(item.top()) >= viewport.1 - 1.0
                        && f32::from(item.bottom()) <= viewport.1 + viewport.3 + 1.0,
                    "last row must fit inside the listing: {item:?}, {viewport:?}"
                );
            }
            assert!(
                view.read(cx)
                    .gestures
                    .selection_bounds
                    .borrow()
                    .keys()
                    .any(|(panel, index)| *panel == PanelId::from(0) && (*index & 0xffff_ffff) == 9_999),
                "End must reveal the last item"
            );
            window.press("home", cx);
            window.render_frame(cx);
            assert!(
                view.read(cx)
                    .gestures
                    .selection_bounds
                    .borrow()
                    .keys()
                    .any(|(panel, index)| *panel == PanelId::from(0) && (*index & 0xffff_ffff) == 0),
                "Home must reveal the first item"
            );
        }
    })
    .unwrap();
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn image_details_include_oriented_dimensions_and_file_identity() {
    let entry = sort_entry("portrait.jpg", false, Some(42), None);
    let rows = file_detail_rows(
        &entry,
        "JPEG image",
        Some(Path::new("C:\\pictures\\portrait.jpg")),
        Some((320, 640)),
    );
    assert!(rows
        .iter()
        .any(|(label, value)| label == "Dimensions" && value == "320 × 640"));
    assert!(rows
        .iter()
        .any(|(label, value)| label == "Type" && value == "JPEG image"));
    assert!(rows
        .iter()
        .any(|(label, value)| { label == "Location" && value.ends_with("pictures") }));
}

#[test]
fn folder_view_visibility_prefers_current_scope_and_inherits_hierarchy() {
    let mut views = std::collections::HashMap::new();
    views.insert(
        r"c:\root".to_string(),
        config::FolderViewSettings {
            scope: Some("hierarchy".into()),
            show_files: Some(true),
            ..Default::default()
        },
    );
    views.insert(
        r"c:\root\child".to_string(),
        config::FolderViewSettings {
            scope: Some("folder".into()),
            show_files: Some(false),
            ..Default::default()
        },
    );
    assert_eq!(
        inherited_folder_value(&views, Path::new(r"C:\root\child"), |view| view.show_files),
        Some(false)
    );
    assert_eq!(
        inherited_folder_value(&views, Path::new(r"C:\root\child\grandchild"), |view| {
            view.show_files
        }),
        Some(true)
    );
}

#[test]
fn folder_usage_group_uses_aggregate_usage_instead_of_entry_size() {
    let mut entry = sort_entry("folder", true, Some(10 * 1_048_576), None);
    entry.view.folder_usage = "2 GB".into();
    assert_eq!(
        group_label(&entry, GroupBy::FolderUsage).as_deref(),
        Some("1 GB and larger")
    );

    entry.view.folder_usage = "3 MB".into();
    assert_eq!(
        group_label(&entry, GroupBy::FolderUsage).as_deref(),
        Some("1 MB to 100 MB")
    );

    entry.view.folder_usage = "Partial".into();
    assert_eq!(
        group_label(&entry, GroupBy::FolderUsage).as_deref(),
        Some("Unavailable")
    );
}

#[test]
fn view_selector_choices_have_distinct_graphical_cues() {
    assert_eq!(VIEW_SELECTOR_CHOICES.len(), 9);
    let mut previews = Vec::new();
    for (key, label, _, preview) in VIEW_SELECTOR_CHOICES {
        assert!(!label.is_empty(), "{key} has no label");
        assert!(!previews.contains(&preview), "{key} reuses another preview");
        previews.push(preview);
    }
    assert_eq!(previews.len(), 9);
    let grid_keys: Vec<_> = VIEW_SELECTOR_CHOICES
        .iter()
        .filter(|(_, _, mode, _)| *mode == ViewMode::Grid)
        .map(|(key, _, _, _)| *key)
        .collect();
    assert_eq!(grid_keys, ["extra-large", "large", "medium", "small"]);
    assert_eq!(VIEW_SELECTOR_CHOICES[2].3, ViewPreviewKind::Medium);
}

#[gpui_kit::test]
fn footer_zoom_stepper_steps_clamps_and_offers_presets(cx: &mut TestAppContext) {
    let _config = isolated_config("footer-zoom-stepper");
    let dir = fixture_dir("footer-zoom-stepper");
    let rows = fs::RealBackend::new().read_dir(&dir, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&dir, rows)));
    let percent = |view: &Entity<Drift>, cx: &mut App| {
        100 + view.read(cx).panels[&PanelId::from(0)].content_zoom
    };
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &dir, cx)
        });
        window.render_frame(cx);
        assert_eq!(percent(&view, cx), 100);

        // − and + step by 10 points.
        window.click("p0-zoom-in", cx);
        window.render_frame(cx);
        assert_eq!(percent(&view, cx), 110);
        window.click("p0-zoom-out", cx);
        window.click("p0-zoom-out", cx);
        window.render_frame(cx);
        assert_eq!(percent(&view, cx), 90);

        // Ctrl-wheel over the stepper zooms; a plain wheel does not.
        let center = window.find("p0-content-zoom").bounds().center();
        for (control, expected) in [(true, 100), (false, 100)] {
            window.dispatch_event(
                gpui_kit::PlatformInput::ScrollWheel(gpui_kit::ScrollWheelEvent {
                    position: center,
                    delta: gpui_kit::ScrollDelta::Lines(point(0.0, 1.0)),
                    modifiers: gpui_kit::Modifiers {
                        control,
                        ..Default::default()
                    },
                    ..Default::default()
                }),
                cx,
            );
            window.render_frame(cx);
            assert_eq!(percent(&view, cx), expected);
        }

        // Bounds hold at both extremes, and the stepper button at a bound is inert.
        for _ in 0..40 {
            window.click("p0-zoom-in", cx);
            window.render_frame(cx);
        }
        assert_eq!(percent(&view, cx), CONTENT_ZOOM_MAX);
        for _ in 0..40 {
            window.click("p0-zoom-out", cx);
            window.render_frame(cx);
        }
        assert_eq!(percent(&view, cx), CONTENT_ZOOM_MIN);

        // The value opens the preset menu; each preset applies and closes it.
        for preset in CONTENT_ZOOM_PRESETS {
            window.click("p0-content-zoom", cx);
            window.render_frame(cx);
            assert!(view
                .read(cx)
                .overlays
                .is(Overlay::ZoomMenu(PanelId::from(0))));
            window.find("p0-zoom-popup");
            window.click(format!("p0-zoom-option-{preset}"), cx);
            window.render_frame(cx);
            assert_eq!(percent(&view, cx), preset);
            assert!(!matches!(
                view.read(cx).overlays.current(),
                Some(Overlay::ZoomMenu(_))
            ));
        }

        // Reset returns to 100% and the level is saved with the tab.
        window.click("p0-content-zoom", cx);
        window.render_frame(cx);
        window.click("p0-zoom-option-reset", cx);
        window.render_frame(cx);
        assert_eq!(percent(&view, cx), 100);
        window.click("p0-zoom-in", cx);
        window.render_frame(cx);
        let snapshot = view
            .read(cx)
            .capture_tab_snapshot(PanelId::from(0), 0)
            .unwrap();
        assert_eq!(snapshot.content_zoom, Some(10));

        // Escape closes the menu without changing the level.
        window.click("p0-content-zoom", cx);
        window.render_frame(cx);
        window.press("escape", cx);
        window.render_frame(cx);
        assert!(!matches!(
            view.read(cx).overlays.current(),
            Some(Overlay::ZoomMenu(_))
        ));
        assert_eq!(percent(&view, cx), 110);
    })
    .unwrap();
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui_kit::test]
fn column_header_clicks_sort_rows_and_reverse_direction(cx: &mut TestAppContext) {
    let _config = isolated_config("column-sorting");
    let dir = fixture_dir("column-sorting");
    let template = fs::RealBackend::new()
        .read_dir(&dir, crate::fs::ListingOptions::default())
        .into_iter()
        .find(|entry| !entry.is_folder)
        .unwrap();
    let rows = [("item2.txt", 30), ("item12.txt", 10), ("item9.txt", 20)]
        .into_iter()
        .map(|(name, bytes)| FileEntry {
            view: EntryView {
                name: name.into(),
                ..template.view.clone()
            },
            path: Some(dir.join(name)),
            size_bytes: Some(bytes),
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
            cx.notify();
        });
        window.render_frame(cx);
        window.click("p0-detail-column-name", cx);
        assert!(
            !view.read(cx).panels[&PanelId::from(0)]
                .view_options
                .sort_asc,
            "clicking the header label reverses sorting"
        );
        let names = |app: &Drift| {
            app.panel_visible(PanelId::from(0))
                .iter()
                .map(|(_, entry)| entry.view.name.to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            names(view.read(cx)),
            ["item12.txt", "item9.txt", "item2.txt"]
        );
        view.update(cx, |this, cx| {
            this.settings.highlight_recents = true;
            this.settings.sort_recents_on_top = true;
            this.settings.recent_items = vec![dir.join("item9.txt").to_string_lossy().into_owned()];
            this.settings.recents.clear();
            cx.notify();
        });
        assert_eq!(
            names(view.read(cx)),
            ["item9.txt", "item12.txt", "item2.txt"],
            "recent pinning preserves the selected sort for other rows"
        );
        view.update(cx, |this, cx| {
            let data = this.panels[&PanelId::from(0)]
                .entries(&this.datasets)
                .to_vec();
            this.datasets.insert("This PC".into(), data);
            let panel = this.panels.get_mut(&PanelId::from(0)).unwrap();
            panel.current = "This PC".into();
            panel.current_path = None;
            panel.view_options.sort_key = SortKey::Name;
            panel.view_options.sort_asc = true;
            this.settings.highlight_recents = false;
            cx.notify();
        });
        window.resize(size(px(1800.0), px(800.0)));
        window.bounds_changed(cx);
        window.render_frame(cx);
        window.click("p0-this-pc-column-size", cx);
        assert!(
            view.read(cx).panels[&PanelId::from(0)]
                .view_options
                .sort_key
                == SortKey::Size
        );
        assert_eq!(
            names(view.read(cx)),
            ["item2.txt", "item9.txt", "item12.txt"]
        );
        window.render_frame(cx);
        window.click("p0-this-pc-column-size", cx);
        assert!(
            view.read(cx).panels[&PanelId::from(0)]
                .view_options
                .sort_asc
        );
        assert_eq!(
            names(view.read(cx)),
            ["item12.txt", "item9.txt", "item2.txt"]
        );
    })
    .unwrap();
    let _ = std::fs::remove_dir_all(dir);
}

#[cfg(windows)]
#[gpui_kit::test]
fn executable_rows_request_and_cache_their_own_icon(cx: &mut TestAppContext) {
    use crate::shell_icons::PathIconKey;
    use std::time::{Duration, Instant, SystemTime};

    let _config = isolated_config("executable-icons");
    let dir = fixture_dir("executable-icons");
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&dir, Vec::new())));
    let system_root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    let notepad = PathBuf::from(system_root)
        .join("System32")
        .join("notepad.exe");
    let modified = Some(SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000));
    let key = PathIconKey {
        path: notepad.clone(),
        modified,
        size_bytes: Some(1),
    };

    cx.update_window(window, |_, _, cx| {
        view.update(cx, |this, _| {
            this.resolved_shell_icon_for("notepad.exe", false, Some(&notepad), modified, Some(1));
            assert!(
                this.shell_assets.path_icon_worker.is_pending(&key),
                "an executable row should request the icon embedded in its own file"
            );
        });
    })
    .unwrap();

    let deadline = Instant::now() + Duration::from_secs(10);
    let cached = loop {
        let cached = view.update(cx, |this, _| {
            this.poll_backend();
            this.shell_assets.path_icon_cache.get(&key)
        });
        if cached.is_some() || Instant::now() > deadline {
            break cached;
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    assert!(
        matches!(cached, Some(Some(_))),
        "notepad.exe should resolve to its own icon and be cached per file identity"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui_kit::test]
fn details_resize_only_builds_viewport_rows(cx: &mut TestAppContext) {
    let _config = isolated_config("details-resize");
    let dir = fixture_dir("details-resize");
    let template = fs::RealBackend::new()
        .read_dir(&dir, crate::fs::ListingOptions::default())
        .into_iter()
        .find(|entry| !entry.is_folder)
        .unwrap();
    let rows = (0..2_000)
        .map(|index| FileEntry {
            view: EntryView {
                name: format!("file-{index:05}.perf{index:05}").into(),
                ..template.view.clone()
            },
            path: Some(dir.join(format!("file-{index:05}.perf{index:05}"))),
            ..template.clone()
        })
        .collect();
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&dir, rows)));
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &dir, cx);
            let panel = this.panels.get_mut(&PanelId::from(0)).unwrap();
            panel.view_options.view = ViewMode::Details;
            panel.view_options.sort_key = crate::SortKey::Name;
            panel.view_options.sort_asc = true;
            panel
                .view_options
                .details_column_widths
                .insert("name".into(), 600.0);
            this.settings.show_selection_boxes = true;
            this.settings.single_click_to_open = false;
            cx.notify();
        });
        let start = std::time::Instant::now();
        for width in [1280.0, 1200.0, 1100.0] {
            window.resize(size(px(width), px(800.0)));
            window.bounds_changed(cx);
            window.render_frame(cx);
        }
        let built_rows = view.read(cx).shell_assets.icon_worker.pending_len();
        eprintln!(
            "details resize: three frames in {:?}, {built_rows} file types requested",
            start.elapsed()
        );
        assert!(
            built_rows < 100,
            "resize should request metadata for viewport rows, not all {built_rows} rows"
        );
        window.find("p0-row-0");
        assert!(window.try_find("p0-row-1999").is_none());

        let scroll = view.read(cx).tab_scroll(PanelId::from(0), "details");
        let row_height = view.read(cx).settings.row_h();
        scroll.set_offset(point(px(0.0), px(-row_height * 1_000.0)));
        window.render_frame(cx);
        assert!(
            scroll.offset().y < px(-1_000.0),
            "scroll clamped to {:?}, max {:?}",
            scroll.offset(),
            scroll.max_offset()
        );
        assert!(window.try_find("p0-row-0").is_none());
        let middle = window.find("p0-row-1000").bounds();
        assert!(middle.top() > px(0.0) && middle.bottom() < px(800.0));
        window.click("p0-row-1000", cx);
        assert_eq!(
            view.read(cx).panel_selected_indices(PanelId::from(0)),
            vec![1_000]
        );
        view.update(cx, |this, cx| {
            this.panel_clear_selection(PanelId::from(0), cx)
        });
        assert!(view
            .read(cx)
            .panel_selected_indices(PanelId::from(0))
            .is_empty());

        let before_scroll = scroll.offset();
        let before_header = window.find("p0-detail-column-name").bounds().left();
        window.scroll(
            "p0-detail-column-name",
            gpui_kit::ScrollDelta::Pixels(point(px(-80.0), px(0.0))),
            cx,
        );
        assert!(scroll.offset().x < before_scroll.x);
        assert_eq!(scroll.offset().y, before_scroll.y);
        let after_header = window.find("p0-detail-column-name").bounds().left();
        assert_eq!(
            after_header - before_header,
            scroll.offset().x - before_scroll.x
        );
        view.update(cx, |this, cx| {
            this.settings.reverse_scroll_direction = true;
            cx.notify();
        });
        let before_reverse = scroll.offset();
        window.scroll(
            "p0-detail-column-name",
            gpui_kit::ScrollDelta::Pixels(point(px(-40.0), px(0.0))),
            cx,
        );
        assert!(scroll.offset().x > before_reverse.x);
        assert_eq!(scroll.offset().y, before_reverse.y);

        // Resize while scrolled, then reach the last row without constructing
        // the intervening rows. The same handle also synchronizes the header.
        window.resize(size(px(1500.0), px(1000.0)));
        window.bounds_changed(cx);
        window.render_frame(cx);
        assert!(window.try_find("p0-row-1000").is_some());
        scroll.set_offset(point(px(0.0), -scroll.max_offset().y));
        window.render_frame(cx);
        assert!(window.try_find("p0-row-1999").is_some());
        assert!(window.try_find("p0-row-1000").is_none());
        assert!(view.read(cx).shell_assets.icon_worker.pending_len() < 150);

        view.update(cx, |this, cx| {
            this.panels
                .get_mut(&PanelId::from(0))
                .unwrap()
                .listing
                .file_query = "no matching files".into();
            cx.notify();
        });
        window.render_frame(cx);
        assert!(window.try_find("p0-row-1999").is_none());
        assert_eq!(scroll.offset().y, px(0.0));
    })
    .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui_kit::test]
fn splitting_keeps_top_panel_tabs_in_the_titlebar(cx: &mut TestAppContext) {
    let _config = isolated_config("split-tab-position");
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::default()));
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let tab = view.read(cx).panels[&PanelId::from(0)].tabs.id(0).unwrap();
        let before = view.read(cx).tab_ui.geometry.borrow().tabs[&(PanelId::from(0), tab)];
        view.update(cx, |this, cx| {
            this.split_active(PanelId::from(0), crate::SplitDir::SideBySide, window, cx);
        });
        window.render_frame(cx);
        let after = view.read(cx).tab_ui.geometry.borrow().tabs[&(PanelId::from(0), tab)];
        assert_eq!(
            before.y, after.y,
            "vertical split moved the original tab down"
        );
        assert_eq!(before.x, after.x);
        view.update(cx, |this, cx| {
            this.split_active(PanelId::from(0), crate::SplitDir::Stacked, window, cx);
        });
        window.render_frame(cx);
        let bottom = view.read(cx).active;
        let bottom_tab = view.read(cx).panels[&bottom].tabs.id(0).unwrap();
        let geometry = view.read(cx).tab_ui.geometry.borrow().clone();
        assert_eq!(geometry.tabs[&(PanelId::from(0), tab)].y, before.y);
        assert!(geometry.tabs[&(bottom, bottom_tab)].y > before.y);
        for width in [1000.0, 1500.0] {
            window.resize(size(px(width), px(800.0)));
            window.bounds_changed(cx);
            window.render_frame(cx);
            let geometry = view.read(cx).tab_ui.geometry.borrow();
            assert_eq!(geometry.tabs[&(PanelId::from(0), tab)].y, before.y);
            assert_eq!(
                geometry.strips[&PanelId::from(1)].x,
                geometry.panels[&PanelId::from(1)].x
            );
        }
    })
    .unwrap();
}

#[gpui_kit::test]
fn type_to_filter_keeps_the_listing_focused_for_navigation(cx: &mut TestAppContext) {
    let _config = isolated_config("type-to-filter-focus");
    let dir = fixture_dir("type-to-filter-focus");
    std::fs::write(dir.join("match-a.txt"), "a").unwrap();
    std::fs::write(dir.join("match-b.txt"), "b").unwrap();
    std::fs::write(dir.join("other.txt"), "c").unwrap();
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
            // A user's listing owns the keyboard until something moves focus.
            window.focus(&this.chrome.focus_handle, cx);
        });
        window.render_frame(cx);
        let unfiltered = view.read(cx).panel_visible(PanelId::from(0)).len();
        window.input("match", cx);
        // Typing filtered the listing without taking focus, so the filter
        // box stays unfocused and every listing key keeps its meaning.
        assert_eq!(
            view.read(cx).panels[&PanelId::from(0)].listing.file_query,
            "match"
        );
        assert_eq!(
            view.read(cx).panels[&PanelId::from(0)]
                .listing
                .file_filter
                .read(cx)
                .value()
                .as_ref(),
            "match"
        );
        assert!(
            !view.read(cx).panels[&PanelId::from(0)]
                .listing
                .file_filter
                .read(cx)
                .focus_handle(cx)
                .is_focused(window),
            "type-to-filter must leave keyboard focus in the listing"
        );
        let visible: Vec<usize> = view
            .read(cx)
            .panel_visible(PanelId::from(0))
            .iter()
            .map(|(index, _)| *index)
            .collect();
        assert_eq!(visible.len(), 2, "only the matching rows are listed");
        window.press("down", cx);
        assert_eq!(
            view.read(cx).panel_selected_indices(PanelId::from(0)),
            vec![visible[0]]
        );
        window.press("shift-down", cx);
        assert_eq!(
            view.read(cx).panel_selected_indices(PanelId::from(0)),
            visible
        );
        // Backspace mirrors typing: it trims the query while it has text.
        window.press("backspace", cx);
        assert_eq!(
            view.read(cx).panels[&PanelId::from(0)].listing.file_query,
            "matc"
        );
        assert_eq!(view.read(cx).panel_visible(PanelId::from(0)).len(), 2);
        // Escape clears the query outright and leaves the listing focused.
        window.press("escape", cx);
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
        assert_eq!(
            view.read(cx).panel_visible(PanelId::from(0)).len(),
            unfiltered
        );
        // An empty query still sends Backspace to the parent folder.
        let parent = dir.parent().unwrap().to_path_buf();
        window.press("backspace", cx);
        assert_eq!(
            view.read(cx).panels[&PanelId::from(0)]
                .current_path
                .as_deref(),
            Some(parent.as_path())
        );
    })
    .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui_kit::test]
fn type_to_filter_accepts_spaces_until_results_navigation_hands_off_preview(
    cx: &mut TestAppContext,
) {
    let _config = isolated_config("type-to-filter-space");
    let dir = fixture_dir("type-to-filter-space");
    std::fs::write(dir.join("my file.txt"), "a").unwrap();
    std::fs::write(dir.join("myfile.txt"), "b").unwrap();
    std::fs::write(dir.join("other.txt"), "c").unwrap();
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
            window.focus(&this.chrome.focus_handle, cx);
        });
        window.render_frame(cx);
        // While typing a filter, Space belongs to the query so names with
        // spaces can be matched.
        window.input("my", cx);
        window.press("space", cx);
        window.input("f", cx);
        let visible: Vec<String> = view
            .read(cx)
            .panel_visible(PanelId::from(0))
            .into_iter()
            .map(|(_, entry)| entry.view.name.to_string())
            .collect();
        assert_eq!(visible, vec!["my file.txt"]);
        assert_eq!(
            view.read(cx).panels[&PanelId::from(0)].listing.file_query,
            "my f"
        );
        assert_eq!(
            view.read(cx).panels[&PanelId::from(0)]
                .listing
                .file_filter
                .read(cx)
                .value()
                .as_ref(),
            "my f"
        );
        assert!(view.read(cx).panels[&PanelId::from(0)].preview.is_none());
        // Stepping into the results ends filter typing, so Space previews
        // again without changing the query.
        window.press("down", cx);
        window.press("space", cx);
        assert_eq!(
            view.read(cx).panels[&PanelId::from(0)].listing.file_query,
            "my f"
        );
        assert!(
            view.read(cx).panels[&PanelId::from(0)].preview.is_some(),
            "Space after navigating results should open the preview"
        );
    })
    .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui_kit::test]
fn clicking_a_typed_filter_result_hands_space_back_to_preview(cx: &mut TestAppContext) {
    let _config = isolated_config("type-to-filter-space-click");
    let dir = fixture_dir("type-to-filter-space-click");
    std::fs::write(dir.join("my file.txt"), "a").unwrap();
    std::fs::write(dir.join("myfile.txt"), "b").unwrap();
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
            window.focus(&this.chrome.focus_handle, cx);
        });
        window.render_frame(cx);
        window.input("my", cx);
        // Clicking a result ends filter typing, so Space previews instead of
        // appending to the query.
        let row = ["p0-row-0", "p0-row-1", "p0-row-2"]
            .into_iter()
            .find(|row| window.try_find(*row).is_some())
            .expect("a filtered row should be visible");
        window.click(row, cx);
        window.press("space", cx);
        assert_eq!(
            view.read(cx).panels[&PanelId::from(0)].listing.file_query,
            "my"
        );
        assert!(
            view.read(cx).panels[&PanelId::from(0)].preview.is_some(),
            "Space after clicking a result should open the preview"
        );
    })
    .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui_kit::test]
fn focused_filter_box_opens_rows_and_releases_focus(cx: &mut TestAppContext) {
    let _config = isolated_config("focused-filter-escape");
    let dir = fixture_dir("focused-filter-escape");
    std::fs::create_dir_all(dir.join("match-folder")).unwrap();
    std::fs::write(dir.join("match-file.txt"), "a").unwrap();
    std::fs::write(dir.join("other.txt"), "b").unwrap();
    let folder = dir.join("match-folder");
    let rows = fs::RealBackend::new().read_dir(&dir, crate::fs::ListingOptions::default());
    let folder_rows =
        fs::RealBackend::new().read_dir(&folder, crate::fs::ListingOptions::default());
    let backend = fs::MockBackend::seeded(&dir, rows).with_directory(&folder, folder_rows);
    let (window, view) = tab_test_window(cx, Box::new(backend));
    fn seed_filter(
        window: AnyWindowHandle,
        view: &Entity<Drift>,
        dir: &Path,
        cx: &mut TestAppContext,
    ) {
        cx.update_window(window, |_, window, cx| {
            view.update(cx, |this, cx| {
                this.panel_navigate_path(PanelId::from(0), dir, cx);
                this.panels
                    .get_mut(&PanelId::from(0))
                    .unwrap()
                    .selection
                    .clear();
                let panel = this.panels.get_mut(&PanelId::from(0)).unwrap();
                panel.listing.file_query = "match".into();
                let input = panel.listing.file_filter.clone();
                input.update(cx, |state, cx| state.set_value("match", window, cx));
                window.focus(&input.read(cx).focus_handle(cx), cx);
                cx.notify();
            });
            window.render_frame(cx);
        })
        .unwrap();
    }
    seed_filter(window, &view, &dir, cx);
    cx.update_window(window, |_, window, cx| {
        assert_eq!(
            view.read(cx).panels[&PanelId::from(0)].listing.file_query,
            "match"
        );
        assert_eq!(view.read(cx).panel_visible(PanelId::from(0)).len(), 2);
        assert!(view.read(cx).panels[&PanelId::from(0)]
            .listing
            .file_filter
            .read(cx)
            .focus_handle(cx)
            .is_focused(window));
        // The first Escape clears the text and keeps editing...
        window.press("escape", cx);
    })
    .unwrap();
    // The input emits its change as a pending effect, so the panel sees the
    // cleared query on the next update.
    cx.update_window(window, |_, window, cx| {
        assert!(view.read(cx).panels[&PanelId::from(0)]
            .listing
            .file_query
            .is_empty());
        assert!(view.read(cx).panels[&PanelId::from(0)]
            .listing
            .file_filter
            .read(cx)
            .focus_handle(cx)
            .is_focused(window));
        // ...and the next Escape gives the listing its keyboard back.
        window.press("escape", cx);
    })
    .unwrap();
    cx.update_window(window, |_, window, cx| {
        assert!(
            !view.read(cx).panels[&PanelId::from(0)]
                .listing
                .file_filter
                .read(cx)
                .focus_handle(cx)
                .is_focused(window),
            "an empty filter releases focus to the listing"
        );
    })
    .unwrap();
    seed_filter(window, &view, &dir, cx);
    cx.update_window(window, |_, window, cx| {
        // Filtering keeps the listing navigable while the box has focus,
        // and Enter opens the highlighted row rather than being swallowed.
        window.press("down", cx);
        assert_eq!(
            view.read(cx).panel_selected_indices(PanelId::from(0)).len(),
            1
        );
        window.press("enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, _, cx| {
        assert_eq!(
            view.read(cx).panels[&PanelId::from(0)]
                .current_path
                .as_deref(),
            Some(folder.as_path())
        );
    })
    .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui_kit::test]
fn details_checkboxes_replace_icons_in_narrow_panels(cx: &mut TestAppContext) {
    let _config = isolated_config("checkbox-alignment");
    let dir = fixture_dir("checkbox-alignment");
    let rows = fs::RealBackend::new().read_dir(&dir, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&dir, rows)));
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &dir, cx);
            this.panels
                .get_mut(&PanelId::from(0))
                .unwrap()
                .view_options
                .view = ViewMode::Details;
            this.set_panel_selection(PanelId::from(0), &[0, 1], None);
            this.settings.show_selection_boxes = true;
            cx.notify();
        });
        for width in [600.0, 1000.0, 1500.0] {
            window.resize(size(px(width), px(800.0)));
            window.bounds_changed(cx);
            window.render_frame(cx);
            let checkbox = window.find("p0-check-0").bounds();
            let icon = window.find("p0-file-icon-0").bounds();
            let row = window.find("p0-row-0").bounds();
            assert_eq!(
                checkbox.center(),
                icon.center(),
                "checkbox is off-center at width {width}"
            );
            assert_eq!(checkbox.center().y, row.center().y);
            assert_eq!(
                checkbox.center().x,
                window.find("p0-sel-all").bounds().center().x
            );
        }
        view.update(cx, |this, cx| {
            this.panel_reorder_detail_column(PanelId::from(0), "type", "name", cx)
        });
        window.render_frame(cx);
        assert_eq!(
            window.find("p0-check-0").bounds().center().x,
            window.find("p0-sel-all").bounds().center().x
        );
    })
    .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui_kit::test]
fn columns_view_survives_navigation_without_folder_override(cx: &mut TestAppContext) {
    let _config = isolated_config("columns-navigation-view");
    let root = fixture_dir("columns-navigation-view");
    let child = root.join("sub");
    let root_rows = fs::RealBackend::new().read_dir(&root, crate::fs::ListingOptions::default());
    let child_rows = fs::RealBackend::new().read_dir(&child, crate::fs::ListingOptions::default());
    let backend = fs::MockBackend::seeded(&root, root_rows).with_directory(&child, child_rows);
    let (window, view) = tab_test_window(cx, Box::new(backend));

    cx.update_window(window, |_, _, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &root, cx);
            this.panel_set_view(PanelId::from(0), ViewMode::Columns, cx);
            this.panel_navigate_path(PanelId::from(0), &child, cx);
            assert!(this.panels[&PanelId::from(0)].view_options.view == ViewMode::Columns);

            let child_preferences = config::FolderViewSettings {
                scope: Some("folder".into()),
                view: Some("list".into()),
                ..Default::default()
            };
            this.settings.folder_views.insert(
                crate::Drift::normalized_folder_key(&child),
                child_preferences,
            );
            this.panel_navigate_path(PanelId::from(0), &root, cx);
            assert!(this.panels[&PanelId::from(0)].view_options.view == ViewMode::Columns);
            this.panel_navigate_path(PanelId::from(0), &child, cx);
            assert!(this.panels[&PanelId::from(0)].view_options.view == ViewMode::List);
        });
    })
    .unwrap();
    let _ = std::fs::remove_dir_all(root);
}

#[gpui_kit::test]
fn details_virtual_groups_collapse_and_keep_row_identity(cx: &mut TestAppContext) {
    let _config = isolated_config("details-groups");
    let dir = fixture_dir("details-groups");
    let template = fs::RealBackend::new()
        .read_dir(&dir, crate::fs::ListingOptions::default())
        .into_iter()
        .find(|entry| !entry.is_folder)
        .unwrap();
    let rows = (0..200)
        .map(|index| FileEntry {
            view: EntryView {
                name: format!("entry-{index:03}.txt").into(),
                kind: if index < 20 { "Folder" } else { "Document" }.into(),
                ..template.view.clone()
            },
            path: Some(dir.join(format!("entry-{index:03}.txt"))),
            is_folder: index < 20,
            ..template.clone()
        })
        .collect();
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&dir, rows)));
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &dir, cx);
            let panel = this.panels.get_mut(&PanelId::from(0)).unwrap();
            panel.view_options.view = ViewMode::Details;
            panel.view_options.group_by = crate::GroupBy::Type;
            panel.view_options.sort_key = crate::SortKey::Name;
            panel.view_options.sort_asc = true;
            this.settings.show_selection_boxes = true;
            cx.notify();
        });
        window.render_frame(cx);
        let header = window.find("group-0-Folders").bounds();
        let first = window.find("p0-row-0").bounds();
        assert!(
            header.bottom() <= first.top(),
            "group header overlaps its first row"
        );
        window.click("group-0-Folders", cx);
        window.render_frame(cx);
        assert!(view.read(cx).panels[&PanelId::from(0)]
            .collapsed_groups
            .contains("Folders"));
        assert!(window.try_find("p0-row-0").is_none());
        let files = window.find("group-0-TXT").bounds();
        let first_file = window.find("p0-row-20").bounds();
        assert!(files.bottom() <= first_file.top());
        window.click("p0-row-20", cx);
        assert_eq!(
            view.read(cx).panel_selected_indices(PanelId::from(0)),
            vec![20]
        );
        window.click("group-0-Folders", cx);
        window.render_frame(cx);
        assert!(window.try_find("p0-row-0").is_some());
        assert!(window.try_find("p0-row-199").is_none());
    })
    .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui_kit::test]
fn photos_view_keeps_rows_selectable_when_groups_are_collapsed(cx: &mut TestAppContext) {
    let _config = isolated_config("photos-collapsed-groups");
    let dir = fixture_dir("photos-collapsed-groups");
    std::fs::write(dir.join("a.txt"), "alpha").unwrap();
    std::fs::write(dir.join("b.txt"), "beta").unwrap();
    let rows = fs::RealBackend::new().read_dir(&dir, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&dir, rows)));
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &dir, cx);
            let panel = this.panels.get_mut(&PanelId::from(0)).unwrap();
            panel.view_options.view = ViewMode::Photos;
            panel.view_options.group_by = crate::GroupBy::Type;
            panel.collapsed_groups.insert("TXT".into());
            panel.listing.show_folders = false;
            cx.notify();
        });
        window.render_frame(cx);
        window.click("p0-card-0", cx);
        assert_eq!(
            view.read(cx).panel_selected_indices(PanelId::from(0)),
            vec![0]
        );
    })
    .unwrap();
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn idle_filter_folds_only_in_narrow_panels() {
    // Narrow, idle and empty: folded to the `›`.
    assert_eq!(filter_field_width(false, true, 600.0), (22.0, true));
    // A query or focus keeps it open in the same panel.
    assert!(!filter_field_width(false, false, 600.0).1);
    assert!(!filter_field_width(true, true, 600.0).1);
    // Wide panels never fold, and focus widens the field.
    let (idle, folded) = filter_field_width(false, true, 1200.0);
    assert!(!folded);
    assert!(filter_field_width(true, true, 1200.0).0 > idle);
    // Widths stay inside their bounds at the extremes.
    assert_eq!(filter_field_width(true, true, 300.0).0, 160.0);
    assert_eq!(filter_field_width(true, true, 4000.0).0, 340.0);
    assert_eq!(filter_field_width(false, false, 4000.0).0, 240.0);
}

#[test]
fn title_row_summarises_folders_files_and_size() {
    assert_eq!(folder_summary(std::iter::empty()), "0 folders · 0 files");
    // Folders without measured totals add nothing to the size.
    let entries = [(true, None), (false, Some(1024)), (false, Some(1024))];
    assert_eq!(
        folder_summary(entries.into_iter()),
        format!("1 folder · 2 files · {}", fs::format_size(2048).0)
    );
    // Measured folder totals count toward the size.
    assert!(folder_summary([(true, Some(4096))].into_iter()).ends_with(&fs::format_size(4096).0));
}

#[test]
fn drive_usage_bands_separate_roomy_filling_and_full_volumes() {
    use crate::render::UsageLevel;
    // Mirrors a real machine: D: 14% and C: 44% have room, G: 70% and a
    // mapped Y: 75% are filling up, and anything past 85% is nearly full.
    assert_eq!(UsageLevel::of(0.14), UsageLevel::Roomy);
    assert_eq!(UsageLevel::of(0.44), UsageLevel::Roomy);
    assert_eq!(UsageLevel::of(0.599), UsageLevel::Roomy);
    assert_eq!(UsageLevel::of(0.6), UsageLevel::Filling);
    assert_eq!(UsageLevel::of(0.70), UsageLevel::Filling);
    assert_eq!(UsageLevel::of(0.75), UsageLevel::Filling);
    assert_eq!(UsageLevel::of(0.85), UsageLevel::Full);
    assert_eq!(UsageLevel::of(0.97), UsageLevel::Full);
}

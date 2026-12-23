use super::*;
use crate::panels::PanelId;
use crate::EntryView;

#[gpui_kit::test]
fn f2_edits_selected_filenames_inline_in_every_view_and_escape_preserves_files(
    cx: &mut TestAppContext,
) {
    fn same_pixel_bounds(
        painted: gpui_kit::Bounds<gpui_kit::ScaledPixels>,
        layout: gpui_kit::Bounds<gpui_kit::Pixels>,
        scale: f32,
    ) -> bool {
        let layout = layout.scale(scale);
        // Painting snaps both edges independently to device pixels.
        (painted.left().0 - layout.left().0).abs() < 1.0
            && (painted.top().0 - layout.top().0).abs() < 1.0
            && (painted.right().0 - layout.right().0).abs() < 1.0
            && (painted.bottom().0 - layout.bottom().0).abs() < 1.0
    }

    let _config = isolated_config("inline-rename-views");
    let root = fixture_dir("inline-rename-views");
    std::fs::write(root.join("b.txt"), "beta").unwrap();
    let rows = fs::RealBackend::new().read_dir(&root, crate::fs::ListingOptions::default());
    let (handle, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&root, rows)));
    cx.update_window(handle, |_, window, cx| {
        window.activate_window();
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &root, cx)
        });
    })
    .unwrap();
    cx.run_until_parked();
    for mode in [
        ViewMode::Details,
        ViewMode::Grid,
        ViewMode::List,
        ViewMode::Tree,
        ViewMode::Photos,
        ViewMode::Columns,
    ] {
        cx.update_window(handle, |_, window, cx| {
            view.update(cx, |this, cx| {
                let panel = this.panels.get_mut(&PanelId::from(0)).unwrap();
                panel.view_options.view = mode;
                panel.listing.show_folders = false;
                panel.selection.clear();
                this.panel_select_all(PanelId::from(0), cx);
                assert_eq!(this.panel_selected_rows(PanelId::from(0)).len(), 2);
                window.focus(&this.chrome.focus_handle, cx);
                cx.notify();
            });
            window.render_frame(cx);
            window.press("f2", cx);
            window.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let app = view.read(cx);
            assert!(!app.overlays.is(Overlay::Rename) && !app.overlays.is(Overlay::NamePrompt));
            let session = app.rename.inline.as_ref().unwrap();
            assert_eq!(session.model.sources().len(), 2);
            assert_eq!(session.ui.editors.len(), 2);
            for (path, editor) in &session.ui.editors {
                let id = format!("inline-rename-{}", editor.entity_id().as_u64());
                let bounds = window.find(SharedString::from(id)).bounds();
                assert!(bounds.size.width > px(0.0));
                assert!(
                    window.painted_quads().iter().all(|quad| {
                        !same_pixel_bounds(quad.bounds, bounds, window.scale_factor())
                            || quad.border_widths == gpui_kit::Edges::default()
                    }),
                    "inline filenames must not acquire a textbox border"
                );
                if !editor.read(cx).focus_handle(cx).is_focused(window) {
                    let selected = editor
                        .read(cx)
                        .range_to_bounds(&session.model.selection(path).range())
                        .expect("secondary selection has laid-out geometry");
                    assert!(
                        window.painted_quads().iter().any(|quad| {
                            same_pixel_bounds(quad.bounds, selected, window.scale_factor())
                                && quad.background == cx.theme().selection.into()
                        }),
                        "the other selected basename must have a visible text selection"
                    );
                }
            }
        })
        .unwrap();
        cx.update_window(handle, |_, window, cx| window.input("a", cx))
            .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            let names = view
                .read(cx)
                .rename
                .inline
                .as_ref()
                .unwrap()
                .ui
                .editors
                .values()
                .map(|input| input.read(cx).value().to_string())
                .collect::<HashSet<_>>();
            assert_eq!(
                names,
                HashSet::from(["a.txt".to_string()]),
                "an unchanged primary name must still edit the other names"
            );
            window.press("escape", cx);
            window.press("f2", cx);
            window.render_frame(cx);
            window.press("home", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| window.press("shift-right", cx))
            .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let session = view.read(cx).rename.inline.as_ref().unwrap();
            for (path, editor) in &session.ui.editors {
                assert_eq!(session.model.selection(path).range(), 0..1);
                if !editor.read(cx).focus_handle(cx).is_focused(window) {
                    let selected = editor.read(cx).range_to_bounds(&(0..1)).unwrap();
                    let cursor = editor.read(cx).range_to_bounds(&(1..1)).unwrap();
                    let (native_caret, _) = editor.read(cx).cursor_layout().unwrap();
                    let expected = gpui_kit::Bounds::new(
                        gpui_kit::point(cursor.origin.x, native_caret.origin.y),
                        native_caret.size,
                    );
                    let quads = window.painted_quads();
                    assert!(quads.iter().any(|quad| {
                        same_pixel_bounds(quad.bounds, selected, window.scale_factor())
                            && quad.background == cx.theme().selection.into()
                    }));
                    assert!(
                        quads.iter().any(|quad| {
                            same_pixel_bounds(quad.bounds, expected, window.scale_factor())
                                && quad.background == cx.theme().caret.into()
                        }),
                        "keyboard range changes must move a painted secondary caret"
                    );
                }
            }
            window.press("home", cx);
        })
        .unwrap();
        cx.run_until_parked();
        // Each native key event flushes subscriptions before the next key.
        for character in "new-".chars() {
            cx.update_window(handle, |_, window, cx| {
                window.input(&character.to_string(), cx)
            })
            .unwrap();
            cx.run_until_parked();
        }
        cx.update_window(handle, |_, window, cx| {
            view.update(cx, |this, cx| {
                this.rename.inline.as_mut().unwrap().ui.current = 1;
                this.focus_inline_rename(window, cx);
            });
        })
        .unwrap();
        for character in "tag-".chars() {
            cx.update_window(handle, |_, window, cx| {
                window.input(&character.to_string(), cx)
            })
            .unwrap();
            cx.run_until_parked();
        }
        cx.update_window(handle, |_, window, cx| {
            let drafts = view
                .read(cx)
                .rename
                .inline
                .as_ref()
                .unwrap()
                .ui
                .editors
                .values()
                .map(|input| input.read(cx).value().to_string())
                .collect::<HashSet<_>>();
            assert_eq!(
                drafts,
                HashSet::from(["new-tag-a.txt".to_string(), "new-tag-b.txt".to_string()])
            );
            window.press("escape", cx);
            assert!(view.read(cx).rename.inline.is_none());
            assert_eq!(view.read(cx).panel_selected_rows(PanelId::from(0)).len(), 2);
        })
        .unwrap();
    }
    assert_eq!(
        std::fs::read_to_string(root.join("a.txt")).unwrap(),
        "alpha\nbeta\n"
    );
    assert_eq!(std::fs::read_to_string(root.join("b.txt")).unwrap(), "beta");
    std::fs::remove_dir_all(root).unwrap();
}

#[gpui_kit::test]
fn inline_rename_allocates_editors_only_for_visible_selected_rows(cx: &mut TestAppContext) {
    let _config = isolated_config("inline-rename-virtual");
    let root = fixture_dir("inline-rename-virtual");
    let template = fs::RealBackend::new()
        .read_dir(&root, crate::fs::ListingOptions::default())
        .into_iter()
        .find(|entry| entry.view.name.as_ref() == "a.txt")
        .unwrap();
    let rows = (0..10_000)
        .map(|index| {
            let mut entry = template.clone();
            let name = format!("file-{index:05}.txt");
            entry.path = Some(root.join(&name));
            entry.view.name = name.into();
            entry
        })
        .collect();
    let (handle, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&root, rows)));
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &root, cx);
            this.panel_select_all(PanelId::from(0), cx);
            window.focus(&this.chrome.focus_handle, cx);
        });
        window.render_frame(cx);
        window.press("f2", cx);
        window.render_frame(cx);
        let session = view.read(cx).rename.inline.as_ref().unwrap();
        assert_eq!(session.model.sources().len(), 10_000);
        assert!(
            !session.ui.editors.is_empty() && session.ui.editors.len() < 200,
            "offscreen names must remain lightweight drafts"
        );
        window.press("home", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let session = view.read(cx).rename.inline.as_ref().unwrap();
        let first = session
            .ui
            .editors
            .get(&root.join("file-00000.txt"))
            .unwrap();
        let id = format!("inline-rename-{}", first.entity_id().as_u64());
        assert!(window.find(SharedString::from(id)).bounds().size.width > px(0.0));
    })
    .unwrap();
    for character in "prefix-".chars() {
        cx.update_window(handle, |_, window, cx| {
            window.input(&character.to_string(), cx)
        })
        .unwrap();
        cx.run_until_parked();
    }
    cx.update_window(handle, |_, window, cx| {
        let session = view.read(cx).rename.inline.as_ref().unwrap();
        assert!(session.ui.editors.len() < 200);
        let first = session
            .ui
            .editors
            .get(&root.join("file-00000.txt"))
            .unwrap();
        assert_eq!(
            session.model.names().len(),
            10_000,
            "first input value={}, focused={}, status={:?}",
            first.read(cx).value(),
            first.read(cx).focus_handle(cx).is_focused(window),
            view.read(cx).chrome.status_message
        );
        assert_eq!(
            session.model.names()[&root.join("file-09999.txt")],
            "prefix-file-09999.txt"
        );
        window.press("escape", cx);
    })
    .unwrap();
    std::fs::remove_dir_all(root).unwrap();
}

#[gpui_kit::test]
fn inline_rename_menu_values_and_palette_preserve_drafts_and_carets(cx: &mut TestAppContext) {
    let _config = isolated_config("inline-rename-insert");
    let root = fixture_dir("inline-rename-insert");
    std::fs::write(root.join("b.txt"), "beta").unwrap();
    let first = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
    let second = first + std::time::Duration::from_secs(3 * 86_400);
    let mut rows = fs::RealBackend::new().read_dir(&root, crate::fs::ListingOptions::default());
    for row in &mut rows {
        let time = if row.view.name.as_ref() == "a.txt" {
            first
        } else {
            second
        };
        row.created_secs = Some(
            time.duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs(),
        );
        row.modified_time = Some(time);
    }
    let (handle, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&root, rows)));
    cx.update_window(handle, |_, _, cx| {
        view.update(cx, |app, cx| {
            app.panel_navigate_path(PanelId::from(0), &root, cx)
        })
    })
    .unwrap();
    for mode in [
        ViewMode::Details,
        ViewMode::Grid,
        ViewMode::List,
        ViewMode::Tree,
        ViewMode::Photos,
        ViewMode::Columns,
    ] {
        cx.update_window(handle, |_, window, cx| {
            view.update(cx, |app, cx| {
                let panel = app.panels.get_mut(&PanelId::from(0)).unwrap();
                panel.view_options.view = mode;
                panel.listing.show_folders = false;
                panel.selection.clear();
                app.panel_select_all(PanelId::from(0), cx);
                window.focus(&app.chrome.focus_handle, cx);
            });
            window.render_frame(cx);
            window.press("f2", cx);
            window.render_frame(cx);
            window.press("home", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.dispatch_action(Box::new(crate::rename_commands::InsertModifiedDate), cx)
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            let session = view.read(cx).rename.inline.as_ref().unwrap();
            assert_eq!(
                session.model.names()[&root.join("a.txt")],
                format!("{}a.txt", fs::format_filename_date(first))
            );
            assert_eq!(
                session.model.names()[&root.join("b.txt")],
                format!("{}b.txt", fs::format_filename_date(second))
            );
            window.press("ctrl-shift-p", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            assert!(view.read(cx).overlays.is(Overlay::CommandPalette));
            assert!(view.read(cx).rename.inline.is_some());
            window.press("escape", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            assert!(!view.read(cx).overlays.is(Overlay::CommandPalette));
            let session = view.read(cx).rename.inline.as_ref().unwrap();
            assert!(session
                .ui
                .editors
                .values()
                .any(|input| input.read(cx).focus_handle(cx).is_focused(window)));
            assert_eq!(
                session.model.names()[&root.join("a.txt")],
                format!("{}a.txt", fs::format_filename_date(first))
            );
            window.press("home", cx);
            window.press("ctrl-shift-p", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| window.input("Incremental ID", cx))
            .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            assert_eq!(
                view.read(cx).palette_items().first().unwrap().0,
                "rename.insert-id"
            );
            window.press("enter", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            let app = view.read(cx);
            assert!(!app.overlays.is(Overlay::CommandPalette));
            let session = app.rename.inline.as_ref().unwrap();
            assert_eq!(
                session.model.names()[&root.join("a.txt")],
                format!("1{}a.txt", fs::format_filename_date(first))
            );
            assert_eq!(
                session.model.names()[&root.join("b.txt")],
                format!("2{}b.txt", fs::format_filename_date(second))
            );
            assert!(!app.operations_hub.pending);
            window.press("escape", cx);
            window.press("f2", cx);
            window.render_frame(cx);
            window.dispatch_action(Box::new(crate::rename_commands::InsertCreatedDate), cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            let session = view.read(cx).rename.inline.as_ref().unwrap();
            assert_eq!(
                session.model.names()[&root.join("a.txt")],
                format!("{}.txt", fs::format_filename_date(first))
            );
            assert_eq!(
                session.model.names()[&root.join("b.txt")],
                format!("{}.txt", fs::format_filename_date(second))
            );
            window.press("escape", cx);
            window.press("f2", cx);
            window.render_frame(cx);
            window.press("home", cx);
        })
        .unwrap();
        cx.run_until_parked();
        let before = fs::format_filename_date(std::time::SystemTime::now());
        cx.update_window(handle, |_, window, cx| {
            window.dispatch_action(Box::new(crate::rename_commands::InsertCurrentDate), cx)
        })
        .unwrap();
        cx.run_until_parked();
        let after = fs::format_filename_date(std::time::SystemTime::now());
        cx.update_window(handle, |_, window, cx| {
            let session = view.read(cx).rename.inline.as_ref().unwrap();
            let a = &session.model.names()[&root.join("a.txt")];
            let b = &session.model.names()[&root.join("b.txt")];
            assert!(a == &format!("{before}a.txt") || a == &format!("{after}a.txt"));
            assert!(b == &format!("{before}b.txt") || b == &format!("{after}b.txt"));
            assert_eq!(
                &a[..10],
                &b[..10],
                "current date is captured once for the batch"
            );
            window.press("escape", cx);
        })
        .unwrap();
    }
    assert_eq!(
        std::fs::read_to_string(root.join("a.txt")).unwrap(),
        "alpha\nbeta\n"
    );
    assert_eq!(std::fs::read_to_string(root.join("b.txt")).unwrap(), "beta");
    std::fs::remove_dir_all(root).unwrap();
}

#[gpui_kit::test]
fn inline_rename_tab_commits_and_advances_without_sort_or_collision_surprises(
    cx: &mut TestAppContext,
) {
    fn select(app: &mut Drift, root: &std::path::Path, names: &[&str]) {
        let paths = names
            .iter()
            .map(|name| root.join(name))
            .collect::<HashSet<_>>();
        let selected = app
            .panel_visible(PanelId::from(0))
            .into_iter()
            .filter_map(|(index, entry)| {
                paths
                    .contains(&root.join(entry.view.name.as_ref()))
                    .then_some(index)
            })
            .collect::<Vec<_>>();
        app.set_panel_selection(PanelId::from(0), &selected, None);
        let panel = app.panels.get_mut(&PanelId::from(0)).unwrap();
        panel.column_selection_parent = Some(root.to_path_buf());
        assert_eq!(panel.selection.len(), paths.len());
    }
    let _config = isolated_config("inline-rename-advance");
    for (index, mode) in [
        ViewMode::Details,
        ViewMode::Grid,
        ViewMode::List,
        ViewMode::Tree,
        ViewMode::Photos,
        ViewMode::Columns,
    ]
    .into_iter()
    .enumerate()
    {
        let root = fixture_dir(&format!("inline-rename-advance-{index}"));
        std::fs::write(root.join("b.txt"), "beta").unwrap();
        std::fs::write(root.join("c.txt"), "gamma").unwrap();
        let rows = fs::RealBackend::new().read_dir(&root, crate::fs::ListingOptions::default());
        let (handle, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&root, rows)));
        cx.update_window(handle, |_, window, cx| {
            view.update(cx, |app, cx| {
                app.panel_navigate_path(PanelId::from(0), &root, cx);
                let panel = app.panels.get_mut(&PanelId::from(0)).unwrap();
                panel.view_options.view = mode;
                panel.listing.show_folders = false;
                select(app, &root, &["a.txt"]);
                window.focus(&app.chrome.focus_handle, cx);
            });
            window.render_frame(cx);
            window.press("f2", cx);
            window.input("b", cx);
            window.press("tab", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            let session = view
                .read(cx)
                .rename
                .inline
                .as_ref()
                .expect("collision retains the current editor");
            assert_eq!(session.model.sources()[0].0, root.join("a.txt"));
            assert_eq!(session.model.names()[&root.join("a.txt")], "b.txt");
            assert!(root.join("a.txt").exists());
            window.press("ctrl-a", cx);
            window.input("z.txt", cx);
            window.press("tab", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            let session = view
                .read(cx)
                .rename
                .inline
                .as_ref()
                .expect("Tab starts the adjacent file");
            assert_eq!(session.model.sources()[0].0, root.join("b.txt"));
            assert_eq!(
                view.read(cx).panel_selected_rows(PanelId::from(0)),
                vec![(root.join("b.txt"), false)]
            );
            assert_eq!(
                std::fs::read_to_string(root.join("z.txt")).unwrap(),
                "alpha\nbeta\n"
            );
            window.press("escape", cx);
        })
        .unwrap();
        let fresh = fs::RealBackend::new().read_dir(&root, crate::fs::ListingOptions::default());
        cx.update_window(handle, |_, window, cx| {
            view.update(cx, |app, cx| {
                app.datasets
                    .insert(root.to_string_lossy().into_owned(), fresh);
                select(app, &root, &["z.txt"]);
                window.focus(&app.chrome.focus_handle, cx);
            });
            window.render_frame(cx);
            window.press("f2", cx);
            window.input("y", cx);
            window.press("shift-tab", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            assert_eq!(
                view.read(cx)
                    .rename
                    .inline
                    .as_ref()
                    .unwrap()
                    .model
                    .sources()[0]
                    .0,
                root.join("c.txt")
            );
            assert_eq!(
                std::fs::read_to_string(root.join("y.txt")).unwrap(),
                "alpha\nbeta\n"
            );
            window.press("escape", cx);
        })
        .unwrap();
        fs::rename_no_replace(&root.join("y.txt"), &root.join("a.txt")).unwrap();
        let fresh = fs::RealBackend::new().read_dir(&root, crate::fs::ListingOptions::default());
        cx.update_window(handle, |_, window, cx| {
            view.update(cx, |app, cx| {
                app.datasets
                    .insert(root.to_string_lossy().into_owned(), fresh);
                select(app, &root, &["a.txt", "b.txt"]);
                window.focus(&app.chrome.focus_handle, cx);
            });
            window.render_frame(cx);
            window.press("f2", cx);
            window.render_frame(cx);
            window.press("home", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.dispatch_action(Box::new(crate::rename_commands::InsertIncrementalId), cx)
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| window.press("tab", cx))
            .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            assert_eq!(
                view.read(cx)
                    .rename
                    .inline
                    .as_ref()
                    .unwrap()
                    .model
                    .sources(),
                vec![(root.join("c.txt"), false)]
            );
            assert_eq!(
                view.read(cx).panel_selected_rows(PanelId::from(0)),
                vec![(root.join("c.txt"), false)]
            );
            window.press("tab", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update(|cx| {
            assert!(
                view.read(cx).rename.inline.is_none(),
                "advancing beyond the listing ends editing"
            );
            assert!(!view.read(cx).operations_hub.pending);
        });
        assert_eq!(
            std::fs::read_to_string(root.join("1a.txt")).unwrap(),
            "alpha\nbeta\n"
        );
        assert_eq!(
            std::fs::read_to_string(root.join("2b.txt")).unwrap(),
            "beta"
        );
        assert_eq!(
            std::fs::read_to_string(root.join("c.txt")).unwrap(),
            "gamma"
        );
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[gpui_kit::test]
fn inline_rename_unequal_names_follow_each_end_and_undo_independently(cx: &mut TestAppContext) {
    let _config = isolated_config("inline-rename-unequal");
    let root = fixture_dir("inline-rename-unequal");
    let longer = root.join("much-longer-name.jpeg");
    std::fs::write(&longer, "longer").unwrap();
    let rows = fs::RealBackend::new().read_dir(&root, crate::fs::ListingOptions::default());
    let (handle, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&root, rows)));
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |app, cx| {
            app.panel_navigate_path(PanelId::from(0), &root, cx);
            app.panels
                .get_mut(&PanelId::from(0))
                .unwrap()
                .listing
                .show_folders = false;
            app.panel_select_all(PanelId::from(0), cx);
            window.focus(&app.chrome.focus_handle, cx);
        });
        window.render_frame(cx);
        window.press("f2", cx);
        window.render_frame(cx);
        window.press("end", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.press("left", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.input("#", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        let session = view.read(cx).rename.inline.as_ref().unwrap();
        assert_eq!(session.model.names()[&root.join("a.txt")], "a.tx#t");
        assert_eq!(session.model.names()[&longer], "much-longer-name.jpe#g");
        window.press("escape", cx);
        window.press("f2", cx);
        window.render_frame(cx);
        window.input("shared", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.press("ctrl-z", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        let session = view.read(cx).rename.inline.as_ref().unwrap();
        assert_eq!(
            session.ui.editors[&root.join("a.txt")]
                .read(cx)
                .value()
                .as_ref(),
            "a.txt"
        );
        assert_eq!(
            session.ui.editors[&longer].read(cx).value().as_ref(),
            "much-longer-name.jpeg"
        );
        window.press("ctrl-y", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        let session = view.read(cx).rename.inline.as_ref().unwrap();
        assert_eq!(session.model.names()[&root.join("a.txt")], "shared.txt");
        assert_eq!(session.model.names()[&longer], "shared.jpeg");
        window.press("ctrl-z", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.press("end", cx))
        .unwrap();
    cx.run_until_parked();
    for _ in 0..7 {
        cx.update_window(handle, |_, window, cx| window.press("left", cx))
            .unwrap();
        cx.run_until_parked();
    }
    cx.update_window(handle, |_, window, cx| window.press("backspace", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        let session = view.read(cx).rename.inline.as_ref().unwrap();
        assert_eq!(session.model.names()[&root.join("a.txt")], "a.txt");
        assert_eq!(session.model.names()[&longer], "much-longer-nme.jpeg");
        window.press("ctrl-z", cx);
    })
    .unwrap();
    cx.run_until_parked();
    for key in ["end", "shift-left", "shift-left"] {
        cx.update_window(handle, |_, window, cx| window.press(key, cx))
            .unwrap();
        cx.run_until_parked();
    }
    cx.update_window(handle, |_, window, cx| window.input("Q", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.press("ctrl-z", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        let session = view.read(cx).rename.inline.as_ref().unwrap();
        assert_eq!(
            session.ui.editors[&root.join("a.txt")].read(cx).cursor(),
            3,
            "undo restores the active edge of a backward selection"
        );
        assert_eq!(session.model.selection(&longer).cursor, 19);
        window.press("shift-left", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.input("R", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        let session = view.read(cx).rename.inline.as_ref().unwrap();
        assert_eq!(session.model.names()[&root.join("a.txt")], "a.R");
        assert_eq!(session.model.names()[&longer], "much-longer-name.jR");
        window.press("escape", cx);
        window.press("f2", cx);
        window.render_frame(cx);
        let session = view.read(cx).rename.inline.as_ref().unwrap();
        let input = &session.ui.editors[&longer];
        let selected = input
            .read(cx)
            .range_to_bounds(&session.model.selection(&longer).range())
            .unwrap();
        // A press alone exercises selection preservation without opening
        // the native text menu, which is shown only on release.
        window.dispatch_event(
            gpui_kit::PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Right,
                position: gpui_kit::point(selected.origin.x + px(3.0), selected.center().y),
                modifiers: Default::default(),
                click_count: 1,
                first_mouse: false,
            }),
            cx,
        );
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        let app = view.read(cx);
        let session = app.rename.inline.as_ref().unwrap();
        assert!(
            !app.overlays.is(Overlay::ContextMenu),
            "a filename text gesture must not open a file menu"
        );
        assert_eq!(session.model.selection(&root.join("a.txt")).range(), 0..1);
        assert_eq!(session.ui.editors[&longer].read(cx).selected_range(), 0..16);
        window.press("escape", cx);
    })
    .unwrap();
    assert_eq!(std::fs::read_to_string(&longer).unwrap(), "longer");
    std::fs::remove_dir_all(root).unwrap();
}

#[gpui_kit::test]
fn inline_rename_cancelled_selection_restore_does_not_reach_new_session(cx: &mut TestAppContext) {
    let _config = isolated_config("inline-rename-stale-restore");
    let root = fixture_dir("inline-rename-stale-restore");
    let longer = root.join("long.jpeg");
    std::fs::write(&longer, "longer").unwrap();
    let rows = fs::RealBackend::new().read_dir(&root, crate::fs::ListingOptions::default());
    let (handle, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&root, rows)));
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |app, cx| {
            app.panel_navigate_path(PanelId::from(0), &root, cx);
            app.panels
                .get_mut(&PanelId::from(0))
                .unwrap()
                .listing
                .show_folders = false;
            app.panel_select_all(PanelId::from(0), cx);
            window.focus(&app.chrome.focus_handle, cx);
        });
        window.render_frame(cx);
        window.press("f2", cx);
        window.render_frame(cx);
    })
    .unwrap();
    for key in ["end", "shift-left", "shift-left"] {
        cx.update_window(handle, |_, window, cx| window.press(key, cx))
            .unwrap();
        cx.run_until_parked();
    }
    cx.update_window(handle, |_, window, cx| window.input("Q", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |app, cx| {
            // Undo queues restoration of a backwards selection. Replace
            // the session before deferred callbacks can execute.
            assert!(app.undo_inline_text(false, window, cx));
            app.cancel_inline_rename();
            app.start_inline_rename(window, cx);
        });
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        let session = view.read(cx).rename.inline.as_ref().unwrap();
        assert_eq!(session.model.selection(&root.join("a.txt")).range(), 0..1);
        assert_eq!(session.model.selection(&longer).range(), 0..4);
        window.input("new", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        let session = view.read(cx).rename.inline.as_ref().unwrap();
        assert_eq!(session.model.names()[&root.join("a.txt")], "new.txt");
        assert_eq!(session.model.names()[&longer], "new.jpeg");
        window.press("escape", cx);
    })
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(root.join("a.txt")).unwrap(),
        "alpha\nbeta\n"
    );
    assert_eq!(std::fs::read_to_string(&longer).unwrap(), "longer");
    std::fs::remove_dir_all(root).unwrap();
}

#[gpui_kit::test]
fn inline_rename_composition_and_other_text_fields_do_not_commit_files(cx: &mut TestAppContext) {
    use gpui_kit::EntityInputHandler;
    let _config = isolated_config("inline-rename-composition");
    let root = fixture_dir("inline-rename-composition");
    let longer = root.join("long.jpeg");
    std::fs::write(&longer, "longer").unwrap();
    let rows = fs::RealBackend::new().read_dir(&root, crate::fs::ListingOptions::default());
    let (handle, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&root, rows)));
    let input = cx
        .update_window(handle, |_, window, cx| {
            view.update(cx, |app, cx| {
                app.panel_navigate_path(PanelId::from(0), &root, cx);
                app.panels
                    .get_mut(&PanelId::from(0))
                    .unwrap()
                    .listing
                    .show_folders = false;
                app.panel_select_all(PanelId::from(0), cx);
                window.focus(&app.chrome.focus_handle, cx);
            });
            window.render_frame(cx);
            window.press("f2", cx);
            window.render_frame(cx);
            view.read(cx).rename.inline.as_ref().unwrap().ui.editors[&root.join("a.txt")].clone()
        })
        .unwrap();
    cx.run_until_parked();
    for candidate in ["か", "かな", "漢字"] {
        cx.update_window(handle, |_, window, cx| {
            input.update(cx, |input, cx| {
                input.replace_and_mark_text_in_range(None, candidate, None, window, cx);
            })
        })
        .unwrap();
        cx.run_until_parked();
    }
    cx.update_window(handle, |_, window, cx| {
        let session = view.read(cx).rename.inline.as_ref().unwrap();
        assert_eq!(session.model.names()[&root.join("a.txt")], "漢字.txt");
        assert_eq!(session.model.names()[&longer], "漢字.jpeg");
        window.press("enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        assert!(
            view.read(cx).rename.inline.is_some(),
            "IME confirmation must not commit a rename"
        );
        assert!(!view.read(cx).operations_hub.pending);
        assert!(root.join("a.txt").exists() && longer.exists());
        input.update(cx, |input, cx| input.unmark_text(window, cx));
        window.press("ctrl-z", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        let session = view.read(cx).rename.inline.as_ref().unwrap();
        assert_eq!(session.model.names()[&root.join("a.txt")], "a.txt");
        assert_eq!(session.model.names()[&longer], "long.jpeg");
        view.update(cx, |app, cx| {
            let panel = app.panels.get_mut(&PanelId::from(0)).unwrap();
            panel.listing.show_filter = true;
            window.focus(&panel.listing.file_filter.read(cx).focus_handle(cx), cx);
            cx.notify();
        });
        window.render_frame(cx);
        window.input("nomatch", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.press("enter", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        assert!(
            view.read(cx).rename.inline.is_some(),
            "another text field must keep its own Enter behavior"
        );
        assert!(!view.read(cx).operations_hub.pending);
        view.update(cx, |app, cx| {
            app.close_overlays();
            window.focus(&app.chrome.focus_handle, cx);
        });
    })
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(root.join("a.txt")).unwrap(),
        "alpha\nbeta\n"
    );
    assert_eq!(std::fs::read_to_string(&longer).unwrap(), "longer");
    std::fs::remove_dir_all(root).unwrap();
}

#[gpui_kit::test]
fn inline_rename_completion_after_navigation_roundtrip_keeps_editing_closed(
    cx: &mut TestAppContext,
) {
    let _config = isolated_config("inline-rename-navigation-roundtrip");
    for validation_error in [false, true] {
        let root = fixture_dir(&format!("inline-rename-navigation-{validation_error}"));
        std::fs::write(root.join("b.txt"), "beta").unwrap();
        let rows = fs::RealBackend::new().read_dir(&root, crate::fs::ListingOptions::default());
        let (handle, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&root, rows)));
        cx.update_window(handle, |_, window, cx| {
            view.update(cx, |app, cx| {
                app.panel_navigate_path(PanelId::from(0), &root, cx);
                let index = app
                    .panel_visible(PanelId::from(0))
                    .iter()
                    .find(|(_, entry)| entry.view.name.as_ref() == "a.txt")
                    .unwrap()
                    .0;
                app.set_panel_selection(PanelId::from(0), &[index], None);
                window.focus(&app.chrome.focus_handle, cx);
            });
            window.render_frame(cx);
            window.press("f2", cx);
            window.input(if validation_error { "b" } else { "z" }, cx);
            window.press("tab", cx);
            // Return to the same origin before the queued completion can update the app.
            view.update(cx, |app, cx| {
                app.panel_navigate_path(PanelId::from(0), &root.join("nested"), cx);
                app.panel_navigate_path(PanelId::from(0), &root, cx);
                window.focus(&app.chrome.focus_handle, cx);
            });
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            let app = view.read(cx);
            assert!(!app.operations_hub.pending);
            assert!(
                app.rename.inline.is_none(),
                "returning to the origin cannot revive retry or advance"
            );
            assert!(app.rename.error.is_none());
            assert!(app.chrome.focus_handle.is_focused(window));
            assert!(
                app.panel_selected_rows(PanelId::from(0)).is_empty(),
                "the old result cannot replace the new location selection"
            );
            assert_eq!(
                app.operations_hub
                    .history
                    .next(crate::file_history::HistoryDirection::Undo)
                    .is_some(),
                !validation_error
            );
        })
        .unwrap();
        assert_eq!(root.join("z.txt").exists(), !validation_error);
        assert_eq!(root.join("a.txt").exists(), validation_error);
        assert_eq!(std::fs::read_to_string(root.join("b.txt")).unwrap(), "beta");
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[gpui_kit::test]
fn inline_rename_enter_rejects_occupied_names_then_commits_corrected_drafts(
    cx: &mut TestAppContext,
) {
    let _config = isolated_config("inline-rename-commit");
    let root = fixture_dir("inline-rename-commit");
    std::fs::write(root.join("b.txt"), "beta").unwrap();
    let rows = fs::RealBackend::new().read_dir(&root, crate::fs::ListingOptions::default());
    let (handle, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&root, rows)));
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &root, cx);
            this.panels
                .get_mut(&PanelId::from(0))
                .unwrap()
                .listing
                .show_folders = false;
            this.panel_select_all(PanelId::from(0), cx);
            window.focus(&this.chrome.focus_handle, cx);
        });
        window.render_frame(cx);
        window.press("f2", cx);
        window.input("b", cx);
        window.press("enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        let app = view.read(cx);
        assert!(!app.operations_hub.pending);
        assert!(app.rename.inline.is_some());
        assert!(app
            .chrome
            .status_message
            .as_ref()
            .unwrap()
            .contains("already exists"));
        assert_eq!(
            std::fs::read_to_string(root.join("a.txt")).unwrap(),
            "alpha\nbeta\n"
        );
        assert_eq!(std::fs::read_to_string(root.join("b.txt")).unwrap(), "beta");
        window.render_frame(cx);
        cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(
            "changed-a.txt\nchanged-b.txt".into(),
        ));
        window.press("ctrl-v", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        let assigned = view
            .read(cx)
            .rename
            .inline
            .as_ref()
            .unwrap()
            .model
            .names()
            .clone();
        assert_eq!(
            assigned.get(&root.join("a.txt")).map(String::as_str),
            Some("changed-a.txt"),
            "multiline paste must assign the first name"
        );
        assert_eq!(
            assigned.get(&root.join("b.txt")).map(String::as_str),
            Some("changed-b.txt"),
            "multiline paste must assign the second name"
        );
        window.press("enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        assert!(view.read(cx).rename.inline.is_none());
        assert!(!view.read(cx).operations_hub.pending);
    });
    assert!(!root.join("a.txt").exists() && !root.join("b.txt").exists());
    assert_eq!(
        std::fs::read_to_string(root.join("changed-a.txt")).unwrap(),
        "alpha\nbeta\n"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("changed-b.txt")).unwrap(),
        "beta"
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[gpui_kit::test]
fn name_prompt_collision_retains_input_and_background_retry_succeeds(cx: &mut TestAppContext) {
    let _config = isolated_config("name-feedback");
    let root = fixture_dir("name-feedback");
    let rows = fs::RealBackend::new().read_dir(&root, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&root, rows)));
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &root, cx);
            this.start_name_prompt(
                crate::NamePrompt::NewFile(root.to_path_buf()),
                "a.txt".into(),
                window,
                cx,
            );
            this.submit_name_prompt(window, cx);
            assert!(this.rename.pending && this.operations_hub.pending);
        });
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, _cx| {
            assert!(!this.rename.pending && !this.operations_hub.pending);
            assert!(this.overlays.is(Overlay::NamePrompt));
            assert_eq!(this.rename.name.text(), "a.txt");
            assert!(this
                .rename
                .error
                .as_deref()
                .unwrap()
                .contains("already exists"));
            assert_eq!(
                std::fs::read_to_string(root.join("a.txt")).unwrap(),
                "alpha\nbeta\n"
            );
        });
        window.render_frame(cx);
        window.press("ctrl-a", cx);
        window.input("created.txt", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| this.submit_name_prompt(window, cx));
    })
    .unwrap();
    cx.run_until_parked();
    assert!(root.join("created.txt").is_file());
    cx.update(|cx| {
        assert!(!view.read(cx).overlays.is(Overlay::NamePrompt));
        assert!(!view.read(cx).operations_hub.pending);
    });
    let _ = std::fs::remove_dir_all(root);
}

#[gpui_kit::test]
fn save_layout_popup_creates_confirms_overwrite_and_deletes(cx: &mut TestAppContext) {
    use crate::layout_save::LayoutConfirm;
    let _config = isolated_config("layout-save-popup");
    let root = fixture_dir("layout-save-popup");
    let rows = fs::RealBackend::new().read_dir(&root, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&root, rows)));
    let names = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            view.read(cx)
                .settings
                .saved_layouts
                .iter()
                .map(|layout| layout.name.clone())
                .collect::<Vec<_>>()
        })
    };

    // Opens empty (no "New layout" prefill), focused, and Enter on an empty
    // field explains itself instead of saving.
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| this.run_action("layout.save", window, cx));
        window.render_frame(cx);
        assert!(view.read(cx).overlays.is(Overlay::LayoutSave));
        assert!(view.read(cx).session.layout_save.text.is_empty());
        assert!(view
            .read(cx)
            .session
            .layout_save_input
            .read(cx)
            .focus_handle(cx)
            .is_focused(window));
        window.press("enter", cx);
        assert!(view.read(cx).session.layout_save.error.is_some());
        window.input("Work", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| window.press("enter", cx))
        .unwrap();
    cx.run_until_parked();
    assert_eq!(names(cx), vec!["Work".to_string()]);
    cx.update(|cx| assert!(!view.read(cx).overlays.is(Overlay::LayoutSave)));

    // Typing an existing name (any case) asks before overwriting; Escape steps
    // back to the field, Enter twice overwrites without adding a duplicate.
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| this.run_action("layout.save", window, cx));
        window.render_frame(cx);
        window.input("work", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.press("enter", cx);
        assert_eq!(
            view.read(cx).session.layout_save.confirm,
            Some(LayoutConfirm::Overwrite("Work".into()))
        );
        window.press("escape", cx);
        assert!(view.read(cx).overlays.is(Overlay::LayoutSave));
        assert!(view.read(cx).session.layout_save.confirm.is_none());
        window.press("enter", cx);
        window.press("enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(names(cx), vec!["Work".to_string()]);
    cx.update(|cx| assert!(!view.read(cx).overlays.is(Overlay::LayoutSave)));

    // Arrow keys pick a listed layout to update; delete asks first and keeps
    // the popup open.
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.save_named_layout("Photos".into(), false, None);
            this.run_action("layout.save", window, cx);
        });
        window.render_frame(cx);
        window.press("down", cx);
        window.press("down", cx);
        window.press("enter", cx);
        assert_eq!(
            view.read(cx).session.layout_save.confirm,
            Some(LayoutConfirm::Overwrite("Photos".into()))
        );
        window.press("escape", cx);
        view.update(cx, |this, cx| {
            this.layout_save_request_delete("Work".into(), cx)
        });
        window.press("enter", cx);
        assert!(view.read(cx).overlays.is(Overlay::LayoutSave));
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(names(cx), vec!["Photos".to_string()]);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn rename_path_remapping_updates_only_the_renamed_subtree() {
    let from = std::path::Path::new("C:\\work\\old");
    let to = std::path::Path::new("C:\\work\\new");
    assert_eq!(remap_path_prefix(from, from, to), Some(to.to_path_buf()));
    assert_eq!(
        remap_path_prefix(std::path::Path::new("C:\\work\\old\\child"), from, to),
        Some(std::path::PathBuf::from("C:\\work\\new\\child"))
    );
    assert_eq!(
        remap_path_prefix(std::path::Path::new("C:\\other\\file"), from, to),
        None
    );
}

#[test]
fn rename_plan_dry_run_then_commit() {
    let dir = fixture_dir("rename");
    let rows = vec![FileEntry {
        view: EntryView {
            name: "Wallpaper.jpg".into(),
            kind: "JPG File".into(),
            created: "--".into(),
            modified: "--".into(),
            accessed: "--".into(),
            deleted: "--".into(),
            original_location: "--".into(),
            folders: "--".into(),
            files: "--".into(),
            filesystem: "--".into(),
            free_space: "--".into(),
            size: "1 KB".into(),
            volume_usage: "--".into(),
            folder_usage: "--".into(),
        },
        path: None,
        portable_target: None,
        created_secs: None,
        accessed_secs: None,
        deleted_secs: None,
        mord: 0,
        modified_time: None,
        size_bytes: Some(1024),
        size_mb: 0.001,
        folder_totals: None,
        volume_bytes: None,
        is_folder: false,
        cloud_status: crate::cloud_sync::CloudFileStatus::default(),
    }];
    let rule = crate::rename::RenameRule {
        find: "Wallpaper".into(),
        replace_with: "Alps".into(),
        add_date: false,
        add_id: true,
    };
    let plan = crate::rename::RenamePlan::build(&rows, &dir, &rule);
    assert_eq!(plan.ops.len(), 1);
    assert_eq!(plan.ops[0].1.file_name().unwrap(), "Alps-0001.jpg");
    std::fs::write(dir.join("Wallpaper.jpg"), "img").unwrap();
    let plan = crate::rename::RenamePlan::build(&rows, &dir, &rule);
    assert_eq!(plan.commit(), 0);
    assert!(dir.join("Alps-0001.jpg").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

// Regression test: pressing Space must open the Quick Look preview pane
// without overflowing the stack (previously crashed the app on a 1 MB
// main-thread stack because render() held the whole tree in one frame).
// Run with a 1 MB stack to mirror the release/debug main thread:
// RUST_MIN_STACK=1048576 cargo test space_opens_preview_pane
#[gpui_kit::test]
fn rename_updates_current_history_and_bookmark_paths(cx: &mut TestAppContext) {
    let _config = isolated_config("rename-path-state");
    let parent = fixture_dir("rename-path-state");
    let from = parent.join("sub");
    let to = parent.join("renamed");
    let active = from.join("active");
    let inactive = from.join("inactive");
    std::fs::create_dir_all(&active).unwrap();
    std::fs::create_dir_all(&inactive).unwrap();
    let rows = fs::RealBackend::new().read_dir(&parent, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&parent, rows)));
    cx.update_window(window, |_, _window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &active, cx);
            this.panels
                .get_mut(&PanelId::from(0))
                .unwrap()
                .history
                .entries = vec![
                parent.to_string_lossy().into_owned(),
                active.to_string_lossy().into_owned(),
            ];
            this.panels
                .get_mut(&PanelId::from(0))
                .unwrap()
                .history
                .index = 1;
            this.settings.bookmarks = vec![from.to_string_lossy().into_owned()];
            this.settings.recents = vec![from.join("child.txt").to_string_lossy().into_owned()];

            let panel = this.panels.get_mut(&PanelId::from(0)).unwrap();
            panel
                .tabs
                .push(inactive.to_string_lossy().into_owned(), &mut this.tab_ids);
            let mut snapshot = Drift::empty_tab_snapshot(inactive.to_string_lossy().into_owned());
            snapshot.include_subfolders = Some(true);
            snapshot.selected_names =
                vec![inactive.join("selected.txt").to_string_lossy().into_owned()];
            snapshot.expanded_tree_dirs =
                vec![inactive.join("expanded").to_string_lossy().into_owned()];
            snapshot.tree_selected_paths = vec![inactive
                .join("tree-selected")
                .to_string_lossy()
                .into_owned()];
            *panel.tabs.state_mut(1).unwrap() = Some(snapshot);
            panel.view_options.view = ViewMode::Tree;
            panel.expanded_tree_dirs.insert(from.join("expanded"));
            panel.selection.replace_paths(
                vec![from.join("tree-selected")],
                Some(from.join("tree-selected")),
            );

            this.remap_paths_after_moves(&[(from.clone(), to.clone())]);

            let panel = &this.panels[&PanelId::from(0)];
            assert_eq!(
                panel.current_path.as_deref(),
                Some(to.join("active").as_path())
            );
            assert_eq!(
                panel.history.entries[1],
                to.join("active").to_string_lossy()
            );
            assert_eq!(this.settings.bookmarks[0], to.to_string_lossy());
            assert_eq!(
                this.settings.recents[0],
                to.join("child.txt").to_string_lossy()
            );
            assert_eq!(panel.tabs[1], to.join("inactive").to_string_lossy());
            assert_eq!(
                panel.tabs.record(1).unwrap().breadcrumb_path,
                to.join("inactive").to_string_lossy()
            );
            let snapshot = panel.tabs.state(1).unwrap().as_ref().unwrap();
            assert_eq!(snapshot.path, to.join("inactive").to_string_lossy());
            assert_eq!(
                snapshot.selected_names[0],
                to.join("inactive").join("selected.txt").to_string_lossy()
            );
            assert_eq!(
                snapshot.expanded_tree_dirs[0],
                to.join("inactive").join("expanded").to_string_lossy()
            );
            assert_eq!(panel.selection.native_paths()[0], to.join("tree-selected"));
            assert!(panel.expanded_tree_dirs.contains(&to.join("expanded")));
            assert_eq!(
                panel.selection.anchor_path(),
                Some(to.join("tree-selected"))
            );
        });
    })
    .unwrap();
    let _ = std::fs::remove_dir_all(parent);
}

/// Server object IDs are paths, so renaming a server folder must carry every
/// remembered location below it to the new path, as a local rename does.
#[gpui_kit::test]
fn renaming_a_server_folder_updates_panels_tabs_history_and_bookmarks(cx: &mut TestAppContext) {
    let _config = isolated_config("server-rename-path-state");
    let (window, view) = tab_test_window(cx, Box::new(fs::RealBackend::new()));
    let at = |path: &str| crate::webdav::item_at("dav:a1", "jane on cloud", path);
    let rename = crate::portable_transfer::PortableChange::Renamed {
        parent: at("/"),
        from: "Photos".into(),
        to: "Pics".into(),
    };
    cx.update_window(window, |_, _window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate(PanelId::from(0), &at("/Photos/2024").key(), cx);
            let panel = this.panels.get_mut(&PanelId::from(0)).unwrap();
            panel.history.entries = vec![at("/").key(), at("/Photos/2024").key()];
            panel.history.index = 1;
            panel.tabs.push(at("/Photos/old").key(), &mut this.tab_ids);
            panel.tabs.push(at("/Photos old").key(), &mut this.tab_ids);
            panel.selection.replace(
                vec![crate::model::Location::Portable(at("/Photos/2024/a.jpg"))],
                None,
            );
            this.settings.bookmarks = vec![at("/Photos").key()];
            this.settings.recents = vec![at("/Photos/2024").key(), r"C:\Photos".into()];

            this.remap_server_locations(&[rename.server_path_move(true).unwrap()]);

            let panel = &this.panels[&PanelId::from(0)];
            assert_eq!(panel.current, at("/Pics/2024").key());
            assert_eq!(
                panel.history.entries,
                [at("/").key(), at("/Pics/2024").key()]
            );
            let tabs: Vec<&String> = panel.tabs.iter().collect();
            assert!(tabs.contains(&&at("/Pics/old").key()));
            assert!(
                tabs.contains(&&at("/Photos old").key()),
                "a prefix-only sibling stays"
            );
            assert_eq!(
                panel.selection.items(),
                [crate::model::Location::Portable(at("/Pics/2024/a.jpg"))]
            );
            assert_eq!(this.settings.bookmarks, [at("/Pics").key()]);
            assert_eq!(
                this.settings.recents,
                [at("/Pics/2024").key(), r"C:\Photos".to_string()]
            );

            // Undo moves everything back.
            this.remap_server_locations(&[rename.server_path_move(false).unwrap()]);
            assert_eq!(
                this.panels[&PanelId::from(0)].current,
                at("/Photos/2024").key()
            );
        });
    })
    .unwrap();
}

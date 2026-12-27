use super::*;
use crate::panels::PanelId;
use crate::EntryView;

#[gpui_kit::test]
fn content_search_result_reaches_the_window_through_the_index_worker(cx: &mut TestAppContext) {
    use std::time::{Duration, Instant};

    let _config = isolated_config("content-search");
    let root = fixture_dir("content-search");
    std::fs::write(root.join("alpha.txt"), "x").unwrap();
    let rows = fs::RealBackend::new().read_dir(&root, crate::fs::ListingOptions::default());
    let (_window, view) =
        tab_test_window(cx, Box::new(fs::MockBackend::seeded(&root, rows.clone())));
    view.update(cx, |this, cx| {
        this.panel_navigate_path(PanelId::from(0), &root, cx);
        this.datasets
            .insert(root.to_string_lossy().into_owned(), rows.clone());
        this.search.set_text("alpha".to_string());
        this.ensure_search_indexed();
    });

    // The query runs on the index's worker, after its configure. While the index is
    // still scanning, or the query found nothing, ask again. Stop once it finds the file.
    let deadline = Instant::now() + Duration::from_secs(10);
    let found = loop {
        let found = view.update(cx, |this, _| {
            this.request_content_index_poll();
            this.poll_content_index_replies();
            let key = this.current_search_query_key();
            let found = this
                .search_state
                .query_results
                .as_ref()
                .filter(|(cached, _)| cached == &key)
                .is_some_and(|(_, results)| results.total_matches >= 1);
            if !found
                && !this.search_state.query_pending
                && !this.search_state.content_scanning
                && this
                    .search_state
                    .query_results
                    .as_ref()
                    .is_none_or(|(_, results)| results.total_matches == 0)
            {
                // The render path sets the key before it starts a query, and a reply is
                // stored only when the key matches.
                this.search_state.query_key = Some(key.clone());
                this.start_search_query(key);
            }
            found
        });
        if found || Instant::now() > deadline {
            break found;
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let _ = std::fs::remove_dir_all(root);
    assert!(found, "the content search never found alpha.txt");
}

#[gpui_kit::test]
fn preview_result_from_the_worker_reaches_the_cache(cx: &mut TestAppContext) {
    use std::time::{Duration, Instant};

    let _config = isolated_config("preview-cache");
    let root = fixture_dir("preview-cache");
    // The inspector previews the first row, so the file is the only and first row.
    std::fs::write(root.join("a.txt"), "first line\nsecond line").unwrap();
    let rows = fs::RealBackend::new().read_dir(&root, crate::fs::ListingOptions::default());
    let (window, view) =
        tab_test_window(cx, Box::new(fs::MockBackend::seeded(&root, rows.clone())));
    let key = crate::preview::PreviewKey {
        source: crate::preview::PreviewSource::Filesystem(root.join("a.txt")),
        image_target: None,
    };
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
        });
    })
    .unwrap();

    let source = key.source.clone();
    let deadline = Instant::now() + Duration::from_secs(10);
    let cached = loop {
        let cached = view.update(cx, |this, _| {
            this.poll_backend();
            this.previews
                .cache
                .iter()
                .find(|(cached_key, _)| cached_key.source == source)
                .map(|(_, result)| result.clone())
        });
        if cached.is_some() || Instant::now() > deadline {
            break cached;
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let content = match cached {
        Some(Ok(content)) => content,
        other => {
            let state = view.update(cx, |this, _| {
                format!(
                    "pending: {:?}, cache keys: {:?}",
                    this.previews.worker.pending_keys().collect::<Vec<_>>(),
                    this.previews.cache.keys().collect::<Vec<_>>()
                )
            });
            panic!("the worker's preview should reach the cache, got {other:?}; {state}");
        }
    };
    assert!(
        content.text.contains("first line"),
        "cached preview should hold the file's text"
    );
    view.update(cx, |this, _| {
        assert!(
            !this.previews.worker.is_pending(&key),
            "a delivered preview must settle its key"
        );
    });
    let _ = std::fs::remove_dir_all(root);
}

#[gpui_kit::test]
fn inspector_requests_portable_image_preview_without_a_filesystem_path(cx: &mut TestAppContext) {
    let _config = isolated_config("portable-image-inspector");
    let parent =
        crate::portable_devices::PortableItemRef::device_root("test-device-id", "Test phone")
            .child("storage:primary", "Internal shared storage");
    let rows = crate::portable_devices::file_entries(
        &parent,
        &[crate::portable_devices::PortableEntry {
            object_id: "image-object-42".into(),
            name: "achievements.png".into(),
            is_folder: false,
            size: Some(1024),
            kind: "Image File".into(),
            modified: None,
        }],
    );
    let target = rows[0].portable_target.clone().unwrap();
    let location_key = parent.key();
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::default()));

    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.datasets.insert(location_key.clone(), rows);
            let panel = this.panels.get_mut(&PanelId::from(0)).unwrap();
            panel.current = location_key.clone();
            panel.current_path = None;
            panel.preview = Some(0);

            this.preview_pane_el(
                PanelId::from(0),
                320.0,
                None,
                crate::preview::ImageTarget::from_bounds(320.0, 400.0, 1.0),
                window,
                cx,
            );

            assert!(this.previews.worker.pending_keys().any(|key| {
                key.source == crate::preview::PreviewSource::Portable(target.clone())
                    && key.image_target.is_some()
            }));
        });
    })
    .unwrap();
}

#[test]
fn goto_percent_expansion_is_case_insensitive_and_keeps_unknowns() {
    let path_value = std::env::var("PATH")
        .or_else(|_| std::env::var("Path"))
        .expect("PATH exists on test hosts");
    assert_eq!(crate::expand_percent_variables("%path%"), path_value);
    assert_eq!(crate::expand_percent_variables("%PATH%"), path_value);
    assert_eq!(
        crate::expand_percent_variables("%DRIFT_DEFINITELY_MISSING_VAR_12345%"),
        "%DRIFT_DEFINITELY_MISSING_VAR_12345%"
    );
    assert_eq!(crate::expand_percent_variables("%%"), "%%");
    assert_eq!(
        crate::expand_percent_variables("no vars here"),
        "no vars here"
    );
}

#[test]
fn goto_keeps_same_query_results_visible_across_index_revisions() {
    let cached = Some((
        "danda".to_string(),
        1,
        crate::search::SearchResults {
            rows: vec![crate::search::SearchRow {
                path: PathBuf::from(r"C:\matches\danda.txt"),
                name: "danda.txt".into(),
                is_folder: false,
                match_path: None,
            }],
            offset: 0,
            total_matches: 1,
            matches_truncated: false,
            index_incomplete: true,
        },
    ));

    let visible = crate::goto_cached_search_results(&cached, "danda")
        .expect("older same-query results stay visible while the index grows");
    assert_eq!(visible.rows[0].name, "danda.txt");
    assert!(crate::goto_cached_search_results(&cached, "other").is_none());
}

#[gpui_kit::test]
fn goto_autocomplete_includes_a_matching_recent_folder(cx: &mut TestAppContext) {
    let _config = isolated_config("goto-recent-autocomplete");
    let folder = fixture_dir("goto-recent-Darker than Black");
    let rows = fs::RealBackend::new().read_dir(&folder, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&folder, rows)));

    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.settings.recents = vec![folder.to_string_lossy().into_owned()];
            this.open_address_selector(PanelId::from(0), "", window, cx);
        });
        window.render_frame(cx);
    })
    .unwrap();
    cx.update_window(window, |_, window, cx| {
        window.input("dark", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);

        view.update(cx, |this, _| {
            assert_eq!(this.goto_state.query.text(), "dark");
            assert!(this
                .goto_completions()
                .contains(&folder.to_string_lossy().into_owned()));
        });
    })
    .unwrap();
}

#[test]
fn normalize_goto_input_strips_quotes_trims_and_expands() {
    assert_eq!(
        crate::normalize_goto_input("\"C:\\Program Files\\Vendor App\""),
        "C:\\Program Files\\Vendor App"
    );
    assert_eq!(
        crate::normalize_goto_input("  'C:\\Temp\\spaced name'  "),
        "C:\\Temp\\spaced name"
    );
    assert_eq!(crate::normalize_goto_input("\"C:\\Temp"), "\"C:\\Temp");
    assert_eq!(crate::normalize_goto_input("  C:\\Temp  "), "C:\\Temp");
    let path_value = std::env::var("PATH")
        .or_else(|_| std::env::var("Path"))
        .expect("PATH exists on test hosts");
    assert_eq!(crate::normalize_goto_input("\"%path%\""), path_value);
}

#[test]
fn palette_fuzzy_matches_and_prefers_exact_prefixes() {
    let prefix = fuzzy_command_score("Toggle Inspector", "tog").unwrap();
    let subsequence = fuzzy_command_score("Toggle Inspector", "tins").unwrap();
    assert!(prefix < subsequence);
    assert!(fuzzy_command_score("Toggle Inspector", "zzq").is_none());
    assert_eq!(fuzzy_command_score("Anything", ""), Some(0));
}

#[test]
fn reading_controls_follow_text_and_code_previews_only() {
    assert!(has_text_controls("notes.txt", false));
    assert!(has_text_controls("sample.rs", false));
    assert!(has_text_controls("Dockerfile", false));
    // Images keep their own scale and minimap controls, even when the
    // extension is also XML that Drift would otherwise read as text.
    assert!(!has_text_controls("logo.svg", false));
    assert!(!has_text_controls("photo.png", false));
    // Document pages and file icons have no text surface, and a folder is
    // never read as text even when its name ends like one.
    assert!(!has_text_controls("three-pages.pdf", false));
    assert!(!has_text_controls("report.docx", false));
    assert!(!has_text_controls("notes.md", false));
    assert!(!has_text_controls("notes.txt", true));
}

#[gpui_kit::test]
fn markdown_preview_renders_formatted_content(cx: &mut TestAppContext) {
    use std::time::{Duration, Instant};

    let _config = isolated_config("markdown-render");
    let root = fixture_dir("markdown-render");
    std::fs::write(
        root.join("README.md"),
        "# Heading\n\n- **Bold** item\n\n`inline code`\n",
    )
    .unwrap();
    let rows = fs::RealBackend::new().read_dir(&root, crate::fs::ListingOptions::default());
    let (window, view) =
        tab_test_window(cx, Box::new(fs::MockBackend::seeded(&root, rows.clone())));
    let key = crate::preview::PreviewKey {
        source: crate::preview::PreviewSource::Filesystem(root.join("README.md")),
        image_target: None,
    };
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &root, cx);
            this.datasets
                .insert(root.to_string_lossy().into_owned(), rows);
            let index = this
                .panel_entries(PanelId::from(0))
                .iter()
                .position(|entry| entry.view.name.as_ref() == "README.md")
                .expect("fixture has README.md");
            this.panels.get_mut(&PanelId::from(0)).unwrap().preview = Some(index);
            this.preview_pane_el(
                PanelId::from(0),
                320.0,
                None,
                crate::preview::ImageTarget::from_bounds(320.0, 400.0, 1.0),
                window,
                cx,
            );
        });
        window.render_frame(cx);
    })
    .unwrap();

    let source = key.source.clone();
    let deadline = Instant::now() + Duration::from_secs(10);
    let loaded = loop {
        let loaded = view.update(cx, |this, _| {
            this.poll_backend();
            this.previews.cache.iter().any(|(cached, result)| {
                cached.source == source && matches!(result, Ok(content) if content.is_markdown)
            })
        });
        if loaded || Instant::now() > deadline {
            break loaded;
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    if !loaded {
        let state = view.update(cx, |this, _| {
            format!(
                "pending: {:?}, cache: {:?}",
                this.previews.worker.pending_keys().collect::<Vec<_>>(),
                this.previews
                    .cache
                    .iter()
                    .map(|(k, v)| (k.clone(), v.as_ref().map(|c| c.label.clone())))
                    .collect::<Vec<_>>()
            )
        });
        panic!("the markdown preview should load into the cache; {state}");
    }

    view.update(cx, |this, _| {
        let content = this
            .previews
            .cache
            .iter()
            .find(|(cached, _)| cached.source == source)
            .and_then(|(_, result)| result.as_ref().ok())
            .unwrap();
        assert_eq!(content.label, "Markdown");
        assert!(!content.is_code);
        assert!(content.text.starts_with("# Heading"));
    });
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("p0-markdown-preview-body").is_some(),
            "markdown preview body should render"
        );
        assert!(
            window.try_find("p0-inspector-inspector.filter").is_none(),
            "rendered markdown should not show raw text reading controls"
        );
    })
    .unwrap();
    let rendered = view.read_with(cx, |this, cx| {
        let markdown = this
            .inspector_state
            .markdown_views
            .get(&PanelId::from(0))
            .expect("markdown preview state exists");
        markdown.state.read(cx).rendered_text().as_str().to_string()
    });
    assert!(rendered.contains("Heading"), "rendered text: {rendered:?}");
    assert!(
        rendered.contains("Bold item"),
        "rendered text: {rendered:?}"
    );
    assert!(!rendered.contains("# Heading"));
    assert!(!rendered.contains("**Bold**"));
    view.update(cx, |this, cx| {
        let panel = PanelId::from(0);
        let first = this.markdown_preview_state(panel, &SharedString::from("# First\n"), cx);
        let same = this.markdown_preview_state(panel, &SharedString::from("# First\n"), cx);
        assert_eq!(first.entity_id(), same.entity_id());
        let second = this.markdown_preview_state(panel, &SharedString::from("# Second\n"), cx);
        assert_ne!(
            first.entity_id(),
            second.entity_id(),
            "a new markdown file must not reuse the previous parsed state"
        );
    });
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn quick_commands_popup_uses_the_workspace_origin_and_stays_visible(cx: &mut TestAppContext) {
    let _config = isolated_config("quick-commands-layout");
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::default()));
    cx.update_window(window, |_, window, cx| {
        let anchor = (
            f32::from(window.bounds().size.width) - 10.0,
            f32::from(window.bounds().size.height) - 10.0,
        );
        view.update(cx, |this, cx| {
            this.settings.favorite_commands = vec!["tab.new".into()];
            this.open_overlay(Overlay::QuickCommands);
            this.pickers.quick_commands_anchor = Some(anchor);
            cx.notify();
        });
        window.render_frame(cx);

        let workspace = window.find("main-workspace").bounds();
        let popup = window.find("quick-commands-popup").bounds();
        assert!(popup.left() >= workspace.left());
        assert!(popup.top() >= workspace.top());
        assert!(popup.right() <= workspace.right());
        assert!(popup.bottom() <= workspace.bottom());
    })
    .unwrap();
}

#[gpui_kit::test]
fn middle_click_on_live_blank_listing_keeps_quick_commands_open_after_release(
    cx: &mut TestAppContext,
) {
    let _config = isolated_config("quick-commands-live-listing");
    let dir = fixture_dir("quick-commands-live-listing");
    let template = fs::RealBackend::new()
        .read_dir(&dir, crate::fs::ListingOptions::default())
        .into_iter()
        .find(|entry| !entry.is_folder)
        .unwrap();
    let rows = vec![FileEntry {
        view: EntryView {
            name: "a.txt".into(),
            ..template.view.clone()
        },
        path: Some(dir.join("a.txt")),
        portable_target: None,
        is_folder: false,
        ..template
    }];
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&dir, rows)));
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &dir, cx);
            this.panels
                .get_mut(&PanelId::from(0))
                .unwrap()
                .view_options
                .view = ViewMode::List;
            cx.notify();
        });
        window.render_frame(cx);

        let content_bounds = window.find("p0-content-background").bounds();
        let listing = (
            f32::from(content_bounds.origin.x),
            f32::from(content_bounds.origin.y),
            f32::from(content_bounds.size.width),
            f32::from(content_bounds.size.height),
        );
        let tracked_listing = view
            .read(cx)
            .list_viewport_bounds
            .borrow()
            .get(&PanelId::from(0))
            .copied();
        assert_eq!(
            tracked_listing,
            Some(listing),
            "blank-space hit testing needs the full live content bounds"
        );

        let this = view.read(cx);
        let mut live_panels = Vec::new();
        this.tree.leaf_ids(&mut live_panels);
        let live_panels = HashSet::from_iter(live_panels);
        let item_bounds = this
            .gestures
            .selection_bounds
            .borrow()
            .iter()
            .map(|(key, bounds)| {
                (
                    *key,
                    (
                        f32::from(bounds.origin.x),
                        f32::from(bounds.origin.y),
                        f32::from(bounds.size.width),
                        f32::from(bounds.size.height),
                    ),
                )
            })
            .collect::<HashMap<_, _>>();
        let candidate = (listing.0 + listing.2 - 12.0, listing.1 + listing.3 - 12.0);
        let listing_bounds = HashMap::from([(PanelId::from(0), listing)]);
        assert!(point_is_blank_live_listing(
            candidate,
            &live_panels,
            &listing_bounds,
            &item_bounds,
        ));

        let position = point(px(candidate.0), px(candidate.1));
        window.dispatch_event(
            MouseDownEvent {
                button: MouseButton::Middle,
                position,
                modifiers: Default::default(),
                click_count: 1,
                first_mouse: false,
            }
            .to_platform_input(),
            cx,
        );
        window.render_frame(cx);
        assert!(view.read(cx).overlays.is(Overlay::QuickCommands));

        window.dispatch_event(
            MouseUpEvent {
                button: MouseButton::Middle,
                position,
                modifiers: Default::default(),
                click_count: 1,
            }
            .to_platform_input(),
            cx,
        );
        window.render_frame(cx);
        assert!(
            view.read(cx).overlays.is(Overlay::QuickCommands),
            "the release from the opening middle-click must not dismiss the popup"
        );
    })
    .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui_kit::test]
fn space_opens_preview_pane(cx: &mut TestAppContext) {
    let _cfgdir = isolated_config("space");
    let dir = fixture_dir("space");
    cx.update(init);
    cx.update(|cx| Theme::change(ThemeMode::Light, None, cx));
    let (window, view) = cx.update(|cx| {
        let mut view_opt = None;
        let window = cx
            .open_window(WindowOptions::default(), |window, cx| {
                let v = cx.new(|cx| {
                    Drift::new_with(
                        window,
                        cx,
                        crate::services::Services::real(crate::tests::test_config_store()),
                    )
                });
                view_opt = Some(v.clone());
                let handle = v.read(cx).chrome.focus_handle.clone();
                window.focus(&handle, cx);
                v
            })
            .unwrap();
        (window.into(), view_opt.unwrap())
    });
    let dir2 = dir.to_path_buf();
    cx.update(|cx| {
        view.update(cx, |this, cx| {
            let a = this.active;
            // This regression exercises the inspector after directory loading.
            // Prime the real backend instead of racing its asynchronous reader.
            this.backend
                .read_dir(&dir2, crate::fs::ListingOptions::default());
            this.panel_navigate_path(a, &dir2, cx)
        })
    });
    cx.update_window(window, |_, window: &mut Window, cx: &mut App| {
            window.render_frame(cx);
            let focused_before = window.focused(cx).is_some();
            window.press("space", cx);
            let found = window.try_find("preview-close").is_some();
            let (preview, selected) = view.read_with(cx, |v, _| {
                let p = v.panels.get(&v.active).unwrap();
                (p.preview, p.selection.clone())
            });
            assert!(
                found,
                "space should open the preview pane (focused={focused_before} preview={preview:?} selected={selected:?})"
            );
            assert!(window
                .try_find("p0-inspector-view-git-diff")
                .is_some());
            window.click("p0-inspector-view-git-diff", cx);
            assert!(view.read(cx).git.diff_mode.contains(&PanelId::from(0)));
            assert!(view.read(cx).panels[&PanelId::from(0)].preview.is_some());
            window.click("p0-inspector-view-preview", cx);
            assert!(!view.read(cx).git.diff_mode.contains(&PanelId::from(0)));
            assert!(view.read(cx).panels[&PanelId::from(0)].preview.is_some());
            window.press("space", cx);
            assert!(
                window.try_find("preview-close").is_none(),
                "space again should close the preview pane"
            );
        })
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui_kit::test]
fn preview_find_row_focuses_filters_and_closes_with_escape(cx: &mut TestAppContext) {
    let _cfgdir = isolated_config("preview-find");
    let dir = fixture_dir("preview-find");
    cx.update(init);
    cx.update(|cx| Theme::change(ThemeMode::Light, None, cx));
    let (window, view) = cx.update(|cx| {
        let mut view_opt = None;
        let window = cx
            .open_window(WindowOptions::default(), |window, cx| {
                let v = cx.new(|cx| {
                    Drift::new_with(
                        window,
                        cx,
                        crate::services::Services::real(crate::tests::test_config_store()),
                    )
                });
                view_opt = Some(v.clone());
                let handle = v.read(cx).chrome.focus_handle.clone();
                window.focus(&handle, cx);
                v
            })
            .unwrap();
        (window.into(), view_opt.unwrap())
    });
    let dir2 = dir.to_path_buf();
    cx.update(|cx| {
        view.update(cx, |this, cx| {
            let a = this.active;
            this.backend
                .read_dir(&dir2, crate::fs::ListingOptions::default());
            this.panel_navigate_path(a, &dir2, cx)
        })
    });
    let panel = PanelId::from(0);
    cx.update_window(window, |_, window: &mut Window, cx: &mut App| {
        window.render_frame(cx);
        view.update(cx, |this, cx| {
            let index = this
                .panel_entries(panel)
                .iter()
                .position(|entry| entry.view.name.as_ref() == "a.txt")
                .expect("fixture has a.txt");
            this.set_panel_selection(panel, &[index], None);
            this.panel_toggle_preview(panel, cx);
        });
        window.render_frame(cx);
        assert!(
            window.try_find("p0-inspector-find-close").is_none(),
            "the find row starts closed"
        );

        window.click("p0-inspector-inspector.filter", cx);
        window.render_frame(cx);
        assert!(view.read(cx).inspector_state.filter_open.contains(&panel));
        assert!(window.try_find("p0-inspector-find-close").is_some());

        // Opening focuses the box, so typing goes straight into the query.
        window.input("beta", cx);
        let input = view.read(cx).inspector_state.filter_inputs[&panel].clone();
        assert!(input.read(cx).focus_handle(cx).is_focused(window));
    })
    .unwrap();
    // The input's change event reaches the subscriber once effects flush,
    // which happens between window updates.
    cx.update_window(window, |_, window: &mut Window, cx: &mut App| {
        window.render_frame(cx);
        assert_eq!(
            view.read(cx)
                .inspector_state
                .filters
                .get(&panel)
                .map(String::as_str),
            Some("beta")
        );

        window.press("escape", cx);
        window.render_frame(cx);
        assert!(!view.read(cx).inspector_state.filter_open.contains(&panel));
        assert!(!view.read(cx).inspector_state.filters.contains_key(&panel));
        assert!(
            view.read(cx).panels[&panel].preview.is_some(),
            "Escape closes only the find row, not the preview"
        );

        // The details card has its own close button.
        assert!(view.read(cx).inspector_state.details);
        window.click("p0-details-close", cx);
        window.render_frame(cx);
        assert!(!view.read(cx).inspector_state.details);
        assert!(window.try_find("p0-details-close").is_none());
    })
    .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn compact_paths_choose_deepest_recognized_strict_ancestor() {
    let paths: Vec<String> = [
        "This PC",
        r"C:\",
        r"C:\Users",
        r"C:\Users\Person",
        r"C:\Users\Person\Downloads",
        r"C:\Users\Person\Downloads\Folder",
    ]
    .into_iter()
    .map(str::to_string)
    .collect();
    let roots = vec![
        PathBuf::from(r"C:\Users\Person"),
        PathBuf::from(r"C:\Users\Person\Downloads"),
    ];
    assert_eq!(
        crate::compact_breadcrumb_start_with_roots(&paths, 5, true, &roots),
        4
    );
    assert_eq!(
        crate::compact_breadcrumb_start_with_roots(&paths, 4, true, &roots),
        3
    );
    assert_eq!(
        crate::compact_breadcrumb_start_with_roots(&paths, 3, true, &roots),
        0
    );
    assert_eq!(
        crate::compact_breadcrumb_start_with_roots(&paths, 5, false, &roots),
        0
    );
    assert_eq!(
        crate::compact_breadcrumb_start_with_roots(&paths, 5, true, &[]),
        0
    );
}

#[gpui_kit::test]
fn view_selector_previews_and_selection_apply_on_click(cx: &mut TestAppContext) {
    let _config = isolated_config("view-selector-visual");
    let dir = fixture_dir("view-selector-visual");
    let rows = fs::RealBackend::new().read_dir(&dir, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&dir, rows)));
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &dir, cx);
            let panel = this.panels.get_mut(&PanelId::from(0)).unwrap();
            panel.view_options.view = ViewMode::Grid;
            panel.view_options.grid_size = "medium".into();
            this.open_overlay(Overlay::ViewSelector(PanelId::from(0)));
            cx.notify();
        });
        window.render_frame(cx);
        window.find("p0-view-popup");
        for (key, _, _, _) in VIEW_SELECTOR_CHOICES {
            let bounds = window.find(format!("p0-view-preview-{key}")).bounds();
            assert!(
                bounds.size.width > px(0.0) && bounds.size.height > px(0.0),
                "{key} preview did not render"
            );
        }
        assert!(window.find("p0-view-check-medium").visible());

        window.click("p0-view-choice-details", cx);
        assert!(view.read(cx).panels[&PanelId::from(0)].view_options.view == ViewMode::Details);
        assert!(!view
            .read(cx)
            .overlays
            .is(Overlay::ViewSelector(PanelId::from(0))));

        view.update(cx, |this, cx| {
            this.open_overlay(Overlay::ViewSelector(PanelId::from(0)));
            cx.notify();
        });
        window.render_frame(cx);
        assert!(window.find("p0-view-check-details").visible());
        window.click("p0-view-choice-extra-large", cx);
        assert!(view.read(cx).panels[&PanelId::from(0)].view_options.view == ViewMode::Grid);
        assert_eq!(
            view.read(cx).panels[&PanelId::from(0)]
                .view_options
                .grid_size,
            "extra-large"
        );
        assert!(!view
            .read(cx)
            .overlays
            .is(Overlay::ViewSelector(PanelId::from(0))));
    })
    .unwrap();
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui_kit::test]
fn subfolder_search_filters_the_listing_and_keeps_scope_on_repeat(cx: &mut TestAppContext) {
    use std::time::{Duration, Instant};

    let _config = isolated_config("subfolder-search");
    let dir = fixture_dir("subfolder-search");
    std::fs::create_dir_all(dir.join("child/deep")).unwrap();
    std::fs::write(dir.join("root.txt"), "root").unwrap();
    std::fs::write(dir.join("child/needle.txt"), "one").unwrap();
    std::fs::write(dir.join("child/deep/needle.txt"), "two").unwrap();
    let rows = fs::RealBackend::new().read_dir(&dir, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&dir, rows)));
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &dir, cx);
            window.focus(&this.chrome.focus_handle, cx);
        });
        window.press("ctrl-shift-f", cx);
        assert!(
            view.read(cx).panels[&PanelId::from(0)]
                .listing
                .include_subfolders
        );
        assert!(!view.read(cx).overlays.is(Overlay::Search));
        assert!(view.read(cx).panels[&PanelId::from(0)]
            .listing
            .file_filter
            .read(cx)
            .focus_handle(cx)
            .is_focused(window));
        window.input("needle", cx);
    })
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let done = cx
            .update_window(window, |_, _, cx| {
                view.update(cx, |this, _| {
                    this.poll_backend();
                });
                view.read(cx).panels[&PanelId::from(0)]
                    .listing
                    .descendants
                    .as_ref()
                    .is_some_and(|scan| !scan.scanning)
            })
            .unwrap();
        if done {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "recursive listing did not finish"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    cx.update_window(window, |_, window, cx| {
        let hits = view.read(cx).panel_visible(PanelId::from(0));
        assert_eq!(hits.len(), 2);
        assert_ne!(hits[0].1.path, hits[1].1.path);
        let label = view.read(cx).panel_file_label(
            PanelId::from(0),
            "needle.txt",
            false,
            true,
            hits[0].1.path.as_deref(),
        );
        assert!(label.contains("child"));
        window.press("down", cx);
        window.press("shift-down", cx);
        assert_eq!(
            view.read(cx).panel_selected_indices(PanelId::from(0)).len(),
            2
        );
        window.press("ctrl-shift-f", cx);
        assert!(
            view.read(cx).panels[&PanelId::from(0)]
                .listing
                .include_subfolders
        );
        assert_eq!(
            view.read(cx).panels[&PanelId::from(0)].listing.file_query,
            "needle"
        );
        assert_eq!(
            view.read(cx).panel_selected_indices(PanelId::from(0)).len(),
            2
        );
        assert_eq!(view.read(cx).panel_visible(PanelId::from(0)).len(), 2);
        window.press("escape", cx);
    })
    .unwrap();
    cx.update_window(window, |_, window, cx| {
        assert!(view.read(cx).panels[&PanelId::from(0)]
            .listing
            .file_query
            .is_empty());
        assert!(
            view.read(cx).panels[&PanelId::from(0)]
                .listing
                .include_subfolders
        );
        assert_eq!(view.read(cx).panel_visible(PanelId::from(0)).len(), 7);
        window.press("ctrl-e", cx);
        assert!(
            !view.read(cx).panels[&PanelId::from(0)]
                .listing
                .include_subfolders
        );
        assert_eq!(view.read(cx).panel_visible(PanelId::from(0)).len(), 4);
    })
    .unwrap();
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui_kit::test]
fn subfolder_search_from_palette_focuses_filter_and_flattens_hierarchical_views(
    cx: &mut TestAppContext,
) {
    let _config = isolated_config("subfolder-search-palette");
    let dir = fixture_dir("subfolder-search-palette");
    let rows = fs::RealBackend::new().read_dir(&dir, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&dir, rows)));
    for mode in [ViewMode::Tree, ViewMode::Columns] {
        cx.update_window(window, |_, window, cx| {
            view.update(cx, |this, cx| {
                this.panel_navigate_path(PanelId::from(0), &dir, cx);
                this.panels
                    .get_mut(&PanelId::from(0))
                    .unwrap()
                    .view_options
                    .view = mode;
                this.open_overlay(Overlay::CommandPalette);
                this.pickers.palette.set_text("Search In Subfolders".into());
                this.pickers.palette_sel = this
                    .palette_items()
                    .iter()
                    .position(|(id, _)| id == "search.open")
                    .unwrap();
                window.focus(&this.pickers.palette.input.read(cx).focus_handle(cx), cx);
            });
            window.press("enter", cx);
            assert!(!view.read(cx).overlays.is(Overlay::CommandPalette));
            assert!(!view.read(cx).overlays.is(Overlay::Search));
            assert!(view.read(cx).panels[&PanelId::from(0)].view_options.view == ViewMode::Details);
            assert!(view.read(cx).panels[&PanelId::from(0)]
                .listing
                .file_filter
                .read(cx)
                .focus_handle(cx)
                .is_focused(window));
        })
        .unwrap();
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui_kit::test]
fn columns_single_click_previews_deeper_from_preview_columns(cx: &mut TestAppContext) {
    let _config = isolated_config("columns-preview-click");
    let root = fixture_dir("columns-preview-click");
    let sub = root.join("sub");
    let deep = sub.join("deep");
    std::fs::create_dir_all(&deep).unwrap();
    std::fs::write(deep.join("leaf.txt"), "leaf").unwrap();
    let root_rows = fs::RealBackend::new().read_dir(&root, crate::fs::ListingOptions::default());
    let sub_rows = fs::RealBackend::new().read_dir(&sub, crate::fs::ListingOptions::default());
    let deep_rows = fs::RealBackend::new().read_dir(&deep, crate::fs::ListingOptions::default());
    let backend = fs::MockBackend::seeded(&root, root_rows)
        .with_directory(&sub, sub_rows)
        .with_directory(&deep, deep_rows);
    let (window, view) = tab_test_window(cx, Box::new(backend));

    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &root, cx);
            this.panel_set_view(PanelId::from(0), ViewMode::Columns, cx);
            this.active = PanelId::from(0);
            cx.notify();
        });
        window.render_frame(cx);

        // Single click the folder in the active column: its contents
        // preview as the next column.
        let root_column = view
            .read(cx)
            .panel_columns_visible_chain(PanelId::from(0), &root)
            .len()
            .saturating_sub(1);
        window.click(
            SharedString::from(format!("column-0-{root_column}-sub")),
            cx,
        );
        window.render_frame(cx);

        let chain = view
            .read(cx)
            .panel_columns_visible_chain(PanelId::from(0), &root);
        assert_eq!(
            chain.last().map(PathBuf::as_path),
            Some(sub.as_path()),
            "clicking a folder must preview its column: {chain:?}"
        );

        // Single click a folder inside that preview column: the trail
        // must stay and extend one more column.
        window.click(
            SharedString::from(format!("column-0-{}-deep", root_column + 1)),
            cx,
        );
        window.render_frame(cx);

        let chain = view
            .read(cx)
            .panel_columns_visible_chain(PanelId::from(0), &root);
        assert!(
            chain.contains(&sub),
            "focusing a preview column must keep it visible: {chain:?}"
        );
        assert_eq!(
            chain.last().map(PathBuf::as_path),
            Some(deep.as_path()),
            "clicking a folder inside a preview column must extend the preview: {chain:?}"
        );
        assert_eq!(
            view.read(cx).panels[&PanelId::from(0)]
                .current_path
                .as_deref(),
            Some(root.path()),
            "single clicks must keep the active directory unchanged"
        );
    })
    .unwrap();
    let _ = std::fs::remove_dir_all(root);
}

#[gpui_kit::test]
fn columns_preview_column_follows_clicks_with_keyboard(cx: &mut TestAppContext) {
    let _config = isolated_config("columns-preview-keyboard");
    let root = fixture_dir("columns-preview-keyboard");
    let sub = root.join("sub");
    let deep = sub.join("deep");
    std::fs::create_dir_all(&deep).unwrap();
    std::fs::write(deep.join("leaf-a.txt"), "a").unwrap();
    std::fs::write(deep.join("leaf-b.txt"), "b").unwrap();
    let root_rows = fs::RealBackend::new().read_dir(&root, crate::fs::ListingOptions::default());
    let sub_rows = fs::RealBackend::new().read_dir(&sub, crate::fs::ListingOptions::default());
    let deep_rows = fs::RealBackend::new().read_dir(&deep, crate::fs::ListingOptions::default());
    let backend = fs::MockBackend::seeded(&root, root_rows)
        .with_directory(&sub, sub_rows)
        .with_directory(&deep, deep_rows);
    let (window, view) = tab_test_window(cx, Box::new(backend));

    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &root, cx);
            this.panel_set_view(PanelId::from(0), ViewMode::Columns, cx);
            window.focus(&this.chrome.focus_handle, cx);
            this.active = PanelId::from(0);
            cx.notify();
        });
        window.render_frame(cx);

        let root_column = view
            .read(cx)
            .panel_columns_visible_chain(PanelId::from(0), &root)
            .len()
            .saturating_sub(1);
        window.click(
            SharedString::from(format!("column-0-{root_column}-sub")),
            cx,
        );
        window.click(
            SharedString::from(format!("column-0-{}-deep", root_column + 1)),
            cx,
        );
        // Clicking a file keeps the trail and focuses the deep column.
        window.click(
            SharedString::from(format!("column-0-{}-leaf-a.txt", root_column + 2)),
            cx,
        );
        window.render_frame(cx);

        let chain = view
            .read(cx)
            .panel_columns_visible_chain(PanelId::from(0), &root);
        assert!(
            chain.contains(&sub) && chain.contains(&deep),
            "selecting a file in the deep column must keep the trail: {chain:?}"
        );
        assert_eq!(
            view.read(cx).panels[&PanelId::from(0)]
                .selection
                .native_paths()
                .into_iter()
                .collect::<HashSet<_>>(),
            HashSet::from([deep.join("leaf-a.txt")]),
            "the file selection must focus the deep column"
        );

        // Down moves within the focused preview column, not elsewhere.
        window.press("down", cx);
        assert_eq!(
            view.read(cx).panels[&PanelId::from(0)]
                .selection
                .native_paths()
                .into_iter()
                .collect::<HashSet<_>>(),
            HashSet::from([deep.join("leaf-b.txt")]),
            "keyboard selection must follow the focused preview column"
        );

        // Right (enter) from the focused folder advances the active
        // directory and selects the first visible child.
        window.click(
            SharedString::from(format!("column-0-{}-deep", root_column + 1)),
            cx,
        );
        window.press("right", cx);
        assert_eq!(
            view.read(cx).panels[&PanelId::from(0)]
                .current_path
                .as_deref(),
            Some(deep.as_path()),
            "Right must enter the folder focused in the preview column"
        );
        let selection = view.read(cx).panels[&PanelId::from(0)]
            .selection
            .native_paths()
            .into_iter()
            .collect::<HashSet<_>>();
        assert!(selection.iter().all(|path| path.starts_with(&deep)));
        assert!(!selection.is_empty(), "the first child must be selected");
    })
    .unwrap();
    let _ = std::fs::remove_dir_all(root);
}

#[gpui_kit::test]
fn missing_goto_target_keeps_the_active_tab_location(cx: &mut TestAppContext) {
    let _config = isolated_config("goto-missing-target");
    let dir = fixture_dir("goto-missing-target");
    let rows = fs::RealBackend::new().read_dir(&dir, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&dir, rows)));
    cx.update_window(window, |_, _, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &dir, cx);
            let panel = &this.panels[&PanelId::from(0)];
            let source_location = panel.current.clone();
            let source_tab = panel.tabs.id(panel.active_tab);
            let missing = dir.join("missing-child");
            let result = std::fs::metadata(&missing).map(|metadata| {
                if metadata.is_dir() {
                    crate::GoToTargetKind::Folder
                } else if metadata.is_file() {
                    crate::GoToTargetKind::File
                } else {
                    crate::GoToTargetKind::Other
                }
            });
            this.goto_state.confirm_generation = 7;
            this.apply_goto_result(
                PanelId::from(0),
                source_tab,
                &source_location,
                7,
                &missing,
                true,
                result,
                cx,
            );

            assert_eq!(this.active, PanelId::from(0));
            assert_eq!(this.panels.len(), 1);
            assert_eq!(this.panels[&PanelId::from(0)].current, source_location);
            assert_eq!(
                this.panels[&PanelId::from(0)]
                    .tabs
                    .id(this.panels[&PanelId::from(0)].active_tab),
                source_tab
            );

            this.goto_state.confirm_generation = 8;
            this.panel_navigate_path(PanelId::from(0), &dir.join("sub"), cx);
            let moved_location = this.panels[&PanelId::from(0)].current.clone();
            this.apply_goto_result(
                PanelId::from(0),
                source_tab,
                &source_location,
                7,
                &dir,
                false,
                Ok(crate::GoToTargetKind::Folder),
                cx,
            );
            assert_eq!(this.panels[&PanelId::from(0)].current, moved_location);
            assert_eq!(
                this.panels[&PanelId::from(0)]
                    .tabs
                    .id(this.panels[&PanelId::from(0)].active_tab),
                source_tab
            );
        });
    })
    .unwrap();
}

#[gpui_kit::test]
fn tab_search_finds_tabs_across_panels_and_keeps_the_owner_id(cx: &mut TestAppContext) {
    let _config = isolated_config("tab-search-panels");
    let first = fixture_dir("tab-search-first");
    let second = fixture_dir("tab-search-second");
    let rows = fs::RealBackend::new().read_dir(&first, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&first, rows)));
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &first, cx);
            this.split_active(PanelId::from(0), crate::SplitDir::SideBySide, window, cx);
            let second_panel = this.active;
            this.panel_navigate_path(second_panel, &second, cx);

            this.pickers.tab_switcher.reset_text();
            let all_tabs = this.tab_switcher_matches(PanelId::from(0));
            assert_eq!(all_tabs, vec![(PanelId::from(0), 0), (second_panel, 0)]);
            this.pickers
                .tab_switcher
                .set_text(second.to_string_lossy().to_lowercase());
            assert_eq!(
                this.tab_switcher_matches(PanelId::from(0)),
                vec![(second_panel, 0)]
            );
        });
    })
    .unwrap();
}

#[gpui_kit::test]
fn go_to_names_the_recycle_bin_in_words(cx: &mut TestAppContext) {
    let _config = isolated_config("goto-recycle-bin");
    let dir = fixture_dir("goto-recycle-bin");
    let rows = fs::RealBackend::new().read_dir(&dir, crate::fs::ListingOptions::default());
    let (_window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&dir, rows)));
    let labels: Vec<String> = view.update(cx, |this, _| {
        this.goto_suggestions()
            .into_iter()
            .filter(|s| s.section == Some(crate::GoToSection::Places))
            .map(|s| s.label)
            .collect()
    });
    assert!(labels.iter().any(|l| l == "Recycle Bin"), "{labels:?}");
    assert!(!labels.iter().any(|l| l.contains("$Recycle")), "{labels:?}");
}

#[gpui_kit::test]
fn server_folder_search_finds_nested_items_and_reveals_them(cx: &mut TestAppContext) {
    use std::time::{Duration, Instant};

    let _config = isolated_config("server-content-search");
    let mock = crate::portable_devices::mock::MockBackend::nextcloud();
    let root = mock.storage_root();
    let docs = mock.folder(&root, "Docs");
    let report = mock.file(&docs, "report.pdf", b"pdf");
    mock.file(&root, "notes.txt", b"notes");
    let (window, view) = tab_test_window_with_devices(
        cx,
        Box::new(fs::MockBackend::default()),
        std::sync::Arc::new(mock.clone()),
    );
    view.update(cx, |this, cx| {
        this.panel_navigate(PanelId::from(0), &root.key(), cx);
        this.search.set_text("report".to_string());
        this.ensure_search_indexed();
        let key = this.current_search_query_key();
        this.search_state.query_key = Some(key.clone());
        this.start_search_query(key);
    });

    let deadline = Instant::now() + Duration::from_secs(10);
    let found = loop {
        let found = view.update(cx, |this, _| {
            this.poll_backend();
            this.current_search_results()
                .map(|results| results.rows.clone())
                .unwrap_or_default()
                .into_iter()
                .find(|row| row.name == "report.pdf")
        });
        if let Some(row) = found {
            break row;
        }
        assert!(
            Instant::now() < deadline,
            "server search never found report.pdf"
        );
        std::thread::sleep(Duration::from_millis(5));
    };
    assert_eq!(found.path.to_string_lossy(), report.key());

    cx.update_window(window, |_, _, cx| {
        view.update(cx, |this, cx| {
            this.panel_reveal_search_result(PanelId::from(0), &found.path, false, cx);
        });
    })
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let selected = view.update(cx, |this, _| {
            this.poll_backend();
            let panel = &this.panels[&PanelId::from(0)];
            panel.current == docs.key()
                && panel
                    .selection
                    .contains(&crate::model::Location::Portable(report.clone()))
        });
        if selected {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "revealing a server search result should open its folder and select it"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[gpui_kit::test]
fn goto_search_finds_items_in_the_active_server_folder(cx: &mut TestAppContext) {
    use std::time::{Duration, Instant};

    let _config = isolated_config("server-goto-search");
    let mock = crate::portable_devices::mock::MockBackend::nextcloud();
    let root = mock.storage_root();
    let docs = mock.folder(&root, "Docs");
    let report = mock.file(&docs, "budget-report.pdf", b"pdf");
    let (window, view) = tab_test_window_with_devices(
        cx,
        Box::new(fs::MockBackend::default()),
        std::sync::Arc::new(mock.clone()),
    );
    view.update(cx, |this, cx| {
        this.panel_navigate(PanelId::from(0), &root.key(), cx);
        this.goto_state.query.set_text("budget".to_string());
    });

    let deadline = Instant::now() + Duration::from_secs(10);
    let suggestion = loop {
        let suggestion = view.update(cx, |this, _| {
            this.poll_backend();
            this.goto_suggestions()
                .into_iter()
                .find(|suggestion| suggestion.label == "budget-report.pdf")
        });
        if let Some(suggestion) = suggestion {
            break suggestion;
        }
        assert!(
            Instant::now() < deadline,
            "Go-To search never suggested a file in the server folder"
        );
        std::thread::sleep(Duration::from_millis(5));
    };
    assert_eq!(suggestion.path, report.key());
    assert_eq!(suggestion.detail, "Home cloud/Internal shared storage/Docs");

    // Enter without moving the selection uses the fallback path in
    // goto_confirm; it must still activate a portable result.
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.goto_state.query.set_text("budget".to_string());
            this.goto_state.selection_active = false;
            this.goto_confirm(false, window, cx);
        });
    })
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let selected = view.update(cx, |this, _| {
            this.poll_backend();
            let panel = &this.panels[&PanelId::from(0)];
            panel.current == docs.key()
                && panel
                    .selection
                    .contains(&crate::model::Location::Portable(report.clone()))
        });
        if selected {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "Go-To Enter should reveal the server file"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[gpui_kit::test]
fn search_open_action_works_on_a_server_panel(cx: &mut TestAppContext) {
    let _config = isolated_config("server-search-open-action");
    let mock = crate::portable_devices::mock::MockBackend::nextcloud();
    let root = mock.storage_root();
    mock.file(&root, "report.txt", b"report");
    let (window, view) = tab_test_window_with_devices(
        cx,
        Box::new(fs::MockBackend::default()),
        std::sync::Arc::new(mock.clone()),
    );
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate(PanelId::from(0), &root.key(), cx);
            this.run_action("search.open", window, cx);
        });
        window.render_frame(cx);
        let view = view.read(cx);
        assert!(
            view.overlays.is(Overlay::Search),
            "search.open must open search instead of doing nothing on a server panel"
        );
        assert!(view
            .search
            .input
            .read(cx)
            .focus_handle(cx)
            .is_focused(window));
    })
    .unwrap();
}

#[gpui_kit::test]
fn revealing_a_server_file_late_in_a_large_listing_keeps_its_pending_selection(
    cx: &mut TestAppContext,
) {
    use std::time::{Duration, Instant};

    let _config = isolated_config("server-reveal-large");
    let mock = crate::portable_devices::mock::MockBackend::nextcloud();
    let root = mock.storage_root();
    let folder = mock.folder(&root, "Large");
    for index in 0..505 {
        mock.file(&folder, &format!("item-{index:03}.txt"), b"x");
    }
    let target = mock.file(&folder, "zz-target.txt", b"target");
    let (window, view) = tab_test_window_with_devices(
        cx,
        Box::new(fs::MockBackend::default()),
        std::sync::Arc::new(mock.clone()),
    );
    cx.update_window(window, |_, _, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate(PanelId::from(0), &root.key(), cx);
            this.poll_backend();
            this.panel_reveal_portable_item(PanelId::from(0), &target, false, cx);
        });
    })
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let selected = view.update(cx, |this, _| {
            this.poll_backend();
            let panel = &this.panels[&PanelId::from(0)];
            panel.current == folder.key()
                && panel
                    .selection
                    .contains(&crate::model::Location::Portable(target.clone()))
        });
        if selected {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "a file in the second listing chunk should still be revealed"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

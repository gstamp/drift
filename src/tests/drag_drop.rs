use super::*;
use crate::panels::PanelId;
use crate::EntryView;

#[cfg(debug_assertions)]
#[test]
fn verification_instance_switch_is_removed_without_dropping_launch_args() {
    let mut args = vec![
        std::ffi::OsString::from("--shell-open"),
        std::ffi::OsString::from("--verification-instance"),
        std::ffi::OsString::from(r"C:\Verification"),
    ];

    assert!(crate::extract_verification_instance_arg(&mut args));
    assert_eq!(
        args,
        [
            std::ffi::OsString::from("--shell-open"),
            std::ffi::OsString::from(r"C:\Verification"),
        ]
    );
    assert!(!crate::extract_verification_instance_arg(&mut args));
}

#[gpui_kit::test]
fn external_file_drop_honors_modifiers_and_leave_cancels(cx: &mut TestAppContext) {
    use gpui_kit::{ExternalPaths, FileDropEvent, Modifiers, ModifiersChangedEvent, PlatformInput};
    let _config = isolated_config("external-drop");
    let root = fixture_dir("external-drop");
    let target = root.join("target");
    std::fs::create_dir(&target).unwrap();
    let (handle, view) = tab_test_window(cx, Box::new(fs::MockBackend::default()));
    for (name, modifiers, submit, moved) in [
        (
            "copy.txt",
            Modifiers {
                control: true,
                ..Default::default()
            },
            true,
            false,
        ),
        (
            "move.txt",
            Modifiers {
                shift: true,
                ..Default::default()
            },
            true,
            true,
        ),
        (
            "both.txt",
            Modifiers {
                control: true,
                shift: true,
                ..Default::default()
            },
            true,
            false,
        ),
        (
            "link.txt",
            Modifiers {
                alt: true,
                shift: true,
                ..Default::default()
            },
            true,
            false,
        ),
        (
            "cancel.txt",
            Modifiers {
                shift: true,
                ..Default::default()
            },
            false,
            false,
        ),
    ] {
        let source = root.join(name);
        std::fs::write(&source, name).unwrap();
        cx.update_window(handle, |_, window, cx| {
            view.update(cx, |this, cx| {
                this.panel_navigate_path(PanelId::from(0), &target, cx)
            });
            window.render_frame(cx);
            let bounds = view.read(cx).list_viewport_bounds.borrow()[&PanelId::from(0)];
            let position = point(px(bounds.0 + bounds.2 * 0.5), px(bounds.1 + bounds.3 * 0.5));
            // OLE forwards the key state immediately before each file-drop event.
            window.dispatch_event(
                PlatformInput::ModifiersChanged(ModifiersChangedEvent {
                    modifiers,
                    capslock: Default::default(),
                }),
                cx,
            );
            window.dispatch_event(
                PlatformInput::FileDrop(FileDropEvent::Entered {
                    position,
                    paths: ExternalPaths(vec![source.clone()].into()),
                }),
                cx,
            );
            window.render_frame(cx);
            window.dispatch_event(
                PlatformInput::FileDrop(if submit {
                    FileDropEvent::Submit { position }
                } else {
                    FileDropEvent::Exited
                }),
                cx,
            );
        })
        .unwrap();
        if submit {
            let complete = cx.update(|cx| {
                view.read(cx)
                    .operations_hub
                    .rx
                    .recv_timeout(std::time::Duration::from_secs(30))
                    .unwrap()
            });
            assert_eq!(source.exists(), !moved);
            if modifiers.alt {
                // Alt wins over Shift: a shortcut, and the source stays.
                assert!(target.join("link.lnk").exists());
                assert!(!target.join(name).exists());
                assert_eq!(complete.message, "Created shortcuts for 1 item");
            } else {
                assert_eq!(std::fs::read_to_string(target.join(name)).unwrap(), name);
                assert!(
                    complete
                        .message
                        .starts_with(if moved { "Moved 1" } else { "Copied 1" }),
                    "{}",
                    complete.message
                );
            }
            cx.update_window(handle, |_, _, cx| {
                view.update(cx, |this, _| this.apply_operation_completion(complete));
            })
            .unwrap();
        } else {
            assert!(source.exists());
            assert!(!target.join(name).exists());
            cx.update(|cx| assert!(!view.read(cx).operations_hub.pending));
        }
    }
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn drag_modifiers_override_the_source_default() {
    use crate::drag_cue::DropEffect;
    let keys = |control, shift, alt| gpui_kit::Modifiers {
        control,
        shift,
        alt,
        ..Default::default()
    };
    let internal = fs::TransferMode::Move;
    let external = fs::TransferMode::Copy;
    assert_eq!(
        drag_effect(keys(false, false, false), internal),
        DropEffect::Move
    );
    assert_eq!(
        drag_effect(keys(false, false, false), external),
        DropEffect::Copy
    );
    assert_eq!(
        drag_effect(keys(true, false, false), internal),
        DropEffect::Copy
    );
    assert_eq!(
        drag_effect(keys(false, true, false), external),
        DropEffect::Move
    );
    // Ctrl wins over Shift; Alt wins over both.
    assert_eq!(
        drag_effect(keys(true, true, false), internal),
        DropEffect::Copy
    );
    assert_eq!(
        drag_effect(keys(true, true, true), external),
        DropEffect::Shortcut
    );
}

/// Every panel background must accept an internal file drag as a drop onto
/// that panel's directory; the tree and columns backgrounds previously only
/// registered external-drop handlers, so those drops silently did nothing.
#[gpui_kit::test]
fn internal_file_drop_on_tree_and_columns_backgrounds_uses_the_panel_directory(
    cx: &mut TestAppContext,
) {
    let _config = isolated_config("internal-drop-backgrounds");
    let root = fixture_dir("internal-drop-backgrounds");
    let source = root.join("source");
    std::fs::create_dir(&source).unwrap();
    std::fs::write(source.join("a.txt"), "alpha\nbeta\n").unwrap();
    let target = root.join("target");
    std::fs::create_dir(&target).unwrap();
    let rows = fs::RealBackend::new().read_dir(&source, crate::fs::ListingOptions::default());
    let (handle, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&source, rows)));
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panels
                .get_mut(&PanelId::from(0))
                .unwrap()
                .view_options
                .view = ViewMode::Details;
            this.panel_navigate_path(PanelId::from(0), &source, cx);
            this.split_active(PanelId::from(0), crate::SplitDir::SideBySide, window, cx);
            assert_eq!(
                this.active,
                PanelId::from(1),
                "the split must create a second panel"
            );
            this.panel_navigate_path(PanelId::from(1), &target, cx);
        });
    })
    .unwrap();
    for (label, mode) in [("tree", ViewMode::Tree), ("columns", ViewMode::Columns)] {
        cx.update_window(handle, |_, window, cx| {
            view.update(cx, |this, _| {
                this.panels
                    .get_mut(&PanelId::from(1))
                    .unwrap()
                    .view_options
                    .view = mode;
            });
            window.render_frame(cx);
            let from = window.find("p0-row-0").bounds().center();
            // `p{id}-content-background` is the panel's content wrapper, so a
            // point inside it that no row covers is the panel background.
            let background = window.find("p1-content-background").bounds();
            let to = match mode {
                ViewMode::Tree => point(background.center().x, background.bottom() - px(20.0)),
                _ => point(background.right() - px(30.0), background.center().y),
            };
            window.drag(from, to, cx);
        })
        .unwrap();
        let complete = cx.update(|cx| {
            view.read(cx)
                .operations_hub
                .rx
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap()
        });
        assert_eq!(complete.message, "Moved 1 item", "{label} background");
        assert!(!source.join("a.txt").exists(), "{label} background");
        assert_eq!(
            std::fs::read_to_string(target.join("a.txt")).unwrap(),
            "alpha\nbeta\n",
            "{label} background"
        );
        std::fs::rename(target.join("a.txt"), source.join("a.txt")).unwrap();
        cx.update(|cx| {
            view.update(cx, |this, _| this.apply_operation_completion(complete));
        });
    }
    let _ = std::fs::remove_dir_all(root);
}

#[gpui_kit::test]
fn internal_drag_cue_follows_modifiers_and_matches_the_drop(cx: &mut TestAppContext) {
    use gpui_kit::{
        ModifiersChangedEvent, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput,
    };
    let _config = isolated_config("internal-drag-cue");
    let root = fixture_dir("internal-drag-cue");
    let source = root.join("source");
    std::fs::create_dir(&source).unwrap();
    let target = root.join("target");
    std::fs::create_dir(&target).unwrap();
    let rows_for = |name: &str| {
        std::fs::write(source.join(name), name).unwrap();
        fs::RealBackend::new().read_dir(&source, crate::fs::ListingOptions::default())
    };
    let rows = rows_for("a.txt");
    let (handle, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&source, rows)));
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panels
                .get_mut(&PanelId::from(0))
                .unwrap()
                .view_options
                .view = ViewMode::Details;
            this.panel_navigate_path(PanelId::from(0), &source, cx);
            this.split_active(PanelId::from(0), crate::SplitDir::SideBySide, window, cx);
            this.panel_navigate_path(PanelId::from(1), &target, cx);
        });
    })
    .unwrap();
    let keys = |control, alt| gpui_kit::Modifiers {
        control,
        alt,
        ..Default::default()
    };
    // Each pass drags a.txt over the other panel, changes the held keys
    // mid-drag, and drops with them: the hint must change before release,
    // and the operation that runs must be the one the hint named.
    for (held, expected_hint, expected_message) in [
        (
            keys(true, false),
            "Drop to copy 1 item · Shift to move · Alt for shortcuts",
            "Copied 1 item",
        ),
        (
            keys(false, true),
            "Drop to create shortcuts to 1 item · Ctrl to copy · Shift to move",
            "Created shortcuts for 1 item",
        ),
    ] {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let from = window.find("p0-row-0").bounds().center();
            let to = window.find("p1-content-background").bounds().center();
            let moved = |position, window: &mut Window, cx: &mut App| {
                window.dispatch_event(
                    MouseMoveEvent {
                        position,
                        pressed_button: Some(MouseButton::Left),
                        modifiers: Default::default(),
                    }
                    .to_platform_input(),
                    cx,
                );
                window.render_frame(cx);
            };
            window.dispatch_event(
                MouseDownEvent {
                    button: MouseButton::Left,
                    position: from,
                    modifiers: Default::default(),
                    click_count: 1,
                    first_mouse: false,
                }
                .to_platform_input(),
                cx,
            );
            window.render_frame(cx);
            for step in 1..=8 {
                let fraction = step as f32 / 8.0;
                moved(
                    point(
                        from.x + (to.x - from.x) * fraction,
                        from.y + (to.y - from.y) * fraction,
                    ),
                    window,
                    cx,
                );
            }
            assert!(window.try_find("file-drag-ghost").is_some());
            let hint = |window: &Window, cx: &App| {
                view.read(cx)
                    .panel_drag_hint(PanelId::from(1), window.modifiers())
            };
            assert_eq!(
                hint(window, cx).as_deref(),
                Some("Drop to move 1 item · Ctrl to copy · Alt for shortcuts"),
                "with no modifier, an internal drag moves"
            );
            assert_eq!(
                view.read(cx)
                    .panel_drag_hint(PanelId::from(0), window.modifiers()),
                None
            );
            window.dispatch_event(
                PlatformInput::ModifiersChanged(ModifiersChangedEvent {
                    modifiers: held,
                    capslock: Default::default(),
                }),
                cx,
            );
            window.render_frame(cx);
            assert_eq!(hint(window, cx).as_deref(), Some(expected_hint));
            window.dispatch_event(
                MouseUpEvent {
                    button: MouseButton::Left,
                    position: to,
                    modifiers: held,
                    click_count: 1,
                }
                .to_platform_input(),
                cx,
            );
            window.render_frame(cx);
            assert!(
                view.read(cx).gestures.drag_cue.is_none(),
                "the cue ends with the drag"
            );
            assert!(window.try_find("file-drag-ghost").is_none());
        })
        .unwrap();
        let complete = cx.update(|cx| {
            view.read(cx)
                .operations_hub
                .rx
                .recv_timeout(std::time::Duration::from_secs(30))
                .unwrap()
        });
        assert_eq!(complete.message, expected_message);
        assert!(
            source.join("a.txt").exists(),
            "neither effect removes the source"
        );
        cx.update(|cx| {
            view.update(cx, |this, _| this.apply_operation_completion(complete));
        });
    }
    assert_eq!(
        std::fs::read_to_string(target.join("a.txt")).unwrap(),
        "a.txt"
    );
    assert!(target.join("a.lnk").exists(), "Alt created a shortcut");
    let _ = std::fs::remove_dir_all(root);
}

#[gpui_kit::test]
fn right_drag_opens_a_drop_menu_and_runs_the_chosen_effect(cx: &mut TestAppContext) {
    let _config = isolated_config("right-drag-menu");
    let root = fixture_dir("right-drag-menu");
    let source = root.join("source");
    std::fs::create_dir(&source).unwrap();
    std::fs::write(source.join("a.txt"), "a").unwrap();
    let target = root.join("target");
    std::fs::create_dir(&target).unwrap();
    let rows = fs::RealBackend::new().read_dir(&source, crate::fs::ListingOptions::default());
    let (handle, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&source, rows)));
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panels
                .get_mut(&PanelId::from(0))
                .unwrap()
                .view_options
                .view = ViewMode::Details;
            this.panel_navigate_path(PanelId::from(0), &source, cx);
            this.split_active(PanelId::from(0), crate::SplitDir::SideBySide, window, cx);
            this.panel_navigate_path(PanelId::from(1), &target, cx);
        });
    })
    .unwrap();

    // Cancel and Escape leave everything as it was.
    for choice in ["drop-menu-cancel", "escape"] {
        right_drag_to_other_panel(cx, handle, &view, choice);
        cx.update(|cx| assert!(!view.read(cx).operations_hub.pending, "{choice}"));
        assert!(!target.join("a.txt").exists(), "{choice}");
    }

    // Copy here copies even though a left drag would have moved.
    right_drag_to_other_panel(cx, handle, &view, "drop-menu-copy");
    let complete = cx.update(|cx| {
        view.read(cx)
            .operations_hub
            .rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap()
    });
    assert_eq!(complete.message, "Copied 1 item");
    assert!(source.join("a.txt").exists());
    assert!(target.join("a.txt").exists());
    cx.update(|cx| view.update(cx, |this, _| this.apply_operation_completion(complete)));

    // A right click without movement still opens the item context menu.
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.right_click("p0-row-0", cx);
        window.render_frame(cx);
        assert!(view.read(cx).overlays.is(Overlay::ContextMenu));
        assert!(window.try_find("drop-menu").is_none());
    })
    .unwrap();
    let _ = std::fs::remove_dir_all(root);
}

#[gpui_kit::test]
fn right_button_drop_from_another_app_asks_before_transferring(cx: &mut TestAppContext) {
    use gpui_kit::{ExternalPaths, FileDropEvent, PlatformInput};
    let _config = isolated_config("external-right-drop");
    let root = fixture_dir("external-right-drop");
    let target = root.join("target");
    std::fs::create_dir(&target).unwrap();
    let source = root.join("incoming.txt");
    std::fs::write(&source, "incoming").unwrap();
    let (handle, view) = tab_test_window(cx, Box::new(fs::MockBackend::default()));
    // OLE's DragEnter records the right button before GPUI sees the drag.
    gpui_windows::simulate_right_button_file_drag(true);
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &target, cx)
        });
        window.render_frame(cx);
        let bounds = view.read(cx).list_viewport_bounds.borrow()[&PanelId::from(0)];
        let position = point(px(bounds.0 + bounds.2 * 0.5), px(bounds.1 + bounds.3 * 0.5));
        window.dispatch_event(
            PlatformInput::FileDrop(FileDropEvent::Entered {
                position,
                paths: ExternalPaths(vec![source.clone()].into()),
            }),
            cx,
        );
        window.render_frame(cx);
        assert_eq!(
            view.read(cx)
                .panel_drag_hint(PanelId::from(0), window.modifiers())
                .as_deref(),
            Some("Release to choose what to do with 1 item: move, copy or create shortcuts")
        );
        window.dispatch_event(
            PlatformInput::FileDrop(FileDropEvent::Submit { position }),
            cx,
        );
        window.render_frame(cx);
        assert!(
            window.try_find("drop-menu").is_some(),
            "the drop asks first"
        );
        assert!(!target.join("incoming.txt").exists());
        window.click("drop-menu-move", cx);
    })
    .unwrap();
    gpui_windows::simulate_right_button_file_drag(false);
    let complete = cx.update(|cx| {
        view.read(cx)
            .operations_hub
            .rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap()
    });
    assert_eq!(complete.message, "Moved 1 item");
    assert!(!source.exists());
    assert_eq!(
        std::fs::read_to_string(target.join("incoming.txt")).unwrap(),
        "incoming"
    );
    let _ = std::fs::remove_dir_all(root);
}

#[gpui_kit::test]
fn breadcrumb_segments_accept_file_drops(cx: &mut TestAppContext) {
    use gpui_kit::{MouseDownEvent, MouseMoveEvent, MouseUpEvent};
    let _config = isolated_config("breadcrumb-drop");
    let root = fixture_dir("breadcrumb-drop");
    let source = root.join("source");
    std::fs::create_dir(&source).unwrap();
    std::fs::write(source.join("a-crumb-move.txt"), "move").unwrap();
    std::fs::write(source.join("b-crumb-copy.txt"), "copy").unwrap();
    let rows = fs::RealBackend::new().read_dir(&source, crate::fs::ListingOptions::default());
    let (handle, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&source, rows)));
    let parent_crumb = cx
        .update_window(handle, |_, _, cx| {
            view.update(cx, |this, cx| {
                this.panels
                    .get_mut(&PanelId::from(0))
                    .unwrap()
                    .view_options
                    .view = ViewMode::Details;
                this.panel_navigate_path(PanelId::from(0), &source, cx);
                let crumbs = this.panels[&PanelId::from(0)].crumbs();
                let index = crumbs
                    .iter()
                    .position(|key| std::path::Path::new(key) == root.path())
                    .expect("the parent folder has a breadcrumb");
                SharedString::from(format!("p0-crumb-{index}"))
            })
        })
        .unwrap();

    // A left drag onto the parent's segment moves the file up a level.
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let from = window.find("p0-row-0").bounds().center();
        let to = window.find(parent_crumb.clone()).bounds().center();
        window.drag(from, to, cx);
    })
    .unwrap();
    let complete = cx.update(|cx| {
        view.read(cx)
            .operations_hub
            .rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap()
    });
    assert_eq!(complete.message, "Moved 1 item");
    assert!(root.join("a-crumb-move.txt").exists() && !source.join("a-crumb-move.txt").exists());
    cx.update(|cx| view.update(cx, |this, _| this.apply_operation_completion(complete)));

    // A right drag onto it asks first; Copy here copies.
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &source, cx)
        });
        window.render_frame(cx);
        // The test listing is a fixed snapshot, so find the row by name.
        let row = view
            .read(cx)
            .panel_visible(PanelId::from(0))
            .into_iter()
            .position(|(_, entry)| entry.view.name.as_ref() == "b-crumb-copy.txt")
            .unwrap();
        let from = window
            .find(SharedString::from(format!("p0-row-{row}")))
            .bounds()
            .center();
        let to = window.find(parent_crumb.clone()).bounds().center();
        window.dispatch_event(
            MouseDownEvent {
                button: MouseButton::Right,
                position: from,
                modifiers: Default::default(),
                click_count: 1,
                first_mouse: false,
            }
            .to_platform_input(),
            cx,
        );
        window.render_frame(cx);
        for step in 0..=8 {
            let fraction = step as f32 / 8.0;
            window.dispatch_event(
                MouseMoveEvent {
                    position: point(
                        from.x + (to.x - from.x) * fraction,
                        from.y + (to.y - from.y) * fraction,
                    ),
                    pressed_button: Some(MouseButton::Right),
                    modifiers: Default::default(),
                }
                .to_platform_input(),
                cx,
            );
            window.render_frame(cx);
        }
        window.dispatch_event(
            MouseUpEvent {
                button: MouseButton::Right,
                position: to,
                modifiers: Default::default(),
                click_count: 1,
            }
            .to_platform_input(),
            cx,
        );
        window.render_frame(cx);
        assert!(
            !view.read(cx).overlays.is(Overlay::ContextMenu),
            "no breadcrumb path menu after a drag"
        );
        window.click("drop-menu-copy", cx);
    })
    .unwrap();
    let complete = cx.update(|cx| {
        view.read(cx)
            .operations_hub
            .rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap()
    });
    assert_eq!(complete.message, "Copied 1 item");
    assert!(root.join("b-crumb-copy.txt").exists() && source.join("b-crumb-copy.txt").exists());
    let _ = std::fs::remove_dir_all(root);
}

#[gpui_kit::test]
fn prompts_open_as_centred_dialogs_and_the_backdrop_cancels(cx: &mut TestAppContext) {
    let _config = isolated_config("modal-prompts");
    let root = fixture_dir("modal-prompts");
    let listing = || {
        let mut names: Vec<_> = std::fs::read_dir(&root)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        names.sort();
        names
    };
    let before = listing();
    let rows = fs::RealBackend::new().read_dir(&root, crate::fs::ListingOptions::default());
    let (handle, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&root, rows)));
    for (action, card) in [
        ("file.new-folder", "name-dialog"),
        ("rename.batch", "batch-rename-dialog"),
        ("search.fuzzy", "search-dialog"),
    ] {
        cx.update_window(handle, |_, window, cx| {
            view.update(cx, |this, cx| {
                this.panel_navigate_path(PanelId::from(0), &root, cx);
                this.set_panel_selection(PanelId::from(0), &[0], None);
                this.run_action(action, window, cx);
            });
            window.render_frame(cx);
            if action == "file.new-folder" {
                // The suggested name starts selected, so typing replaces it.
                window.input("Reports", cx);
                window.render_frame(cx);
                assert_eq!(
                    view.read(cx).rename.name.input.read(cx).value().as_ref(),
                    "Reports"
                );
            }
            let workspace = window.find("main-workspace").bounds();
            let dialog = window.find(card).bounds();
            // Centred over the workspace, not docked along its bottom edge.
            let centre_offset = (dialog.center().y - workspace.center().y).abs();
            assert!(
                centre_offset < px(2.0),
                "{card} is off centre by {centre_offset:?}"
            );
            assert!(dialog.bottom() < workspace.bottom() - px(20.0), "{card}");
            // A click on the dimmed area outside the dialog cancels it.
            let outside = point(workspace.left() + px(8.0), workspace.top() + px(8.0));
            let backdrop = SharedString::from(format!("{card}-backdrop"));
            let origin = window.find(backdrop.clone()).bounds().origin;
            window.click_at(backdrop, outside - origin, cx);
            window.render_frame(cx);
            assert!(window.try_find(card).is_none(), "{card} stays open");
            let this = view.read(cx);
            assert!(
                !this.overlays.is(Overlay::NamePrompt)
                    && !this.overlays.is(Overlay::Rename)
                    && !this.overlays.is(Overlay::Search)
            );
        })
        .unwrap();
    }
    assert_eq!(listing(), before, "cancel created nothing");
    let _ = std::fs::remove_dir_all(root);
}

#[gpui_kit::test]
fn resting_a_drag_on_a_folder_opens_it(cx: &mut TestAppContext) {
    use gpui_kit::{MouseDownEvent, MouseMoveEvent, MouseUpEvent};
    let _config = isolated_config("spring-folders");
    let root = fixture_dir("spring-folders");
    let source = root.join("source");
    std::fs::create_dir(&source).unwrap();
    std::fs::write(source.join("spring.txt"), "spring").unwrap();
    let target = root.join("target");
    std::fs::create_dir_all(target.join("inner")).unwrap();
    let mut real = fs::RealBackend::new();
    let backend = fs::MockBackend::seeded(
        &source,
        real.read_dir(&source, crate::fs::ListingOptions::default()),
    )
    .with_directory(
        &target,
        real.read_dir(&target, crate::fs::ListingOptions::default()),
    )
    .with_directory(&target.join("inner"), Vec::new());
    let (handle, view) = tab_test_window(cx, Box::new(backend));
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panels
                .get_mut(&PanelId::from(0))
                .unwrap()
                .view_options
                .view = ViewMode::Details;
            this.panel_navigate_path(PanelId::from(0), &source, cx);
            this.split_active(PanelId::from(0), crate::SplitDir::SideBySide, window, cx);
            this.panels
                .get_mut(&PanelId::from(1))
                .unwrap()
                .view_options
                .view = ViewMode::Details;
            this.panel_navigate_path(PanelId::from(1), &target, cx);
        });
    })
    .unwrap();
    let pointer = |window: &mut Window, cx: &mut App, position, button| {
        window.dispatch_event(
            MouseMoveEvent {
                position,
                pressed_button: button,
                modifiers: Default::default(),
            }
            .to_platform_input(),
            cx,
        );
        window.render_frame(cx);
    };
    // Drag spring.txt over the "inner" folder in panel 1 and hold it there.
    let inner_row = cx
        .update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let from = window.find("p0-row-0").bounds().center();
            let to = window.find("p1-row-0").bounds().center();
            window.dispatch_event(
                MouseDownEvent {
                    button: MouseButton::Left,
                    position: from,
                    modifiers: Default::default(),
                    click_count: 1,
                    first_mouse: false,
                }
                .to_platform_input(),
                cx,
            );
            window.render_frame(cx);
            for step in 1..=8 {
                let fraction = step as f32 / 8.0;
                pointer(
                    window,
                    cx,
                    point(
                        from.x + (to.x - from.x) * fraction,
                        from.y + (to.y - from.y) * fraction,
                    ),
                    Some(MouseButton::Left),
                );
            }
            to
        })
        .unwrap();
    // Not yet: a passing drag must not open folders.
    cx.executor()
        .advance_clock(crate::spring_folders::SPRING_DELAY / 2);
    cx.run_until_parked();
    cx.update(|cx| {
        assert_eq!(
            view.read(cx).panels[&PanelId::from(1)]
                .current_path
                .as_deref(),
            Some(target.as_path())
        );
    });
    cx.executor()
        .advance_clock(crate::spring_folders::SPRING_DELAY);
    cx.run_until_parked();
    let inner = target.join("inner");
    cx.update(|cx| {
        assert_eq!(
            view.read(cx).panels[&PanelId::from(1)]
                .current_path
                .as_deref(),
            Some(inner.as_path()),
            "resting on a folder opens it"
        );
    });
    // The drag is still live: dropping on the opened folder's background
    // moves the file into it.
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let drop_at = window.find("p1-content-background").bounds().center();
        pointer(window, cx, drop_at, Some(MouseButton::Left));
        let _ = inner_row;
        window.dispatch_event(
            MouseUpEvent {
                button: MouseButton::Left,
                position: drop_at,
                modifiers: Default::default(),
                click_count: 1,
            }
            .to_platform_input(),
            cx,
        );
        window.render_frame(cx);
    })
    .unwrap();
    let complete = cx.update(|cx| {
        view.read(cx)
            .operations_hub
            .rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap()
    });
    assert_eq!(complete.message, "Moved 1 item");
    assert!(inner.join("spring.txt").exists());
    cx.update(|cx| view.update(cx, |this, _| this.apply_operation_completion(complete)));

    // A dragged folder resting on its own row does not open.
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(1), &target, cx)
        });
        window.render_frame(cx);
        let from = window.find("p1-row-0").bounds().center();
        window.dispatch_event(
            MouseDownEvent {
                button: MouseButton::Left,
                position: from,
                modifiers: Default::default(),
                click_count: 1,
                first_mouse: false,
            }
            .to_platform_input(),
            cx,
        );
        window.render_frame(cx);
        for dx in [12.0, 24.0, 12.0, 2.0] {
            pointer(
                window,
                cx,
                point(from.x + px(dx), from.y),
                Some(MouseButton::Left),
            );
        }
    })
    .unwrap();
    cx.executor()
        .advance_clock(crate::spring_folders::SPRING_DELAY * 2);
    cx.run_until_parked();
    cx.update(|cx| {
        assert_eq!(
            view.read(cx).panels[&PanelId::from(1)]
                .current_path
                .as_deref(),
            Some(target.as_path())
        );
    });
    let _ = std::fs::remove_dir_all(root);
}

#[gpui_kit::test]
fn dragged_tab_moves_between_panels(cx: &mut TestAppContext) {
    let _cfgdir = isolated_config("drag");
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
                v
            })
            .unwrap();
        (window.into(), view_opt.unwrap())
    });
    // Split panel 0 side by side, then move its only tab to panel 1.
    cx.update_window(window, |_, window: &mut Window, cx: &mut App| {
        view.update(cx, |this, cx| {
            this.split_active(
                PanelId::from(0),
                crate::panels::SplitDir::SideBySide,
                window,
                cx,
            )
        });
    })
    .unwrap();
    let leaves = view.read_with(cx, |v, _| {
        let mut ids = Vec::new();
        v.tree.leaf_ids(&mut ids);
        ids
    });
    assert_eq!(leaves, vec![PanelId::from(0), PanelId::from(1)]);
    cx.update_window(window, |_, _window: &mut Window, cx: &mut App| {
        view.update(cx, |this, cx| {
            this.move_tab(PanelId::from(0), 0, PanelId::from(1), _window, cx)
        });
    })
    .unwrap();
    // Panel 0 lost its last tab, so it closed; panel 1 holds both tabs.
    let (gone, count) = view.read_with(cx, |v, _| {
        (
            !v.panels.contains_key(&PanelId::from(0)),
            v.panels.get(&PanelId::from(1)).map(|p| p.tabs.len()),
        )
    });
    assert!(gone, "empty source panel closes");
    assert_eq!(count, Some(2));
    assert!(gone, "empty source panel closes");
    assert_eq!(count, Some(2));
}

#[gpui_kit::test]
fn list_view_left_right_move_between_columns(cx: &mut TestAppContext) {
    let _config = isolated_config("list-arrows");
    let root = fixture_dir("list-arrows");
    let template = fs::RealBackend::new()
        .read_dir(&root, crate::fs::ListingOptions::default())
        .into_iter()
        .find(|entry| !entry.is_folder)
        .unwrap();
    let rows = (0..120)
        .map(|index| FileEntry {
            view: EntryView {
                name: format!("file{index:03}.txt").into(),
                ..template.view.clone()
            },
            ..template.clone()
        })
        .collect();
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&root, rows)));
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &root, cx);
            this.panel_set_view(PanelId::from(0), ViewMode::List, cx);
        });
        window.render_frame(cx);
        window.render_frame(cx);
        let stride = {
            let app = view.read(cx);
            (app.panels[&PanelId::from(0)].content_height / app.panel_row_height(PanelId::from(0)))
                .floor()
                .max(1.0) as usize
        };
        assert!(stride > 0 && stride < 120, "unexpected stride {stride}");
        window.focus(&view.read(cx).chrome.focus_handle.clone(), cx);

        window.press("home", cx);
        assert_eq!(
            view.read(cx).panel_selected_indices(PanelId::from(0)),
            vec![0]
        );
        window.press("right", cx);
        assert_eq!(
            view.read(cx).panel_selected_indices(PanelId::from(0)),
            vec![stride],
            "Right must select the same row in the next column"
        );
        window.press("left", cx);
        assert_eq!(
            view.read(cx).panel_selected_indices(PanelId::from(0)),
            vec![0]
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn options_spacing_drags_to_endpoints_and_scales_sidebar(cx: &mut TestAppContext) {
    let _config = isolated_config("options-spacing");
    let dir = fixture_dir("options-spacing");
    let rows = fs::RealBackend::new().read_dir(&dir, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&dir, rows)));
    let (location, selected, comfortable, bounds) = cx
        .update_window(window, |_, window, cx| {
            view.update(cx, |this, cx| {
                this.panel_navigate_path(PanelId::from(0), &dir, cx);
                this.open_overlay(Overlay::Options);
                cx.notify();
            });
            window.render_frame(cx);
            (
                view.read(cx).panels[&PanelId::from(0)].current.clone(),
                view.read(cx).panel_selected_indices(PanelId::from(0)),
                window.find("place-This PC").bounds().size.height,
                window.find("quick-option-spacing").bounds(),
            )
        })
        .unwrap();
    let left = point(bounds.left() + px(7.0), bounds.center().y);
    let right = point(bounds.right() - px(7.0), bounds.center().y);
    for (from, to, density, percentage) in [
        (bounds.center(), right, config::Density::Spacious, 1.0),
        (right, left, config::Density::Compact, 0.0),
    ] {
        cx.update_window(window, |_, window, cx| window.drag(from, to, cx))
            .unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(
                view.read(cx).settings.density,
                density,
                "control={bounds:?}, slider={:?}, value={:?}, percentage={:?}",
                view.read(cx).settings_ui.spacing_slider.read(cx).bounds(),
                view.read(cx).settings_ui.spacing_slider.read(cx).value(),
                view.read(cx)
                    .settings_ui
                    .spacing_slider
                    .read(cx)
                    .percentage()
            );
            assert_eq!(
                view.read(cx)
                    .settings_ui
                    .spacing_slider
                    .read(cx)
                    .percentage()
                    .end,
                percentage
            );
            let height = window.find("place-This PC").bounds().size.height;
            assert!(if density == config::Density::Spacious {
                height > comfortable
            } else {
                height < comfortable
            });
            assert_eq!(view.read(cx).panels[&PanelId::from(0)].current, location);
            assert_eq!(
                view.read(cx).panel_selected_indices(PanelId::from(0)),
                selected
            );
            assert!(view.read(cx).overlays.is(Overlay::Options));
            assert_eq!(
                config::load_from(&crate::tests::test_config_store().settings_path()).density,
                density
            );
        })
        .unwrap();
    }
    cx.update_window(window, |_, window, cx| {
        window.click_at("quick-option-spacing", point(px(80.0), px(14.0)), cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, _, cx| {
        assert_eq!(view.read(cx).settings.density, config::Density::Comfortable)
    })
    .unwrap();
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui_kit::test]
fn titlebar_drag_space_remains_usable_after_splitting(cx: &mut TestAppContext) {
    let _config = isolated_config("titlebar-drag-space");
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::default()));
    cx.update_window(window, |_, window, cx| {
        for stage in 0..4 {
            view.update(cx, |this, cx| match stage {
                1 => this.split_active(PanelId::from(0), crate::SplitDir::SideBySide, window, cx),
                2 => this.split_active(PanelId::from(0), crate::SplitDir::Stacked, window, cx),
                3 => {
                    for id in [PanelId::from(0), PanelId::from(1)] {
                        let path = this.panels[&id].current.clone();
                        for _ in 0..12 {
                            this.panel_add_tab(id, path.clone(), false, cx);
                        }
                    }
                }
                _ => {}
            });
            if stage == 3 {
                window.resize(size(px(1000.0), px(800.0)));
                window.bounds_changed(cx);
            }
            window.render_frame(cx);
            let panels = if stage == 0 {
                vec![PanelId::from(0)]
            } else {
                vec![PanelId::from(0), PanelId::from(1)]
            };
            for id in panels {
                let blank = window
                    .find(SharedString::from(format!("p{id}-tab-options-zone")))
                    .bounds();
                assert!(
                    blank.size.width >= px(12.0),
                    "caption space disappeared at stage {stage}"
                );
                let press = |window: &mut gpui_kit::Window, position, cx: &mut gpui_kit::App| {
                    let result = window.dispatch_event(
                        gpui_kit::PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
                            position,
                            button: gpui_kit::MouseButton::Left,
                            click_count: 1,
                            modifiers: Default::default(),
                            first_mouse: false,
                        }),
                        cx,
                    );
                    // Release away from controls so this check doesn't invoke
                    // their click actions or leave a pending tab drag.
                    window.dispatch_event(
                        gpui_kit::PlatformInput::MouseUp(gpui_kit::MouseUpEvent {
                            position: point(px(10.0), px(700.0)),
                            button: gpui_kit::MouseButton::Left,
                            click_count: 1,
                            modifiers: Default::default(),
                        }),
                        cx,
                    );
                    result.propagate
                };
                assert!(
                    press(window, blank.center(), cx),
                    "panel {id} caption press was consumed at stage {stage}"
                );
                let tab = view.read(cx).panels[&id].tabs.id(0).unwrap();
                for control in [
                    format!("p{id}-tab-{tab}"),
                    format!("p{id}-new-tab"),
                    format!("p{id}-closed-tabs"),
                    format!("p{id}-tab-switcher-button"),
                ] {
                    let bounds = window.find(SharedString::from(control.clone())).bounds();
                    assert!(
                        !press(window, bounds.center(), cx),
                        "control {control} became a window drag at stage {stage}"
                    );
                }
            }
        }
    })
    .unwrap();
}

#[gpui_kit::test]
fn tab_pointer_drag_creates_a_split_and_local_strips(cx: &mut TestAppContext) {
    let _config = isolated_config("tab-pointer");
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::default()));
    cx.update_window(window, |_, window, cx| {
        let tab = view.update(cx, |this, cx| {
            let path = this.panels[&PanelId::from(0)].current.clone();
            this.panel_add_tab(PanelId::from(0), path, true, cx);
            this.panels[&PanelId::from(0)].tabs.id(1).unwrap()
        });
        window.render_frame(cx);
        let from = window
            .find(SharedString::from(format!("p0-tab-{tab}")))
            .bounds()
            .center();
        let geometry = view.read(cx).tab_ui.geometry.borrow().clone();
        let panel = geometry.panels[&PanelId::from(0)];
        let to = point(
            px(panel.x + panel.width * 0.8),
            px(panel.y + panel.height * 0.5),
        );
        window.drag(from, to, cx);
        window.render_frame(cx);
        let this = view.read(cx);
        assert_eq!(
            this.panels.len(),
            2,
            "actual pointer dispatch must create a split"
        );
        assert_eq!(this.panels[&PanelId::from(1)].tabs.id(0), Some(tab));
        assert!(window.try_find("p0-tab-strip").is_some());
        assert!(window.try_find("p1-tab-strip").is_some());
        assert_eq!(this.tab_ui.geometry.borrow().strips.len(), 2);
        assert!(!this.tabs_busy());
    })
    .unwrap();
}

#[gpui_kit::test]
fn middle_click_on_a_tab_closes_it(cx: &mut TestAppContext) {
    let _config = isolated_config("tab-middle-close");
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::default()));
    cx.update_window(window, |_, window, cx| {
        let tab = view.update(cx, |this, cx| {
            let path = this.panels[&PanelId::from(0)].current.clone();
            this.panel_add_tab(PanelId::from(0), path, true, cx);
            this.panels[&PanelId::from(0)].tabs.id(1).unwrap()
        });
        window.render_frame(cx);
        assert_eq!(view.read(cx).panels[&PanelId::from(0)].tabs.len(), 2);

        let position = window
            .find(SharedString::from(format!("p0-tab-{tab}")))
            .bounds()
            .center();
        for event in [
            MouseDownEvent {
                button: MouseButton::Middle,
                position,
                modifiers: Default::default(),
                click_count: 1,
                first_mouse: false,
            }
            .to_platform_input(),
            MouseUpEvent {
                button: MouseButton::Middle,
                position,
                modifiers: Default::default(),
                click_count: 1,
            }
            .to_platform_input(),
        ] {
            window.dispatch_event(event, cx);
        }
        window.render_frame(cx);

        let this = view.read(cx);
        assert_eq!(
            this.panels[&PanelId::from(0)].tabs.len(),
            1,
            "a middle-click release on a tab must close that tab"
        );
        assert!(this.panels[&PanelId::from(0)].tabs.id(0) != Some(tab));
    })
    .unwrap();
}

#[gpui_kit::test]
fn right_in_the_filter_opens_the_highlighted_folder(cx: &mut TestAppContext) {
    let _config = isolated_config("filter-right-child");
    let dir = fixture_dir("filter-right-child");
    let child = dir.join("child");
    std::fs::create_dir_all(&child).unwrap();
    std::fs::write(dir.join("notes.txt"), "n").unwrap();
    let rows = fs::RealBackend::new().read_dir(&dir, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&dir, rows)));
    let select = |this: &mut Drift, name: &str| {
        let index = this
            .panel_visible(PanelId::from(0))
            .iter()
            .find(|(_, entry)| entry.view.name.as_ref() == name)
            .unwrap()
            .0;
        this.set_panel_selection(PanelId::from(0), &[index], None);
    };
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &dir, cx);
            select(this, "notes.txt");
            let input = this.panels[&PanelId::from(0)].listing.file_filter.clone();
            window.focus(&input.read(cx).focus_handle(cx), cx);
        });
        window.render_frame(cx);
        // A file is highlighted: Right has nothing to open.
        window.press("right", cx);
        assert_eq!(
            view.read(cx).panels[&PanelId::from(0)]
                .current_path
                .as_deref(),
            Some(dir.path())
        );
        view.update(cx, |this, _| select(this, "child"));
        window.render_frame(cx);
        window.press("right", cx);
        assert_eq!(
            view.read(cx).panels[&PanelId::from(0)]
                .current_path
                .as_deref(),
            Some(child.as_path())
        );
        // Left and Right retrace the same step.
        window.render_frame(cx);
        window.press("left", cx);
        assert_eq!(
            view.read(cx).panels[&PanelId::from(0)]
                .current_path
                .as_deref(),
            Some(dir.path())
        );
        // Arrowing into the rows hands focus to the listing; Right there
        // opens the folder too.
        view.update(cx, |this, cx| {
            select(this, "child");
            window.focus(&this.chrome.focus_handle, cx);
        });
        window.render_frame(cx);
        window.press("right", cx);
        assert_eq!(
            view.read(cx).panels[&PanelId::from(0)]
                .current_path
                .as_deref(),
            Some(child.as_path())
        );
    })
    .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui_kit::test]
fn sidebar_edge_drag_resizes_clamps_and_resets_to_default(cx: &mut TestAppContext) {
    let _config = isolated_config("sidebar-resize");
    let root = fixture_dir("sidebar-resize");
    let rows = fs::RealBackend::new().read_dir(&root, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&root, rows)));
    let handle = cx
        .update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.find("sidebar-resize-handle").bounds()
        })
        .unwrap();
    let from = handle.center();
    let to = point(from.x + px(70.0), from.y);
    cx.update_window(window, |_, window, cx| window.drag(from, to, cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let this = view.read(cx);
        assert!(this.sidebar_state.resize.is_none());
        assert_eq!(this.settings.sidebar_width, crate::SIDEBAR_WIDTH + 70.0);
        // Dragging follows the pointer without easing.
        assert_eq!(this.sidebar_width(), crate::SIDEBAR_WIDTH + 70.0);
        let saved = config::load_from(&crate::tests::test_config_store().settings_path());
        assert_eq!(saved.sidebar_width, crate::SIDEBAR_WIDTH + 70.0);
        // Far past the limit clamps.
        let handle = window.find("sidebar-resize-handle").bounds();
        window.drag(handle.center(), point(px(2000.0), handle.center().y), cx);
        assert_eq!(
            view.read(cx).settings.sidebar_width,
            config::MAX_SIDEBAR_WIDTH
        );
    })
    .unwrap();
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, _| {
            this.begin_sidebar_resize(0.0);
            this.finish_sidebar_resize();
            this.reset_sidebar_width();
        });
        assert_eq!(view.read(cx).settings.sidebar_width, crate::SIDEBAR_WIDTH);
        window.render_frame(cx);
    })
    .unwrap();
    let _ = std::fs::remove_dir_all(root);
}

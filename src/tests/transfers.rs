use super::*;
use crate::commands::Command;
use crate::panels::PanelId;
use crate::EntryView;

#[gpui_kit::test]
fn duplicate_command_uses_selection_in_every_view_without_changing_clipboard(
    cx: &mut TestAppContext,
) {
    let _config = isolated_config("duplicate-selection");
    assert_eq!(default_keymap()[&Command::FileDuplicate], "");
    assert!(!recycle_bin_allows_action("file.duplicate"));
    assert!(!crate::server_location_allows_action("file.duplicate"));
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
        let root = fixture_dir(&format!("duplicate-selection-{index}"));
        let source = root.join("a.txt");
        let rows = fs::RealBackend::new().read_dir(&root, crate::fs::ListingOptions::default());
        let (handle, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&root, rows)));
        cx.update_window(handle, |_, window, cx| {
            view.update(cx, |app, cx| {
                app.panel_navigate_path(PanelId::from(0), &root, cx);
                let selected = app
                    .panel_visible(PanelId::from(0))
                    .into_iter()
                    .find(|(_, entry)| entry.view.name.as_ref() == "a.txt")
                    .unwrap()
                    .0;
                app.set_panel_selection(PanelId::from(0), &[selected], None);
                let panel = app.panels.get_mut(&PanelId::from(0)).unwrap();
                panel.view_options.view = mode;
                panel.column_selection_parent = Some(root.to_path_buf());
                assert_eq!(panel.selection.native_paths(), vec![source.clone()]);
                cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(
                    "preserve clipboard".into(),
                ));
                app.operations_hub.pending_transfer = Some(PendingTransfer {
                    paths: vec![source.clone()],
                    clipboard_paths: vec![source.clone()],
                    mode: fs::TransferMode::Move,
                    generation: 42,
                    clipboard_sequence: 17,
                });
                app.run_action("file.duplicate", window, cx);
                assert!(app.operations_hub.pending);
                // Repeating the same command while it runs is dropped, not
                // run twice; different work waits behind it.
                app.run_action("file.duplicate", window, cx);
                assert_eq!(app.operations_hub.jobs.queued_count(), 0);
                assert!(app
                    .chrome
                    .status_message
                    .as_deref()
                    .is_some_and(|message| message.ends_with("is already under way")));
                app.queue_transfer(
                    vec![source.clone()],
                    root.join("sub"),
                    fs::TransferMode::Copy,
                    None,
                );
                assert_eq!(app.operations_hub.jobs.queued_count(), 1);
            });
        })
        .unwrap();
        let result = cx.update(|cx| {
            view.read(cx)
                .operations_hub
                .rx
                .recv_timeout(std::time::Duration::from_secs(10))
                .unwrap()
        });
        assert_eq!(result.message, "Copied 1 item");
        assert!(result.pending_transfer_update.is_none());
        assert_eq!(
            std::fs::read_to_string(root.join("a - Copy.txt")).unwrap(),
            "alpha\nbeta\n"
        );
        assert!(!root.join("a - Copy (1).txt").exists());
        assert!(
            !root.join("sub").join("a.txt").exists(),
            "the queued copy must not start before the duplicate finishes"
        );
        // Finishing the duplicate starts the queued copy.
        cx.update(|cx| view.update(cx, |app, _| app.apply_operation_completion(result)));
        let queued = cx.update(|cx| {
            view.read(cx)
                .operations_hub
                .rx
                .recv_timeout(std::time::Duration::from_secs(10))
                .unwrap()
        });
        assert_eq!(queued.message, "Copied 1 item");
        assert_eq!(
            std::fs::read_to_string(root.join("sub").join("a.txt")).unwrap(),
            "alpha
beta
"
        );
        cx.update(|cx| {
            assert_eq!(
                cx.read_from_clipboard().unwrap().text().unwrap(),
                "preserve clipboard"
            );
            assert_eq!(
                view.read(cx)
                    .operations_hub
                    .pending_transfer
                    .as_ref()
                    .unwrap()
                    .generation,
                42
            );
        });
        assert_eq!(std::fs::read_to_string(source).unwrap(), "alpha\nbeta\n");
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[gpui_kit::test]
fn progress_card_cancels_a_running_copy_and_offers_the_rest(cx: &mut TestAppContext) {
    let _config = isolated_config("operation-cancel");
    let root = fixture_dir("operation-cancel");
    let destination = root.join("sub");
    let big = root.join("big.bin");
    let file = std::fs::File::create(&big).unwrap();
    file.set_len(2 * 1024 * 1024 * 1024).unwrap();
    drop(file);
    let (handle, view) = tab_test_window(cx, Box::new(fs::MockBackend::default()));
    cx.update_window(handle, |_, _, cx| {
        view.update(cx, |app, _| {
            app.queue_transfer(
                vec![big.clone()],
                destination.clone(),
                fs::TransferMode::Copy,
                None,
            );
            let job = app.operations_hub.jobs.running().unwrap();
            assert_eq!(job.spec.title, "Copying big.bin");
            assert_eq!(job.spec.detail, "to sub");
            assert_eq!(job.spec.panel, Some(PanelId::from(0)));
        });
    })
    .unwrap();
    // Wait for the Shell to report progress, so the copy is under way.
    let progress = cx.update(|cx| {
        view.read(cx)
            .operations_hub
            .jobs
            .running()
            .unwrap()
            .progress
            .clone()
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !(progress.cancellable() && progress.fraction().is_some_and(|f| f > 0.0)) {
        assert!(
            std::time::Instant::now() < deadline,
            "no progress from the Shell"
        );
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    cx.update_window(handle, |_, window, cx| {
        // The card shows once a job has run for 150 ms.
        view.update(cx, |app, _| {
            let half_a_second_ago =
                std::time::Instant::now() - std::time::Duration::from_millis(500);
            app.operations_hub.jobs.jobs[0].queued_at = half_a_second_ago;
            app.operations_hub.jobs.jobs[0].started_at = Some(half_a_second_ago);
        });
        window.render_frame(cx);
        assert!(window.find("operation-card-1").visible());
        assert!(window.find("p0-operation-progress-fill").visible());
        assert!(
            window.try_find("operation-pill").is_none(),
            "no pill while the card shows"
        );
        window.click("operation-card-cancel-1", cx);
        assert!(view.read(cx).operations_hub.jobs.jobs[0].cancelling());
    })
    .unwrap();
    let complete = cx.update(|cx| {
        view.read(cx)
            .operations_hub
            .rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap()
    });
    assert!(
        !destination.join("big.bin").exists(),
        "no half-written copy"
    );
    assert!(big.exists());
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |app, _| app.apply_operation_completion(complete));
        assert_eq!(
            view.read(cx).operations_hub.jobs.jobs[0].state,
            crate::operation_jobs::JobState::Finished(crate::operation_jobs::Outcome::Cancelled)
        );
        assert!(!view.read(cx).overlays.is(Overlay::OperationDetails));
        window.render_frame(cx);
        // The card stays to offer the rest; the pill reports the cancel.
        assert!(window.find("operation-card-1").visible());
        assert!(window.find("operation-pill").visible());
        window.click("operation-card-retry-1", cx);
        let app = view.read(cx);
        let retry = app.operations_hub.jobs.running().unwrap();
        assert_eq!(retry.spec.title, "Copying big.bin");
        let id = retry.id;
        view.update(cx, |app, _| {
            app.operations_hub
                .jobs
                .job(id)
                .unwrap()
                .progress
                .request_cancel();
        });
    })
    .unwrap();
    let _ = cx.update(|cx| {
        view.read(cx)
            .operations_hub
            .rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap()
    });
    let _ = std::fs::remove_dir_all(root);
}

#[gpui_kit::test]
fn compress_command_zips_the_selection_and_selects_the_archive(cx: &mut TestAppContext) {
    let _config = isolated_config("compress-command");
    let root = fixture_dir("compress-command");
    std::fs::write(root.join("sub").join("inner.txt"), "inside").unwrap();
    let folder_name = root.file_name().unwrap().to_string_lossy().into_owned();
    let archive = root.join(format!("{folder_name}.zip"));
    // Mock listings are fixed, so the refreshed listing's zip row is seeded.
    let mut rows = fs::RealBackend::new().read_dir(&root, crate::fs::ListingOptions::default());
    let template = rows.iter().find(|entry| !entry.is_folder).unwrap().clone();
    rows.push(FileEntry {
        view: EntryView {
            name: format!("{folder_name}.zip").into(),
            ..template.view.clone()
        },
        path: Some(archive.clone()),
        ..template
    });
    let (handle, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&root, rows)));
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |app, cx| {
            app.panel_navigate_path(PanelId::from(0), &root, cx)
        });
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |app, cx| {
            let visible = app.panel_visible(PanelId::from(0));
            let index = |name: &str| {
                visible
                    .iter()
                    .find(|(_, entry)| entry.view.name.as_ref() == name)
                    .map(|(index, _)| *index)
                    .unwrap()
            };
            let selected = vec![index("a.txt"), index("sub")];
            app.set_panel_selection(PanelId::from(0), &selected, None);
            app.run_action("file.compress", window, cx);
            let job = app.operations_hub.jobs.running().unwrap();
            assert_eq!(job.spec.title, "Compressing 2 items");
        });
    })
    .unwrap();
    let complete = cx.update(|cx| {
        view.read(cx)
            .operations_hub
            .rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap()
    });
    assert_eq!(
        complete.message,
        format!("Created {folder_name}.zip (2 files)")
    );
    cx.update_window(handle, |_, _, cx| {
        view.update(cx, |app, _| app.apply_operation_completion(complete));
    })
    .unwrap();
    cx.run_until_parked();

    let mut zip = zip::ZipArchive::new(std::fs::File::open(&archive).unwrap()).unwrap();
    let mut names: Vec<_> = zip.file_names().map(str::to_string).collect();
    names.sort();
    assert_eq!(names, ["a.txt", "sub/", "sub/inner.txt"]);
    let mut inner = String::new();
    std::io::Read::read_to_string(&mut zip.by_name("sub/inner.txt").unwrap(), &mut inner).unwrap();
    assert_eq!(inner, "inside");
    drop(zip);

    cx.update_window(handle, |_, _, cx| {
        let app = view.read(cx);
        let panel = &app.panels[&PanelId::from(0)];
        let selected: Vec<_> = app
            .panel_visible(PanelId::from(0))
            .into_iter()
            .filter(|(_, entry)| panel.is_entry_selected(entry))
            .map(|(_, entry)| entry.view.name.to_string())
            .collect();
        assert_eq!(
            selected,
            [format!("{folder_name}.zip")],
            "the new zip is selected"
        );
        assert!(
            app.operations_hub.history.newest_undo_id().is_some(),
            "undo can remove the archive"
        );
    })
    .unwrap();
    let _ = std::fs::remove_dir_all(root);
}

#[gpui_kit::test]
fn move_conflicts_ask_in_the_card_then_apply_each_answer(cx: &mut TestAppContext) {
    let _config = isolated_config("move-conflict");
    let root = fixture_dir("move-conflict");
    let destination = root.join("sub");
    let incoming = root.join("incoming");
    std::fs::create_dir(&incoming).unwrap();
    for name in ["one.txt", "two.txt", "three.txt"] {
        std::fs::write(incoming.join(name), format!("new {name}")).unwrap();
        std::fs::write(destination.join(name), format!("old {name}")).unwrap();
    }
    std::fs::write(incoming.join("fresh.txt"), "fresh").unwrap();
    let sources: Vec<_> = ["one.txt", "two.txt", "three.txt", "fresh.txt"]
        .iter()
        .map(|name| incoming.join(name))
        .collect();
    let (handle, view) = tab_test_window(cx, Box::new(fs::MockBackend::default()));
    cx.update_window(handle, |_, _, cx| {
        view.update(cx, |app, _| {
            app.queue_transfer(
                sources.clone(),
                destination.clone(),
                fs::TransferMode::Move,
                None,
            );
        });
    })
    .unwrap();
    let recv = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            view.read(cx)
                .operations_hub
                .rx
                .recv_timeout(std::time::Duration::from_secs(10))
                .unwrap()
        })
    };
    let asked = recv(cx);
    assert!(asked.conflict.is_some(), "the move stops to ask");
    assert_eq!(
        std::fs::read_to_string(incoming.join("fresh.txt")).unwrap(),
        "fresh",
        "nothing moves before the answer"
    );
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |app, _| app.apply_operation_completion(asked));
        assert_eq!(
            view.read(cx).operations_hub.jobs.jobs[0].state,
            crate::operation_jobs::JobState::NeedsAnswer
        );
        assert!(!view.read(cx).operations_hub.pending, "the queue is free");
        window.render_frame(cx);
        assert!(window.find("operation-card-1").visible());
        assert!(
            window.find("operation-pill").visible(),
            "the pill shows the wait"
        );
        assert!(window.find("operation-card-question-1").visible());
        assert!(window.find("operation-card-apply-all-1").visible());
        // Answer one at a time: Replace one.txt, Skip two.txt, Keep both three.txt.
        window.click("operation-card-apply-all-1", cx);
        window.render_frame(cx);
        let prompt = |cx: &App| {
            let job = &view.read(cx).operations_hub.jobs.jobs[0];
            let prompt = job.prompt.as_ref().unwrap();
            (prompt.current, prompt.apply_to_all)
        };
        assert_eq!(prompt(cx), (0, false));
        window.click("operation-card-replace-1", cx);
        window.render_frame(cx);
        assert_eq!(prompt(cx), (1, false));
        window.click("operation-card-skip-1", cx);
        window.render_frame(cx);
        window.click("operation-card-keep-both-1", cx);
        let app = view.read(cx);
        assert_eq!(app.operations_hub.jobs.running().map(|job| job.id), Some(1));
    })
    .unwrap();
    let done = recv(cx);
    cx.update_window(handle, |_, _, cx| {
        view.update(cx, |app, _| app.apply_operation_completion(done));
        let job = &view.read(cx).operations_hub.jobs.jobs[0];
        assert_eq!(
            job.state,
            crate::operation_jobs::JobState::Finished(crate::operation_jobs::Outcome::Succeeded)
        );
        assert_eq!(job.headline(), "Moved 3, skipped 1");
    })
    .unwrap();
    let read = |path: std::path::PathBuf| std::fs::read_to_string(path).unwrap();
    assert_eq!(read(destination.join("one.txt")), "new one.txt");
    assert_eq!(read(destination.join("two.txt")), "old two.txt");
    assert_eq!(read(incoming.join("two.txt")), "new two.txt");
    assert_eq!(read(destination.join("three.txt")), "old three.txt");
    assert_eq!(read(destination.join("three (2).txt")), "new three.txt");
    assert_eq!(read(destination.join("fresh.txt")), "fresh");
    let _ = std::fs::remove_dir_all(root);
}

#[gpui_kit::test]
fn duplicate_retries_only_unfinished_sources_in_their_own_folders(cx: &mut TestAppContext) {
    let _config = isolated_config("duplicate-recovery");
    let root = fixture_dir("duplicate-recovery");
    let source = root.join("a.txt");
    let nested = root.join("sub").join("a.txt");
    let missing = root.join("sub").join("missing.txt");
    std::fs::write(&nested, "nested").unwrap();
    std::fs::write(root.join("a - Copy.txt"), "existing").unwrap();
    std::fs::write(root.join("sub/child"), "folder contents").unwrap();
    let (handle, view) = tab_test_window(cx, Box::new(fs::MockBackend::default()));
    cx.update_window(handle, |_, _, cx| {
        view.update(cx, |app, _| {
            app.queue_transfer_to(
                vec![
                    source.clone(),
                    nested.clone(),
                    missing.clone(),
                    root.join("sub"),
                ],
                crate::operation_recovery::TransferDestination::SourceParents,
                fs::TransferMode::Copy,
                None,
            );
        })
    })
    .unwrap();
    let result = cx.update(|cx| {
        view.read(cx)
            .operations_hub
            .rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap()
    });
    assert_eq!(
        result
            .details
            .as_ref()
            .unwrap()
            .retry
            .as_ref()
            .unwrap()
            .paths,
        vec![missing.clone()]
    );
    assert_eq!(
        std::fs::read_to_string(root.join("a - Copy (1).txt")).unwrap(),
        "alpha\nbeta\n"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("sub/a - Copy.txt")).unwrap(),
        "nested"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("sub - Copy/child")).unwrap(),
        "folder contents"
    );
    std::fs::write(&missing, "repaired").unwrap();
    std::fs::write(root.join("a - Copy (1).txt"), "completed copy edited").unwrap();
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |app, cx| {
            app.operations_hub.tx.send(result).unwrap();
            app.poll_backend();
            cx.notify();
        });
        window.render_frame(cx);
        // A failed job opens its results, which offer the retry.
        window.click("operation-retry", cx);
    })
    .unwrap();
    let result = cx.update(|cx| {
        view.read(cx)
            .operations_hub
            .rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap()
    });
    assert_eq!(result.message, "Copied 1 item");
    assert!(result.details.is_none());
    assert_eq!(
        std::fs::read_to_string(root.join("sub/missing - Copy.txt")).unwrap(),
        "repaired"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("a - Copy (1).txt")).unwrap(),
        "completed copy edited"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("a - Copy.txt")).unwrap(),
        "existing"
    );
    assert!(!root.join("a - Copy (2).txt").exists());
    cx.update_window(handle, |_, _, cx| {
        view.update(cx, |app, _| {
            app.apply_operation_completion(result);
            app.queue_transfer_to(
                vec![source.clone()],
                crate::operation_recovery::TransferDestination::SourceParents,
                fs::TransferMode::Copy,
                None,
            );
        });
    })
    .unwrap();
    let repeated = cx.update(|cx| {
        view.read(cx)
            .operations_hub
            .rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap()
    });
    assert_eq!(repeated.message, "Copied 1 item");
    assert!(root.join("a - Copy (2).txt").exists());
    assert!(source.exists() && nested.exists() && missing.exists());
    std::fs::remove_dir_all(root).unwrap();
}

#[gpui_kit::test]
fn a_failed_job_opens_its_results_and_show_finds_the_item(cx: &mut TestAppContext) {
    let _config = isolated_config("failure-opens-results");
    let root = fixture_dir("failure-opens-results");
    let destination = root.join("destination");
    std::fs::create_dir(&destination).unwrap();
    let missing_source = root.join("missing.txt");
    let (handle, view) = tab_test_window(cx, Box::new(fs::MockBackend::default()));
    cx.update_window(handle, |_, _, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &destination, cx);
            this.queue_transfer(
                vec![root.join("a.txt"), missing_source.clone()],
                destination.clone(),
                fs::TransferMode::Copy,
                None,
            );
        });
    })
    .unwrap();
    let result = cx.update(|cx| {
        view.read(cx)
            .operations_hub
            .rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap()
    });
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.operations_hub.tx.send(result).unwrap();
            this.poll_backend();
            // The failure opens its results by itself and counts as seen, so
            // the pill does not report it again.
            assert!(this.overlays.is(Overlay::OperationDetails));
            assert_eq!(
                this.operations_hub.jobs.pill(std::time::Instant::now()),
                crate::operation_jobs::PillState::Hidden
            );
            cx.notify();
        });
        window.render_frame(cx);
        assert!(window.find("operation-result-title").visible());
        assert_eq!(
            view.read(cx).operations_hub.jobs.jobs[0]
                .result_summary()
                .unwrap()
                .title,
            "1 item couldn't be copied"
        );
        assert!(window.find("operation-result-problem-0").visible());
        assert!(window.find("operation-retry").visible());
        // Show closes the dialog and goes to the item's folder.
        window.click("operation-result-show-0", cx);
        let app = view.read(cx);
        assert!(!app.overlays.is(Overlay::OperationDetails));
        assert_eq!(
            app.panels[&PanelId::from(0)].current_path.as_deref(),
            Some(&*root)
        );
    })
    .unwrap();
    std::fs::remove_dir_all(root).unwrap();
}

#[gpui_kit::test]
fn partial_copy_results_retry_only_unfinished_paths_and_preserve_completed_files(
    cx: &mut TestAppContext,
) {
    let _config = isolated_config("copy-recovery");
    let root = fixture_dir("copy-recovery");
    let destination = root.join("destination");
    std::fs::create_dir(&destination).unwrap();
    let completed_source = root.join("a.txt");
    let missing_source = root.join("missing.txt");
    let (handle, view) = tab_test_window(cx, Box::new(fs::MockBackend::default()));
    cx.update_window(handle, |_, _, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &destination, cx);
            this.queue_transfer(
                vec![completed_source.clone(), missing_source.clone()],
                destination.clone(),
                fs::TransferMode::Copy,
                None,
            );
        });
    })
    .unwrap();
    let result = cx.update(|cx| {
        view.read(cx)
            .operations_hub
            .rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap()
    });
    assert_eq!(
        std::fs::read_to_string(destination.join("a.txt")).unwrap(),
        "alpha\nbeta\n"
    );
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |this, cx| {
            // A failure never replaces a popup the user has open; the pill
            // reports it instead.
            this.open_overlay(Overlay::Options);
            this.operations_hub.tx.send(result).unwrap();
            this.poll_backend();
            assert!(this.overlays.is(Overlay::Options));
            this.close_overlay();
            let details = this.operations_hub.details.as_ref().unwrap();
            assert_eq!(
                details.retry.as_ref().unwrap().paths,
                vec![missing_source.clone()]
            );
            assert!(details.text().contains("missing.txt"));
            assert!(!this.operations_hub.pending);
            assert!(!this.overlays.is(Overlay::OperationDetails));
            cx.notify();
        });
        window.render_frame(cx);
        window.click("operation-pill", cx);
        window.render_frame(cx);
        window.click("operation-results-1", cx);
        window.render_frame(cx);
        assert!(window.find("operation-result").bounds().size.width > px(0.0));
        assert!(window.find("operation-result-lines").bounds().size.height > px(20.0));
        window.click("operation-copy-report", cx);
        assert!(cx
            .read_from_clipboard()
            .unwrap()
            .text()
            .unwrap()
            .contains("missing.txt"));
        window.press("escape", cx);
        assert!(!view.read(cx).overlays.is(Overlay::OperationDetails));
        window.render_frame(cx);
        window.click("p0-operation-details", cx);
        window.render_frame(cx);
        assert!(view.read(cx).overlays.is(Overlay::OperationDetails));
        std::fs::write(&missing_source, "repaired source").unwrap();
        std::fs::write(
            destination.join("a.txt"),
            "preserve the completed destination",
        )
        .unwrap();
        window.click("operation-retry", cx);
        assert!(view.read(cx).operations_hub.pending);
        assert!(!view.read(cx).overlays.is(Overlay::OperationDetails));
    })
    .unwrap();
    let result = cx.update(|cx| {
        view.read(cx)
            .operations_hub
            .rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap()
    });
    assert_eq!(result.message, "Copied 1 item");
    assert!(result.details.is_none());
    assert_eq!(
        std::fs::read_to_string(destination.join("missing.txt")).unwrap(),
        "repaired source"
    );
    assert_eq!(
        std::fs::read_to_string(destination.join("a.txt")).unwrap(),
        "preserve the completed destination"
    );
    assert!(completed_source.exists() && missing_source.exists());
    std::fs::remove_dir_all(root).unwrap();
}

#[gpui_kit::test]
fn goto_index_progress_bumps_the_revision_only_when_the_index_changed(cx: &mut TestAppContext) {
    use std::time::{Duration, Instant};

    let _config = isolated_config("goto-poll");
    let root = fixture_dir("goto-poll");
    std::fs::write(root.join("a.txt"), "x").unwrap();
    let rows = fs::RealBackend::new().read_dir(&root, crate::fs::ListingOptions::default());
    let (_window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&root, rows)));
    view.update(cx, |this, _| {
        this.search_state.goto_index.request(
            crate::goto_index::GoToIndexKey::Configure,
            crate::goto_index::GoToIndexOp::Configure {
                roots: vec![root.to_path_buf()],
                portable_roots: Vec::new(),
                show_hidden: false,
                show_system: false,
            },
        );
    });

    let deadline = Instant::now() + Duration::from_secs(10);
    let mut bumps = 0;
    let mut settled = false;
    while !settled && Instant::now() < deadline {
        let (changed, before, after, scanning) = view.update(cx, |this, _| {
            this.request_goto_index_poll();
            let before = this.search_state.goto_revision;
            let changed = this.poll_goto_index_replies();
            (
                changed,
                before,
                this.search_state.goto_revision,
                this.search_state.goto_scanning,
            )
        });
        if changed {
            assert_eq!(
                after,
                before + 1,
                "a changed poll must bump the revision once"
            );
            bumps += 1;
        } else {
            assert_eq!(
                after, before,
                "an unchanged poll must not bump the revision"
            );
        }
        settled = bumps >= 1 && !scanning;
        std::thread::sleep(Duration::from_millis(5));
    }
    let _ = std::fs::remove_dir_all(root);
    assert!(bumps >= 1, "indexing the fixture reported no progress");
    assert!(settled, "indexing did not settle before the deadline");
}

#[test]
fn goto_suggestions_deduplicate_destinations_and_keep_this_pc_in_places() {
    let suggestions = crate::deduplicate_goto_suggestions(vec![
        crate::GoToSuggestion::in_section(
            "This PC".into(),
            "This PC".into(),
            String::new(),
            true,
            crate::GoToSection::Recents,
        ),
        crate::GoToSuggestion::in_section(
            r"C:\Users\Sam".into(),
            "Sam".into(),
            r"C:\Users\Sam".into(),
            true,
            crate::GoToSection::Recents,
        ),
        crate::GoToSuggestion::in_section(
            r"c:\users\sam".into(),
            "Sam".into(),
            r"c:\users\sam".into(),
            true,
            crate::GoToSection::Bookmarks,
        ),
        crate::GoToSuggestion::in_section(
            "This PC".into(),
            "This PC".into(),
            String::new(),
            true,
            crate::GoToSection::Places,
        ),
    ]);

    assert_eq!(suggestions.len(), 2);
    assert_eq!(suggestions[0].path, r"C:\Users\Sam");
    assert_eq!(suggestions[0].section, Some(crate::GoToSection::Recents));
    assert_eq!(suggestions[1].path, "This PC");
    assert_eq!(suggestions[1].section, Some(crate::GoToSection::Places));
}

#[test]
fn transfer_rejects_a_directory_as_its_own_destination() {
    let root = fixture_dir("drop-cycle");
    let nested = root.join("nested");
    std::fs::create_dir_all(&nested).unwrap();
    assert!(transfer_destination_is_within_source(&root, &root));
    assert!(transfer_destination_is_within_source(&root, &nested));
    assert!(!transfer_destination_is_within_source(&nested, &root));
    assert!(
        crate::operation_lifecycle::validated_drag_sources(vec![root.to_path_buf()], &nested)
            .is_err()
    );
    assert!(
        crate::operation_lifecycle::validated_drag_sources(vec![root.join("a.txt")], &root)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        crate::operation_lifecycle::validated_drag_sources(vec![root.join("a.txt")], &nested)
            .unwrap(),
        vec![root.join("a.txt")]
    );
    let _ = std::fs::remove_dir_all(root);
}

#[gpui_kit::test]
fn operation_progress_bar_appears_only_while_pending(cx: &mut TestAppContext) {
    let _config = isolated_config("operation-progress");
    let dir = fixture_dir("operation-progress");
    std::fs::create_dir_all(&dir).unwrap();
    let rows = fs::RealBackend::new().read_dir(&dir, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&dir, rows)));
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &dir, cx);
            this.operations_hub.pending = true;
            this.chrome.status_message = Some("Copying 1 item(s)…".into());
        });
        window.render_frame(cx);
        assert!(window.try_find("p0-operation-progress").is_some());

        view.update(cx, |this, _| this.operations_hub.pending = false);
        window.render_frame(cx);
        assert!(window.try_find("p0-operation-progress").is_none());
    })
    .unwrap();
}

#[gpui_kit::test]
fn ctrl_arrows_move_the_cursor_and_shift_space_toggles_files(cx: &mut TestAppContext) {
    let _config = isolated_config("shift-space-selection");
    let dir = fixture_dir("shift-space-selection");
    std::fs::write(dir.join("one.txt"), "1").unwrap();
    std::fs::write(dir.join("two.txt"), "2").unwrap();
    std::fs::write(dir.join("three.txt"), "3").unwrap();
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
    })
    .unwrap();
    cx.update_window(window, |_, window, cx| {
        let visible: Vec<usize> = view
            .read(cx)
            .panel_visible(PanelId::from(0))
            .iter()
            .map(|(i, _)| *i)
            .collect();
        // fixture_dir also seeds a.txt and sub/, so only the floor is fixed.
        assert!(visible.len() >= 3);
        // Ctrl+Down moves the cursor without selecting anything.
        window.press("ctrl-down", cx);
        assert!(view
            .read(cx)
            .panel_selected_indices(PanelId::from(0))
            .is_empty());
        assert_eq!(
            view.read(cx).panel_anchor_index(PanelId::from(0)),
            Some(visible[0])
        );
        // Shift+Space selects the file under the cursor and keeps the cursor.
        window.press("shift-space", cx);
        assert_eq!(
            view.read(cx).panel_selected_indices(PanelId::from(0)),
            vec![visible[0]]
        );
        // Moving on and toggling again adds a file that is not contiguous.
        window.press("ctrl-down", cx);
        window.press("ctrl-down", cx);
        window.press("shift-space", cx);
        assert_eq!(
            view.read(cx).panel_selected_indices(PanelId::from(0)),
            vec![visible[0], visible[2]]
        );
        // Toggling the same file again removes it.
        window.press("shift-space", cx);
        assert_eq!(
            view.read(cx).panel_selected_indices(PanelId::from(0)),
            vec![visible[0]]
        );
    })
    .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui_kit::test]
fn focused_filter_arrows_move_between_columns_in_columns_view(cx: &mut TestAppContext) {
    let _config = isolated_config("filter-columns-arrows");
    let dir = fixture_dir("filter-columns-arrows");
    std::fs::create_dir_all(dir.join("match-folder").join("inner")).unwrap();
    std::fs::write(dir.join("match-a.txt"), "a").unwrap();
    let rows = fs::RealBackend::new().read_dir(&dir, crate::fs::ListingOptions::default());
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&dir, rows)));
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &dir, cx);
            this.panel_set_view(PanelId::from(0), ViewMode::Columns, cx);
            let input = this.panels[&PanelId::from(0)].listing.file_filter.clone();
            window.focus(&input.read(cx).focus_handle(cx), cx);
        });
        window.render_frame(cx);
        window.input("match", cx);
        window.render_frame(cx);
        window.press("right", cx);
        // Right moved through the columns rather than the text caret, and
        // the listing now owns the keyboard for further column moves.
        assert!(view.read(cx).chrome.focus_handle.is_focused(window));
    })
    .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

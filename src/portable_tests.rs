//! GPUI tests for phones and cameras, run against the in-memory device in
//! `portable_devices::mock`.

use super::{drag_cue, file_history, file_operations, fs, Drift, FileDrag, NamePrompt};
use crate::panels::PanelId;
use crate::portable_devices::mock::MockBackend;
use crate::portable_devices::{
    DeviceCaps, PortableBackend, PortableDevice, PortableError, PortableItemRef, PortableSession,
    StorageAccess,
};
use crate::tests::{fixture_dir, isolated_config, tab_test_window_with_devices};
use crate::ViewMode;
use gpui_kit::point;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{AnyWindowHandle, AppContext, Entity};
use gpui_kit::{InputEvent as _, SharedString, TestAppContext};
use std::sync::Arc;

/// A mock phone for one test. Each test gets its own device and hands it to
/// its own window, so tests no longer share process state (P3.4).
struct Device {
    mock: MockBackend,
}

impl Device {
    fn attach() -> Self {
        Self {
            mock: MockBackend::phone(),
        }
    }

    fn nextcloud() -> Self {
        Self {
            mock: MockBackend::nextcloud(),
        }
    }

    fn devices(&self) -> Arc<dyn PortableBackend> {
        Arc::new(self.mock.clone())
    }
}

fn open(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    view: &Entity<Drift>,
    location: &PortableItemRef,
) {
    let key = location.key();
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.locations.portable_device_worker.request_discovery();
            this.poll_backend();
            this.panel_navigate(PanelId::from(0), &key, cx);
            this.poll_backend();
        });
        window.render_frame(cx);
    })
    .unwrap();
}

fn names(cx: &mut TestAppContext, view: &Entity<Drift>) -> Vec<String> {
    cx.update(|cx| {
        let mut names: Vec<String> = view
            .read(cx)
            .panel_visible(PanelId::from(0))
            .into_iter()
            .map(|(_, entry)| entry.view.name.to_string())
            .collect();
        names.sort();
        names
    })
}

fn select(cx: &mut TestAppContext, view: &Entity<Drift>, wanted: &[&str]) {
    cx.update(|cx| {
        view.update(cx, |this, _| {
            let indexes: Vec<usize> = this
                .panel_visible(PanelId::from(0))
                .into_iter()
                .filter(|(_, entry)| wanted.contains(&entry.view.name.as_ref()))
                .map(|(index, _)| index)
                .collect();
            this.set_panel_selection(PanelId::from(0), &indexes, None);
        })
    });
}

fn finish(cx: &mut TestAppContext, view: &Entity<Drift>) -> file_operations::Completion {
    cx.update(|cx| {
        view.read(cx)
            .operations_hub
            .rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("the job should finish")
    })
}

fn apply(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    view: &Entity<Drift>,
    done: file_operations::Completion,
) {
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, _| {
            this.apply_operation_completion(done);
            this.poll_backend();
        });
        window.render_frame(cx);
    })
    .unwrap();
}

/// Two server accounts in one test backend, for moves between servers.
struct TwoServers {
    first: MockBackend,
    second: MockBackend,
}

impl PortableBackend for TwoServers {
    fn discover(&self) -> Result<Vec<PortableDevice>, PortableError> {
        let mut devices = self.first.discover()?;
        devices.extend(self.second.discover()?);
        Ok(devices)
    }

    fn open(&self, device_id: &str) -> Result<Box<dyn PortableSession>, PortableError> {
        if self.first.device().id == device_id {
            self.first.open(device_id)
        } else {
            self.second.open(device_id)
        }
    }

    fn note_changed(&self, folder: &PortableItemRef) {
        if self.first.device().id == folder.device_id {
            self.first.note_changed(folder);
        } else {
            self.second.note_changed(folder);
        }
    }

    fn take_changed(&self) -> Vec<String> {
        let mut changed = self.first.take_changed();
        for key in self.second.take_changed() {
            if !changed.contains(&key) {
                changed.push(key);
            }
        }
        changed
    }
}

#[gpui_kit::test]
fn copy_from_device_asks_about_clashes_in_the_card_then_copies(cx: &mut TestAppContext) {
    let _config = isolated_config("portable-pull");
    let device = Device::attach();
    let storage = device.mock.storage_root();
    let dcim = device.mock.folder(&storage, "DCIM");
    device.mock.file(&dcim, "a.jpg", b"new a");
    device.mock.file(&dcim, "b.jpg", b"new b");
    let pc = fixture_dir("portable-pull");
    std::fs::write(pc.join("a.jpg"), "old a").unwrap();
    let (window, view) =
        tab_test_window_with_devices(cx, Box::new(fs::MockBackend::default()), device.devices());
    open(cx, window, &view, &dcim);
    assert_eq!(names(cx, &view), ["a.jpg", "b.jpg"]);
    select(cx, &view, &["a.jpg", "b.jpg"]);
    cx.update(|cx| {
        view.update(cx, |this, _| {
            let sources = this.panel_selected_portable(PanelId::from(0));
            assert_eq!(sources.len(), 2);
            this.queue_device_to_pc(sources, pc.to_path_buf(), fs::TransferMode::Copy);
        })
    });
    let asked = finish(cx, &view);
    assert!(asked.conflict.is_some(), "a.jpg already exists on the PC");
    assert!(
        !pc.join("b.jpg").exists(),
        "nothing is copied before the answer"
    );
    apply(cx, window, &view, asked);
    cx.update_window(window, |_, window, cx| {
        assert!(window.find("operation-card-question-1").visible());
        window.click("operation-card-keep-both-1", cx);
    })
    .unwrap();
    let done = finish(cx, &view);
    apply(cx, window, &view, done);
    cx.update(|cx| {
        let job = &view.read(cx).operations_hub.jobs.jobs[0];
        assert_eq!(
            job.state,
            crate::operation_jobs::JobState::Finished(crate::operation_jobs::Outcome::Succeeded)
        );
    });
    assert_eq!(std::fs::read_to_string(pc.join("a.jpg")).unwrap(), "old a");
    assert_eq!(
        std::fs::read_to_string(pc.join("a (2).jpg")).unwrap(),
        "new a"
    );
    assert_eq!(std::fs::read_to_string(pc.join("b.jpg")).unwrap(), "new b");
    let _ = std::fs::remove_dir_all(pc);
}

#[gpui_kit::test]
fn dropping_pc_files_on_a_device_folder_copies_them_and_undo_removes_them(cx: &mut TestAppContext) {
    let _config = isolated_config("portable-push");
    let device = Device::attach();
    let storage = device.mock.storage_root();
    let download = device.mock.folder(&storage, "Download");
    let pc = fixture_dir("portable-push");
    let (window, view) =
        tab_test_window_with_devices(cx, Box::new(fs::MockBackend::default()), device.devices());
    open(cx, window, &view, &download);
    assert!(names(cx, &view).is_empty());
    cx.update_window(window, |_, window, cx| {
        // The empty device folder says so rather than looking broken.
        assert!(window.find("p0-portable-state").visible());
        view.update(cx, |this, _| {
            this.drop_into_panel(
                PanelId::from(0),
                vec![pc.join("a.txt")],
                drag_cue::DropEffect::Copy,
            )
        });
    })
    .unwrap();
    let done = finish(cx, &view);
    assert!(done.details.is_none(), "{}", done.message);
    apply(cx, window, &view, done);
    assert_eq!(
        names(cx, &view),
        ["a.txt"],
        "the folder reloads after the copy"
    );
    let copied = device.mock.child(&download, "a.txt").unwrap();
    assert_eq!(device.mock.data(&copied).unwrap(), b"alpha\nbeta\n");
    assert!(pc.join("a.txt").exists(), "a copy keeps the PC original");

    cx.update(|cx| {
        view.update(cx, |this, _| {
            this.queue_file_history(file_history::HistoryDirection::Undo)
        })
    });
    let undone = finish(cx, &view);
    apply(cx, window, &view, undone);
    assert!(device.mock.names(&download).is_empty());
    assert!(names(cx, &view).is_empty());
    let _ = std::fs::remove_dir_all(pc);
}

#[gpui_kit::test]
fn rename_and_new_folder_use_the_name_prompt_and_undo(cx: &mut TestAppContext) {
    let _config = isolated_config("portable-rename");
    let device = Device::attach();
    let storage = device.mock.storage_root();
    device.mock.file(&storage, "IMG_1.jpg", b"x");
    let (window, view) =
        tab_test_window_with_devices(cx, Box::new(fs::MockBackend::default()), device.devices());
    open(cx, window, &view, &storage);
    select(cx, &view, &["IMG_1.jpg"]);
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.run_action("rename.open", window, cx);
            assert!(matches!(
                this.rename.prompt,
                Some(NamePrompt::PortableRename(_))
            ));
            this.rename.name.set_text("Beach.jpg".into());
            this.submit_name_prompt(window, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    cx.update(|cx| view.update(cx, |this, _| this.poll_backend()));
    assert_eq!(device.mock.names(&storage), ["Beach.jpg"]);
    assert_eq!(names(cx, &view), ["Beach.jpg"]);

    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.run_action("file.new-folder", window, cx);
            assert!(matches!(
                this.rename.prompt,
                Some(NamePrompt::PortableNewFolder(_))
            ));
            this.rename.name.set_text("Trips".into());
            this.submit_name_prompt(window, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    cx.update(|cx| view.update(cx, |this, _| this.poll_backend()));
    assert_eq!(names(cx, &view), ["Beach.jpg", "Trips"]);

    for _ in 0..2 {
        cx.update(|cx| {
            view.update(cx, |this, _| {
                this.queue_file_history(file_history::HistoryDirection::Undo)
            })
        });
        let undone = finish(cx, &view);
        apply(cx, window, &view, undone);
    }
    assert_eq!(device.mock.names(&storage), ["IMG_1.jpg"]);
    assert_eq!(names(cx, &view), ["IMG_1.jpg"]);
}

#[gpui_kit::test]
fn delete_removes_device_rows_and_read_only_storage_refuses(cx: &mut TestAppContext) {
    let _config = isolated_config("portable-delete");
    let device = Device::attach();
    let storage = device.mock.storage_root();
    let old = device.mock.folder(&storage, "Old");
    device.mock.file(&old, "x.txt", b"x");
    device.mock.file(&storage, "keep.txt", b"k");
    let (window, view) =
        tab_test_window_with_devices(cx, Box::new(fs::MockBackend::default()), device.devices());
    open(cx, window, &view, &storage);
    select(cx, &view, &["Old"]);
    cx.update(|cx| {
        view.update(cx, |this, _| {
            let items = this.panel_selected_portable(PanelId::from(0));
            this.queue_portable_delete(items);
        })
    });
    let done = finish(cx, &view);
    apply(cx, window, &view, done);
    assert_eq!(names(cx, &view), ["keep.txt"]);

    device.mock.set_access(StorageAccess::ReadOnly);
    cx.update(|cx| {
        view.update(cx, |this, _| {
            this.locations.portable_device_worker.reload(&storage.key());
            this.poll_backend();
        })
    });
    select(cx, &view, &["keep.txt"]);
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.run_action("file.delete", window, cx);
            assert_eq!(
                this.chrome.status_message.as_deref(),
                Some("Items on Internal shared storage cannot be deleted")
            );
            this.run_action("file.new-folder", window, cx);
            assert_eq!(
                this.chrome.status_message.as_deref(),
                Some("Internal shared storage is read-only")
            );
            this.run_action("file.duplicate", window, cx);
            assert_eq!(
                this.chrome.status_message.as_deref(),
                Some("That isn't available on a portable device")
            );
        });
    })
    .unwrap();
    assert!(device
        .mock
        .exists(&device.mock.child(&storage, "keep.txt").unwrap()));
}

#[gpui_kit::test]
fn locked_and_disconnected_devices_explain_themselves_and_recover(cx: &mut TestAppContext) {
    let _config = isolated_config("portable-locked");
    let device = Device::attach();
    device.mock.set_locked(true);
    let root = device.mock.device_root();
    let (window, view) =
        tab_test_window_with_devices(cx, Box::new(fs::MockBackend::default()), device.devices());
    open(cx, window, &view, &root);
    cx.update_window(window, |_, window, cx| {
        let state = window.find("p0-portable-state");
        assert!(state.visible());
        let message = view
            .read(cx)
            .portable_empty_state(PanelId::from(0))
            .unwrap()
            .0;
        assert!(message.contains("Unlock it"), "{message}");
        device.mock.set_locked(false);
        window.click("p0-portable-state-action", cx);
        view.update(cx, |this, _| this.poll_backend());
        window.render_frame(cx);
        assert!(window.try_find("p0-portable-state").is_none());
    })
    .unwrap();
    assert_eq!(names(cx, &view), ["Internal shared storage"]);

    device.mock.unplug();
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, _| {
            this.locations.portable_device_worker.request_discovery();
            this.poll_backend();
        });
        window.render_frame(cx);
        let message = view
            .read(cx)
            .portable_empty_state(PanelId::from(0))
            .unwrap()
            .0;
        assert!(message.contains("disconnected"), "{message}");
        window.click("p0-portable-state-action", cx);
        assert_eq!(view.read(cx).panels[&PanelId::from(0)].current, "This PC");
    })
    .unwrap();
}

#[gpui_kit::test]
fn device_items_copied_in_drift_paste_into_a_pc_folder(cx: &mut TestAppContext) {
    let _config = isolated_config("portable-clipboard");
    let device = Device::attach();
    let storage = device.mock.storage_root();
    device.mock.file(&storage, "clip.jpg", b"clip");
    let pc = fixture_dir("portable-clipboard");
    let rows = fs::ListingPort::read_dir(
        &mut fs::RealBackend::new(),
        &pc,
        fs::ListingOptions::default(),
    );
    let (window, view) = tab_test_window_with_devices(
        cx,
        Box::new(fs::MockBackend::seeded(&pc, rows)),
        device.devices(),
    );
    open(cx, window, &view, &storage);
    select(cx, &view, &["clip.jpg"]);
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.run_action("file.cut", window, cx);
            assert!(this.locations.portable_clipboard.is_some());
            this.panel_navigate_path(PanelId::from(0), &pc, cx);
            this.run_action("file.paste", window, cx);
        });
    })
    .unwrap();
    let done = finish(cx, &view);
    apply(cx, window, &view, done);
    assert_eq!(std::fs::read(pc.join("clip.jpg")).unwrap(), b"clip");
    assert!(
        device.mock.child(&storage, "clip.jpg").is_none(),
        "cut moves"
    );
    cx.update(|cx| assert!(view.read(cx).locations.portable_clipboard.is_none()));
    let _ = std::fs::remove_dir_all(pc);
}

#[gpui_kit::test]
fn dragging_device_rows_onto_a_pc_folder_copies_them(cx: &mut TestAppContext) {
    let _config = isolated_config("portable-drag");
    let device = Device::attach();
    let storage = device.mock.storage_root();
    device.mock.file(&storage, "drag.jpg", b"dragged");
    let pc = fixture_dir("portable-drag");
    let (window, view) =
        tab_test_window_with_devices(cx, Box::new(fs::MockBackend::default()), device.devices());
    open(cx, window, &view, &storage);
    select(cx, &view, &["drag.jpg"]);
    cx.update(|cx| {
        view.update(cx, |this, cx| {
            let payload = FileDrag {
                paths: Vec::new(),
                folders: Vec::new(),
                portable: this.panel_selected_portable(PanelId::from(0)),
            };
            // A drop that lands nowhere uses up its device items, so a later
            // drop from another app cannot copy them by mistake.
            let paths = crate::portable_ui::drag_sources(&payload);
            this.drop_paths_on_item(paths, None, false, drag_cue::DropEffect::Copy, cx);
            assert!(crate::portable_ui::take_dropped().is_empty());

            // What a drop handler does with the payload.
            let paths = crate::portable_ui::drag_sources(&payload);
            this.queue_drag_drop(paths, pc.to_path_buf(), drag_cue::DropEffect::Move);
        })
    });
    let done = finish(cx, &view);
    apply(cx, window, &view, done);
    assert_eq!(std::fs::read(pc.join("drag.jpg")).unwrap(), b"dragged");
    assert!(
        device.mock.child(&storage, "drag.jpg").is_some(),
        "leaving a device copies, like leaving a drive"
    );
    let _ = std::fs::remove_dir_all(pc);
}

#[gpui_kit::test]
fn opening_a_non_folder_item_at_the_device_root_reports_instead_of_recursing(
    cx: &mut TestAppContext,
) {
    let _config = isolated_config("portable-root-file");
    let device = Device::attach();
    let root = device.mock.device_root();
    device.mock.file(&root, "Camera settings", b"");
    let (window, view) =
        tab_test_window_with_devices(cx, Box::new(fs::MockBackend::default()), device.devices());
    open(cx, window, &view, &root);
    select(cx, &view, &["Camera settings"]);
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.run_action("file.open", window, cx);
            assert_eq!(
                this.chrome.status_message.as_deref(),
                Some("Camera settings can't be opened")
            );
            // Enter goes through the panel's own open; it must end too.
            this.panel_open_selected(PanelId::from(0), cx);
        });
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_filter_that_hides_device_rows_offers_clear_filters(cx: &mut TestAppContext) {
    let _config = isolated_config("portable-filter");
    let device = Device::attach();
    let storage = device.mock.storage_root();
    device.mock.file(&storage, "photo.jpg", b"x");
    let (window, view) =
        tab_test_window_with_devices(cx, Box::new(fs::MockBackend::default()), device.devices());
    open(cx, window, &view, &storage);
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, _| {
            this.panels
                .get_mut(&PanelId::from(0))
                .unwrap()
                .listing
                .file_query = "zzz".into();
        });
        window.render_frame(cx);
        assert!(view
            .read(cx)
            .portable_empty_state(PanelId::from(0))
            .is_none());
        assert!(window.try_find("p0-portable-state").is_none());
        assert!(window.find("p0-clear-filters").visible());
    })
    .unwrap();
}

/// Issue #8: copy/paste between two folders on a Nextcloud account.
#[gpui_kit::test]
fn copy_paste_between_server_folders_copies_and_undo_removes_the_copy(cx: &mut TestAppContext) {
    let _config = isolated_config("server-copy-paste");
    let device = Device::nextcloud();
    device.mock.set_caps(DeviceCaps {
        move_objects: true,
        copy_objects: true,
        recursive_delete: true,
    });
    let storage = device.mock.storage_root();
    let source = device.mock.folder(&storage, "Source");
    let destination = device.mock.folder(&storage, "Destination");
    device.mock.file(&source, "report.txt", b"report");
    let (window, view) =
        tab_test_window_with_devices(cx, Box::new(fs::MockBackend::default()), device.devices());
    open(cx, window, &view, &source);
    assert_eq!(names(cx, &view), ["report.txt"]);
    select(cx, &view, &["report.txt"]);
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.run_action("file.copy", window, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    open(cx, window, &view, &destination);
    assert!(names(cx, &view).is_empty());
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.run_action("file.paste", window, cx);
        });
    })
    .unwrap();
    let done = finish(cx, &view);
    apply(cx, window, &view, done);
    assert_eq!(device.mock.names(&destination), ["report.txt"]);
    assert_eq!(device.mock.names(&source), ["report.txt"]);
    let copied = device.mock.child(&destination, "report.txt").unwrap();
    assert_eq!(device.mock.data(&copied).unwrap(), b"report");
    assert_eq!(names(cx, &view), ["report.txt"]);

    cx.update(|cx| {
        view.update(cx, |this, _| {
            this.queue_file_history(file_history::HistoryDirection::Undo)
        });
    });
    let undone = finish(cx, &view);
    apply(cx, window, &view, undone);
    assert!(
        device.mock.names(&destination).is_empty(),
        "undo removes the copy"
    );
    assert_eq!(
        device.mock.names(&source),
        ["report.txt"],
        "undo keeps the original"
    );

    cx.update(|cx| {
        view.update(cx, |this, _| {
            this.queue_file_history(file_history::HistoryDirection::Redo)
        });
    });
    let redone = finish(cx, &view);
    apply(cx, window, &view, redone);
    let recopied = device
        .mock
        .child(&destination, "report.txt")
        .expect("redo recreates the copied server item");
    assert_eq!(device.mock.data(&recopied).unwrap(), b"report");
    assert_eq!(device.mock.names(&source), ["report.txt"]);
}

/// Issue #16: redo also recreates a streamed copy on a device without native
/// copy support.
#[gpui_kit::test]
fn phone_copy_history_undo_and_redo_restore_the_copy(cx: &mut TestAppContext) {
    let _config = isolated_config("phone-copy-redo");
    let device = Device::attach();
    let storage = device.mock.storage_root();
    let source = device.mock.folder(&storage, "Source");
    let destination = device.mock.folder(&storage, "Destination");
    device.mock.file(&source, "photo.jpg", b"photo");
    let (window, view) =
        tab_test_window_with_devices(cx, Box::new(fs::MockBackend::default()), device.devices());
    open(cx, window, &view, &source);
    select(cx, &view, &["photo.jpg"]);
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| this.run_action("file.copy", window, cx));
    })
    .unwrap();
    open(cx, window, &view, &destination);
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| this.run_action("file.paste", window, cx));
    })
    .unwrap();
    let done = finish(cx, &view);
    apply(cx, window, &view, done);
    assert_eq!(device.mock.names(&destination), ["photo.jpg"]);

    for direction in [
        file_history::HistoryDirection::Undo,
        file_history::HistoryDirection::Redo,
    ] {
        cx.update(|cx| {
            view.update(cx, |this, _| this.queue_file_history(direction));
        });
        let done = finish(cx, &view);
        apply(cx, window, &view, done);
    }
    let recopied = device
        .mock
        .child(&destination, "photo.jpg")
        .expect("redo recreates the streamed copy");
    assert_eq!(device.mock.data(&recopied).unwrap(), b"photo");
    assert_eq!(device.mock.names(&source), ["photo.jpg"]);
}

/// Issue #16: a failed within-server copy offers Retry, and Retry reuses the
/// conflict answer from the original attempt.
#[gpui_kit::test]
fn failed_server_copy_offers_retry_and_reuses_the_conflict_answer(cx: &mut TestAppContext) {
    let _config = isolated_config("server-copy-retry");
    let device = Device::nextcloud();
    let storage = device.mock.storage_root();
    let source = device.mock.folder(&storage, "Source");
    let destination = device.mock.folder(&storage, "Destination");
    device.mock.file(&source, "report.txt", b"new content");
    device.mock.file(&destination, "report.txt", b"old content");
    let (window, view) =
        tab_test_window_with_devices(cx, Box::new(fs::MockBackend::default()), device.devices());
    open(cx, window, &view, &source);
    select(cx, &view, &["report.txt"]);
    let sources = cx.update(|cx| view.read(cx).panel_selected_portable(PanelId::from(0)));
    let answers = std::collections::HashMap::from([(
        std::path::PathBuf::from(sources[0].item.display_path()),
        crate::fs::ConflictChoice::Replace,
    )]);
    device.mock.disconnect_after_bytes(4);
    view.update(cx, |this, _| {
        this.queue_portable_move_within_resolved(
            sources.clone(),
            destination.clone(),
            fs::TransferMode::Copy,
            Some(answers),
        );
    });
    let failed = finish(cx, &view);
    let retry = failed
        .details
        .as_ref()
        .and_then(|details| details.retry.clone())
        .expect("a failed within-server copy offers Retry");
    assert_eq!(retry.portable_sources.len(), 1);
    assert!(retry.conflict_resolution.is_some());
    apply(cx, window, &view, failed);

    device.mock.plug_in();
    view.update(cx, |this, _| {
        assert!(this.retry_portable_transfer(&retry));
    });
    let done = finish(cx, &view);
    apply(cx, window, &view, done);
    let replaced = device.mock.child(&destination, "report.txt").unwrap();
    assert_eq!(device.mock.data(&replaced).unwrap(), b"new content");
    assert_eq!(device.mock.names(&destination), ["report.txt"]);
}

/// Issue #8: `file.copy-next-panel` between two server-folder panels.
#[gpui_kit::test]
fn copy_to_neighbor_panel_between_server_folders_copies(cx: &mut TestAppContext) {
    let _config = isolated_config("server-copy-neighbor-panel");
    let device = Device::nextcloud();
    let storage = device.mock.storage_root();
    let source = device.mock.folder(&storage, "Source");
    let destination = device.mock.folder(&storage, "Destination");
    device.mock.file(&source, "report.txt", b"report");
    let (window, view) =
        tab_test_window_with_devices(cx, Box::new(fs::MockBackend::default()), device.devices());
    open(cx, window, &view, &source);
    assert_eq!(names(cx, &view), ["report.txt"]);
    select(cx, &view, &["report.txt"]);
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.split_active(PanelId::from(0), crate::SplitDir::SideBySide, window, cx);
            this.panel_navigate(PanelId::from(1), &destination.key(), cx);
            this.poll_backend();
            this.active = PanelId::from(0);
            this.run_action("file.copy-next-panel", window, cx);
        });
    })
    .unwrap();
    let done = finish(cx, &view);
    apply(cx, window, &view, done);
    assert_eq!(device.mock.names(&destination), ["report.txt"]);
    assert_eq!(device.mock.names(&source), ["report.txt"]);
}

/// Issue #8: Ctrl-dragging a server item onto another server folder copies.
#[gpui_kit::test]
fn ctrl_drop_between_server_folders_copies(cx: &mut TestAppContext) {
    let _config = isolated_config("server-copy-drag");
    let device = Device::nextcloud();
    let storage = device.mock.storage_root();
    let source = device.mock.folder(&storage, "Source");
    let destination = device.mock.folder(&storage, "Destination");
    device.mock.file(&source, "report.txt", b"report");
    let (window, view) =
        tab_test_window_with_devices(cx, Box::new(fs::MockBackend::default()), device.devices());
    open(cx, window, &view, &source);
    select(cx, &view, &["report.txt"]);
    let portable = cx.update(|cx| view.read(cx).panel_selected_portable(PanelId::from(0)));
    assert_eq!(portable.len(), 1);

    // Ctrl makes the drag cue and status hint promise a copy.
    let control = gpui_kit::Modifiers {
        control: true,
        ..Default::default()
    };
    assert_eq!(
        drag_cue::DropEffect::for_modifiers(control, fs::TransferMode::Move),
        drag_cue::DropEffect::Copy
    );
    cx.update_window(window, |_, _, cx| {
        view.update(cx, |this, cx| {
            this.track_drag_cue(PanelId::from(0), true, 1, fs::TransferMode::Move, cx);
        });
        assert_eq!(
            view.read(cx)
                .panel_drag_hint(PanelId::from(0), control)
                .as_deref(),
            Some("Drop to copy 1 item · Shift to move · Alt for shortcuts")
        );
    })
    .unwrap();

    open(cx, window, &view, &destination);
    assert!(names(cx, &view).is_empty());
    cx.update(|cx| {
        view.update(cx, |this, _| {
            let payload = FileDrag {
                paths: Vec::new(),
                folders: Vec::new(),
                portable: portable.clone(),
            };
            let paths = crate::portable_ui::drag_sources(&payload);
            this.drop_into_panel(PanelId::from(0), paths, drag_cue::DropEffect::Copy);
        });
    });
    let done = finish(cx, &view);
    apply(cx, window, &view, done);
    assert_eq!(
        device.mock.names(&destination),
        ["report.txt"],
        "the dropped item is in the destination"
    );
    assert_eq!(
        device.mock.names(&source),
        ["report.txt"],
        "a Ctrl+drop formatted as Copy keeps the source folder's original"
    );
}

/// Issue #8: Ctrl-dropping onto the item's own folder asks about the clash
/// instead of silently ignoring the copy drop.
#[gpui_kit::test]
fn ctrl_drop_onto_the_same_folder_copies_with_clash_handling(cx: &mut TestAppContext) {
    let _config = isolated_config("server-copy-same-folder");
    let device = Device::nextcloud();
    let storage = device.mock.storage_root();
    let source = device.mock.folder(&storage, "Source");
    device.mock.file(&source, "report.txt", b"report");
    let (window, view) =
        tab_test_window_with_devices(cx, Box::new(fs::MockBackend::default()), device.devices());
    open(cx, window, &view, &source);
    select(cx, &view, &["report.txt"]);
    cx.update(|cx| {
        view.update(cx, |this, _| {
            let payload = FileDrag {
                paths: Vec::new(),
                folders: Vec::new(),
                portable: this.panel_selected_portable(PanelId::from(0)),
            };
            let paths = crate::portable_ui::drag_sources(&payload);
            this.drop_into_panel(PanelId::from(0), paths, drag_cue::DropEffect::Copy);
        });
    });
    let asked = finish(cx, &view);
    assert!(
        asked.conflict.is_some(),
        "the copy job asks about the clash with the original"
    );
    assert_eq!(device.mock.names(&source), ["report.txt"]);
}

/// Issue #8: a folder row inside a server panel is a drop target.
#[gpui_kit::test]
fn dropping_on_a_server_folder_row_moves_into_that_folder(cx: &mut TestAppContext) {
    let _config = isolated_config("server-row-drop");
    let device = Device::nextcloud();
    let storage = device.mock.storage_root();
    let source = device.mock.folder(&storage, "Source");
    let destination = device.mock.folder(&storage, "Destination");
    let inner = device.mock.folder(&destination, "Inner");
    device.mock.file(&source, "report.txt", b"report");
    let (window, view) =
        tab_test_window_with_devices(cx, Box::new(fs::MockBackend::default()), device.devices());
    open(cx, window, &view, &source);
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.split_active(PanelId::from(0), crate::SplitDir::SideBySide, window, cx);
            this.panel_navigate(PanelId::from(1), &destination.key(), cx);
            this.poll_backend();
            this.active = PanelId::from(0);
        });
        window.render_frame(cx);
    })
    .unwrap();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let from = window.find("p0-row-0").bounds().center();
        let to = window.find("p1-row-0").bounds().center();
        window.drag(from, to, cx);
    })
    .unwrap();
    let done = finish(cx, &view);
    apply(cx, window, &view, done);
    assert_eq!(device.mock.names(&inner), ["report.txt"]);
    assert!(device.mock.names(&source).is_empty(), "a plain drag moves");
}

/// The documented workaround: server -> PC -> server.
#[gpui_kit::test]
fn copying_between_server_folders_through_a_pc_folder_works(cx: &mut TestAppContext) {
    let _config = isolated_config("server-copy-round-trip");
    let device = Device::nextcloud();
    let storage = device.mock.storage_root();
    let source = device.mock.folder(&storage, "Source");
    let destination = device.mock.folder(&storage, "Destination");
    device.mock.file(&source, "report.txt", b"report");
    let pc = fixture_dir("server-copy-round-trip");
    let (window, view) =
        tab_test_window_with_devices(cx, Box::new(fs::MockBackend::default()), device.devices());
    open(cx, window, &view, &source);
    select(cx, &view, &["report.txt"]);
    cx.update(|cx| {
        view.update(cx, |this, _| {
            let sources = this.panel_selected_portable(PanelId::from(0));
            this.queue_device_to_pc(sources, pc.to_path_buf(), fs::TransferMode::Copy);
        });
    });
    let done = finish(cx, &view);
    apply(cx, window, &view, done);
    assert_eq!(std::fs::read(pc.join("report.txt")).unwrap(), b"report");

    open(cx, window, &view, &destination);
    cx.update(|cx| {
        view.update(cx, |this, _| {
            this.queue_pc_to_device(
                vec![pc.join("report.txt")],
                destination.clone(),
                fs::TransferMode::Copy,
            );
        });
    });
    let done = finish(cx, &view);
    apply(cx, window, &view, done);
    assert_eq!(device.mock.names(&destination), ["report.txt"]);
    assert_eq!(device.mock.names(&source), ["report.txt"]);
    let _ = std::fs::remove_dir_all(pc);
}

/// Issue #15: cutting on one server account and pasting on another moves
/// the item, streaming the copy before deleting the source, and undo/redo
/// put it back and move it again.
#[gpui_kit::test]
fn move_paste_between_server_accounts_moves_and_undo_restores(cx: &mut TestAppContext) {
    let _config = isolated_config("server-move-paste");
    let first = Device::nextcloud();
    let second = Device {
        mock: MockBackend::nextcloud_named("dav:other", "Other cloud"),
    };
    let source_storage = first.mock.storage_root();
    let destination_storage = second.mock.storage_root();
    let source = first.mock.folder(&source_storage, "Source");
    let destination = second.mock.folder(&destination_storage, "Destination");
    first.mock.file(&source, "report.txt", b"report");
    let devices: Arc<dyn PortableBackend> = Arc::new(TwoServers {
        first: first.mock.clone(),
        second: second.mock.clone(),
    });
    let (window, view) =
        tab_test_window_with_devices(cx, Box::new(fs::MockBackend::default()), devices);
    open(cx, window, &view, &source);
    assert_eq!(names(cx, &view), ["report.txt"]);
    select(cx, &view, &["report.txt"]);
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.run_action("file.cut", window, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    open(cx, window, &view, &destination);
    assert!(names(cx, &view).is_empty());
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.run_action("file.paste", window, cx);
        });
    })
    .unwrap();
    let done = finish(cx, &view);
    apply(cx, window, &view, done);
    assert_eq!(second.mock.names(&destination), ["report.txt"]);
    assert_eq!(
        second
            .mock
            .data(&second.mock.child(&destination, "report.txt").unwrap())
            .unwrap(),
        b"report"
    );
    assert!(
        first.mock.names(&source).is_empty(),
        "the moved item leaves the source server"
    );
    assert_eq!(names(cx, &view), ["report.txt"]);

    cx.update(|cx| {
        view.update(cx, |this, _| {
            this.queue_file_history(file_history::HistoryDirection::Undo)
        });
    });
    let undone = finish(cx, &view);
    apply(cx, window, &view, undone);
    assert_eq!(first.mock.names(&source), ["report.txt"]);
    assert_eq!(
        first
            .mock
            .data(&first.mock.child(&source, "report.txt").unwrap())
            .unwrap(),
        b"report"
    );
    assert!(second.mock.names(&destination).is_empty());

    cx.update(|cx| {
        view.update(cx, |this, _| {
            this.queue_file_history(file_history::HistoryDirection::Redo)
        });
    });
    let redone = finish(cx, &view);
    apply(cx, window, &view, redone);
    assert_eq!(second.mock.names(&destination), ["report.txt"]);
    assert!(first.mock.names(&source).is_empty());
}

/// Issue #17: creating an empty file and duplicating work on server folders.
#[gpui_kit::test]
fn server_new_file_and_duplicate_work_and_undo(cx: &mut TestAppContext) {
    let _config = isolated_config("server-new-file");
    let device = Device::nextcloud();
    let storage = device.mock.storage_root();
    let folder = device.mock.folder(&storage, "Source");
    device.mock.file(&folder, "report.txt", b"report");
    let (window, view) =
        tab_test_window_with_devices(cx, Box::new(fs::MockBackend::default()), device.devices());
    open(cx, window, &view, &folder);
    assert_eq!(names(cx, &view), ["report.txt"]);

    select(cx, &view, &["report.txt"]);
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| this.run_action("file.duplicate", window, cx));
    })
    .unwrap();
    let done = finish(cx, &view);
    apply(cx, window, &view, done);
    assert_eq!(names(cx, &view), ["report - Copy.txt", "report.txt"]);
    let copied = device.mock.child(&folder, "report - Copy.txt").unwrap();
    assert_eq!(device.mock.data(&copied).unwrap(), b"report");

    cx.update(|cx| {
        view.update(cx, |this, _| {
            this.queue_file_history(file_history::HistoryDirection::Undo)
        });
    });
    let undone = finish(cx, &view);
    apply(cx, window, &view, undone);
    assert_eq!(names(cx, &view), ["report.txt"]);

    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.run_action("file.new-file", window, cx);
            assert!(matches!(
                this.rename.prompt,
                Some(NamePrompt::PortableNewFile(_))
            ));
            this.rename.name.set_text("notes.txt".into());
            this.submit_name_prompt(window, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    cx.update(|cx| view.update(cx, |this, _| this.poll_backend()));
    assert_eq!(names(cx, &view), ["notes.txt", "report.txt"]);
    let created = device.mock.child(&folder, "notes.txt").unwrap();
    assert!(device.mock.data(&created).unwrap().is_empty());
}

/// Issue #17: batch rename and sequential rename work on server folders.
#[gpui_kit::test]
fn server_batch_and_sequential_rename_work(cx: &mut TestAppContext) {
    let _config = isolated_config("server-rename-modes");
    let device = Device::nextcloud();
    let storage = device.mock.storage_root();
    let folder = device.mock.folder(&storage, "Source");
    device.mock.file(&folder, "report.txt", b"report");
    device.mock.file(&folder, "note.txt", b"note");
    let (window, view) =
        tab_test_window_with_devices(cx, Box::new(fs::MockBackend::default()), device.devices());
    open(cx, window, &view, &folder);
    select(cx, &view, &["report.txt", "note.txt"]);
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.run_action("rename.batch", window, cx);
            assert!(this.overlays.is(crate::Overlay::Rename));
            this.rename.find.set_text("report".into());
            this.rename.replace.set_text("summary".into());
            this.rename_commit(cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    cx.update(|cx| view.update(cx, |this, _| this.poll_backend()));
    assert_eq!(device.mock.names(&folder), ["note.txt", "summary.txt"]);
    assert_eq!(names(cx, &view), ["note.txt", "summary.txt"]);
    assert_eq!(
        device
            .mock
            .data(&device.mock.child(&folder, "summary.txt").unwrap())
            .unwrap(),
        b"report"
    );

    select(cx, &view, &["note.txt", "summary.txt"]);
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.run_action("rename.sequential", window, cx);
            assert!(matches!(
                this.rename.prompt,
                Some(NamePrompt::PortableRenameSequence { index: 0, .. })
            ));
            this.rename.name.set_text("first.txt".into());
            this.submit_name_prompt(window, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            assert!(matches!(
                this.rename.prompt,
                Some(NamePrompt::PortableRenameSequence { index: 1, .. })
            ));
            this.rename.name.set_text("second.txt".into());
            this.submit_name_prompt(window, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    cx.update(|cx| view.update(cx, |this, _| this.poll_backend()));
    assert_eq!(device.mock.names(&folder), ["first.txt", "second.txt"]);
}

/// Issue #17: compressing and extracting zip archives works on server folders.
#[gpui_kit::test]
fn server_compress_and_extract_work(cx: &mut TestAppContext) {
    let _config = isolated_config("server-archives");
    let device = Device::nextcloud();
    let storage = device.mock.storage_root();
    let folder = device.mock.folder(&storage, "Source");
    let sub = device.mock.folder(&folder, "sub");
    device.mock.file(&folder, "a.txt", b"alpha");
    device.mock.file(&sub, "inner.txt", b"inside");
    let (window, view) =
        tab_test_window_with_devices(cx, Box::new(fs::MockBackend::default()), device.devices());
    open(cx, window, &view, &folder);
    select(cx, &view, &["a.txt", "sub"]);
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| this.run_action("file.compress", window, cx));
    })
    .unwrap();
    let done = finish(cx, &view);
    apply(cx, window, &view, done);
    assert_eq!(device.mock.names(&folder), ["Source.zip", "a.txt", "sub"]);
    let archive = device.mock.child(&folder, "Source.zip").unwrap();
    let bytes = device.mock.data(&archive).unwrap();
    let zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut entries: Vec<_> = zip.file_names().map(str::to_string).collect();
    entries.sort();
    assert_eq!(entries, ["a.txt", "sub/", "sub/inner.txt"]);

    select(cx, &view, &["Source.zip"]);
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.run_action("file.extract-folder", window, cx)
        });
    })
    .unwrap();
    let done = finish(cx, &view);
    apply(cx, window, &view, done);
    assert!(device.mock.child(&folder, "Source").is_some());
    let extracted = device.mock.child(&folder, "Source").unwrap();
    assert_eq!(
        device
            .mock
            .data(&device.mock.child(&extracted, "a.txt").unwrap())
            .unwrap(),
        b"alpha"
    );

    select(cx, &view, &["Source.zip"]);
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.run_action("file.extract-here", window, cx)
        });
    })
    .unwrap();
    let done = finish(cx, &view);
    apply(cx, window, &view, done);
    assert_eq!(
        device
            .mock
            .data(&device.mock.child(&folder, "a - Copy.txt").unwrap())
            .unwrap(),
        b"alpha"
    );
    assert!(device.mock.child(&folder, "sub - Copy").is_some());
}

/// Issue #14: a server image thumbnail decodes from the portable session.
#[gpui_kit::test]
fn server_image_thumbnail_decodes_from_session_bytes(cx: &mut TestAppContext) {
    let _config = isolated_config("server-thumbnail");
    let device = Device::nextcloud();
    let storage = device.mock.storage_root();
    let mut png = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        64,
        32,
        image::Rgba([20, 80, 160, 255]),
    ))
    .write_to(&mut png, image::ImageFormat::Png)
    .unwrap();
    let photo = device
        .mock
        .file(&storage, "photo.png", png.get_ref().as_slice());
    let (_window, view) =
        tab_test_window_with_devices(cx, Box::new(fs::MockBackend::default()), device.devices());
    view.update(cx, |this, _| {
        assert!(this
            .listing_portable_thumbnail_for(&photo, None, Some(png.get_ref().len() as u64), false)
            .is_none());
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let image = view.update(cx, |this, _| {
            this.poll_backend();
            this.listing_portable_thumbnail_for(
                &photo,
                None,
                Some(png.get_ref().len() as u64),
                false,
            )
        });
        if image.is_some() {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the server image thumbnail never arrived"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// Issue #14: a server folder's inspector lists its children.
#[gpui_kit::test]
fn server_folder_inspector_lists_children_from_the_portable_session(cx: &mut TestAppContext) {
    let _config = isolated_config("server-inspector-children");
    let device = Device::nextcloud();
    let storage = device.mock.storage_root();
    let folder = device.mock.folder(&storage, "Source");
    device.mock.file(&folder, "inner.txt", b"inner");
    let (window, view) =
        tab_test_window_with_devices(cx, Box::new(fs::MockBackend::default()), device.devices());
    open(cx, window, &view, &storage);
    cx.update(|cx| {
        view.update(cx, |this, _| {
            let entries = this.panel_entries(PanelId::from(0));
            let id = entries
                .iter()
                .position(|entry| entry.view.name.as_ref() == "Source")
                .unwrap();
            let entry = entries[id].clone();
            let panel = this.panels.get_mut(&PanelId::from(0)).unwrap();
            let location = panel.location_of(&entry);
            panel.selection.select_only(location);
            panel.preview = Some(id);
        });
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let shown = cx
            .update_window(window, |_, window, cx| {
                view.update(cx, |this, cx| {
                    let pane = this.preview_pane_el(
                        PanelId::from(0),
                        320.0,
                        None,
                        crate::preview::ImageTarget::from_bounds(320.0, 400.0, 1.0),
                        window,
                        cx,
                    );
                    assert!(pane.is_some(), "the server folder preview pane renders");
                    this.poll_backend();
                    this.datasets.get(&folder.key()).is_some_and(|rows| {
                        rows.iter()
                            .any(|entry| entry.view.name.as_ref() == "inner.txt")
                    })
                })
            })
            .unwrap();
        if shown {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the server folder inspector never listed inner.txt"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// Issue #12: right-dragging a server file onto another server panel opens
/// the drop menu and copies or moves the item.
#[gpui_kit::test]
fn right_dragging_server_items_uses_the_drop_menu(cx: &mut TestAppContext) {
    use gpui_kit::{MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent};

    let _config = isolated_config("server-right-drag");
    let device = Device::nextcloud();
    let storage = device.mock.storage_root();
    let source = device.mock.folder(&storage, "Source");
    let destination = device.mock.folder(&storage, "Destination");
    device.mock.file(&source, "copy.txt", b"copy");
    device.mock.file(&source, "move.txt", b"move");
    let (window, view) =
        tab_test_window_with_devices(cx, Box::new(fs::MockBackend::default()), device.devices());
    open(cx, window, &view, &source);
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panels
                .get_mut(&PanelId::from(0))
                .unwrap()
                .view_options
                .view = ViewMode::Details;
            this.split_active(PanelId::from(0), crate::SplitDir::SideBySide, window, cx);
            this.panel_navigate(PanelId::from(1), &destination.key(), cx);
            this.poll_backend();
            this.active = PanelId::from(0);
        });
        window.render_frame(cx);
    })
    .unwrap();

    for (name, row, command) in [
        ("copy.txt", 0usize, "drop-menu-copy"),
        ("move.txt", 1, "drop-menu-move"),
    ] {
        cx.update_window(window, |_, window, cx| {
            view.update(cx, |this, _| {
                this.poll_backend();
                this.set_panel_selection(PanelId::from(0), &[row], None);
            });
            window.render_frame(cx);
            let from = window
                .find(SharedString::from(format!("p0-row-{row}")))
                .bounds()
                .center();
            let to = window.find("p1-content-background").bounds().center();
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
            assert!(window.try_find("right-drag-ghost").is_some());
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
            assert!(window.try_find("drop-menu").is_some());
            window.click(command, cx);
            window.render_frame(cx);
        })
        .unwrap();
        let done = finish(cx, &view);
        apply(cx, window, &view, done);
        assert_eq!(
            device
                .mock
                .data(&device.mock.child(&destination, name).unwrap())
                .unwrap(),
            if name == "copy.txt" {
                b"copy".as_slice()
            } else {
                b"move".as_slice()
            }
        );
    }
    assert!(device.mock.child(&source, "copy.txt").is_some());
    assert!(device.mock.child(&source, "move.txt").is_none());
}

/// Issue #12: resting a right drag on a server folder row springs it open.
#[gpui_kit::test]
fn resting_a_right_drag_on_a_server_folder_row_opens_it(cx: &mut TestAppContext) {
    use gpui_kit::{MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent};

    let _config = isolated_config("server-spring-folder");
    let device = Device::nextcloud();
    let storage = device.mock.storage_root();
    let source = device.mock.folder(&storage, "Source");
    let target = device.mock.folder(&storage, "Target");
    device.mock.file(&source, "photo.txt", b"photo");
    device.mock.file(&target, "inside.txt", b"inside");
    let (window, view) =
        tab_test_window_with_devices(cx, Box::new(fs::MockBackend::default()), device.devices());
    open(cx, window, &view, &source);
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panels
                .get_mut(&PanelId::from(0))
                .unwrap()
                .view_options
                .view = ViewMode::Details;
            this.split_active(PanelId::from(0), crate::SplitDir::SideBySide, window, cx);
            this.panels
                .get_mut(&PanelId::from(1))
                .unwrap()
                .view_options
                .view = ViewMode::Details;
            this.panel_navigate(PanelId::from(1), &storage.key(), cx);
            this.poll_backend();
            this.active = PanelId::from(0);
        });
        window.render_frame(cx);
    })
    .unwrap();
    let target_row = cx
        .update_window(window, |_, window, cx| {
            let row = view.update(cx, |this, _| {
                this.poll_backend();
                let row = this
                    .panel_visible(PanelId::from(1))
                    .into_iter()
                    .position(|(_, entry)| entry.view.name.as_ref() == "Target")
                    .unwrap();
                this.set_panel_selection(PanelId::from(0), &[0], None);
                row
            });
            window.render_frame(cx);
            let from = window.find("p0-row-0").bounds().center();
            let to = window
                .find(SharedString::from(format!("p1-row-{row}")))
                .bounds()
                .center();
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
            to
        })
        .unwrap();
    cx.executor()
        .advance_clock(crate::spring_folders::SPRING_DELAY + std::time::Duration::from_millis(50));
    cx.run_until_parked();
    cx.update(|cx| {
        let view = view.read(cx);
        assert_eq!(view.panels[&PanelId::from(1)].current, target.key());
    });
    cx.update_window(window, |_, window, cx| {
        window.dispatch_event(
            MouseUpEvent {
                button: MouseButton::Right,
                position: target_row,
                modifiers: Default::default(),
                click_count: 1,
            }
            .to_platform_input(),
            cx,
        );
        window.render_frame(cx);
        if window.try_find("drop-menu").is_some() {
            window.click("drop-menu-cancel", cx);
        }
    })
    .unwrap();
}

/// Issue #17: Properties shows server item details in the app.
#[gpui_kit::test]
fn server_properties_open_in_an_in_app_dialog(cx: &mut TestAppContext) {
    let _config = isolated_config("server-properties");
    let device = Device::nextcloud();
    let storage = device.mock.storage_root();
    let folder = device.mock.folder(&storage, "Source");
    device.mock.file(&folder, "report.txt", b"report");
    let (window, view) =
        tab_test_window_with_devices(cx, Box::new(fs::MockBackend::default()), device.devices());
    open(cx, window, &view, &folder);
    select(cx, &view, &["report.txt"]);
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.run_action("file.properties", window, cx);
            assert!(this.overlays.is(crate::Overlay::ServerProperties));
            let properties = this.servers.properties.as_ref().unwrap();
            assert_eq!(properties.title, "report.txt");
            assert!(properties
                .rows
                .iter()
                .any(|(label, value)| label == "Location" && value.ends_with("Source/report.txt")));
        });
        window.render_frame(cx);
        assert!(window.find("server-properties-dialog").visible());
        window.click("server-properties-close", cx);
    })
    .unwrap();
    cx.update(|cx| {
        assert!(!view.read(cx).overlays.is(crate::Overlay::ServerProperties));
    });
}

/// Issue #17: intentionally unsupported server actions are hidden and explain
/// themselves rather than showing the generic refusal.
#[gpui_kit::test]
fn unsupported_server_actions_are_hidden_and_explained(cx: &mut TestAppContext) {
    let _config = isolated_config("server-unsupported-actions");
    let device = Device::nextcloud();
    let storage = device.mock.storage_root();
    let folder = device.mock.folder(&storage, "Source");
    let (window, view) =
        tab_test_window_with_devices(cx, Box::new(fs::MockBackend::default()), device.devices());
    open(cx, window, &view, &folder);
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            let palette = this.palette_items();
            for hidden in ["file.reveal", "file.terminal", "file.pin"] {
                assert!(
                    !palette.iter().any(|(id, _)| id == hidden),
                    "{hidden} should be hidden on a server folder"
                );
            }
            this.run_action("file.terminal", window, cx);
            let message = this.chrome.status_message.clone().unwrap();
            assert!(message.contains("Terminal"), "{message}");
            assert!(
                !message.contains("isn't available on a server yet"),
                "{message}"
            );
            this.run_action("file.reveal", window, cx);
            let message = this.chrome.status_message.clone().unwrap();
            assert!(message.contains("File Explorer"), "{message}");
            this.run_action("file.pin", window, cx);
            let message = this.chrome.status_message.clone().unwrap();
            assert!(message.contains("pinned"), "{message}");
        });
    })
    .unwrap();
}

/// Issue #17: server rows open a context menu with extract actions and without
/// unsupported local-only actions.
#[gpui_kit::test]
fn server_context_menu_lists_extract_and_hides_unsupported(cx: &mut TestAppContext) {
    let _config = isolated_config("server-context-menu");
    let device = Device::nextcloud();
    let storage = device.mock.storage_root();
    let folder = device.mock.folder(&storage, "Source");
    let mut bytes = Vec::new();
    {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut bytes));
        zip.start_file("a.txt", zip::write::SimpleFileOptions::default())
            .unwrap();
        std::io::Write::write_all(&mut zip, b"alpha").unwrap();
        zip.finish().unwrap();
    }
    device.mock.file(&folder, "pack.zip", &bytes);
    let (window, view) =
        tab_test_window_with_devices(cx, Box::new(fs::MockBackend::default()), device.devices());
    open(cx, window, &view, &folder);
    let row_index = cx.update(|cx| {
        view.read(cx)
            .panel_visible(PanelId::from(0))
            .into_iter()
            .find(|(_, entry)| entry.view.name.as_ref() == "pack.zip")
            .map(|(index, _)| index)
            .unwrap()
    });
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panel_context_row(PanelId::from(0), row_index, cx);
            this.open_pending_context_menu((100.0, 100.0), window, cx);
            let labels: Vec<String> = this
                .filtered_context_menu_entries()
                .into_iter()
                .map(|entry| entry.label.clone())
                .collect();
            assert!(
                labels.iter().any(|label| label == "Extract here"),
                "{labels:?}"
            );
            assert!(
                labels
                    .iter()
                    .any(|label| label == "Extract to a new folder"),
                "{labels:?}"
            );
            assert!(
                labels.iter().any(|label| label == "Compress to ZIP file"),
                "{labels:?}"
            );
            assert!(
                !labels
                    .iter()
                    .any(|label| label == "Open in Terminal" || label == "Show in File Explorer"),
                "{labels:?}"
            );
            this.close_overlays();
        });
    })
    .unwrap();
}

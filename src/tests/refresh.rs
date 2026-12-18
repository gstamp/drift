//! A refresh keeps the folder on screen: while the new read is queued the
//! panel shows the previous rows, so the listing does not blink to "Reading
//! folder…" and the scroll position survives.

use super::*;
use crate::panels::PanelId;
use crate::EntryView;
use std::sync::{Arc, Mutex};

/// A backend whose reads stay queued until the test releases them, like a
/// real read on a worker thread.
#[derive(Default)]
struct DeferredState {
    disk: HashMap<PathBuf, Vec<FileEntry>>,
    cache: HashMap<PathBuf, Vec<FileEntry>>,
    pending: HashSet<PathBuf>,
    sizing: HashSet<PathBuf>,
    release: bool,
}

#[derive(Clone, Default)]
struct DeferredBackend(Arc<Mutex<DeferredState>>);

impl DeferredBackend {
    fn set_disk(&self, dir: &Path, rows: Vec<FileEntry>) {
        self.0.lock().unwrap().disk.insert(dir.to_path_buf(), rows);
    }
    fn release(&self) {
        self.0.lock().unwrap().release = true;
    }
}

impl fs::ListingPort for DeferredBackend {
    fn read_dir(&mut self, path: &Path, _: fs::ListingOptions) -> Vec<FileEntry> {
        let mut state = self.0.lock().unwrap();
        let rows = state.disk.get(path).cloned().unwrap_or_default();
        state.cache.insert(path.to_path_buf(), rows.clone());
        rows
    }
    fn cached_directory(&self, path: &Path, _: fs::ListingOptions) -> Option<Vec<FileEntry>> {
        self.0.lock().unwrap().cache.get(path).cloned()
    }
    fn request_directory_read(&mut self, path: &Path, _: fs::ListingOptions) -> bool {
        let mut state = self.0.lock().unwrap();
        if state.cache.contains_key(path) {
            return false;
        }
        state.pending.insert(path.to_path_buf());
        true
    }
    fn poll_directory_reads(&mut self) -> Vec<fs::DirectoryReadUpdate> {
        let mut state = self.0.lock().unwrap();
        if !state.release {
            return Vec::new();
        }
        let pending: Vec<PathBuf> = state.pending.drain().collect();
        pending
            .into_iter()
            .map(|path| {
                let rows = state.disk.get(&path).cloned().unwrap_or_default();
                state.cache.insert(path.clone(), rows.clone());
                fs::DirectoryReadUpdate { path, rows }
            })
            .collect()
    }
    fn directory_read_pending(&self, path: &Path) -> bool {
        self.0.lock().unwrap().pending.contains(path)
    }
}

impl fs::InvalidationPort for DeferredBackend {
    fn invalidate(&mut self, _: &crate::operation_impact::MutationImpact) {
        self.0.lock().unwrap().cache.clear();
    }
}

impl fs::FolderSizePort for DeferredBackend {
    fn request_sizes(&mut self, dir: &Path, names: Vec<String>) {
        let mut state = self.0.lock().unwrap();
        for name in names {
            state.sizing.insert(dir.join(name));
        }
    }
    fn poll_sizes(&mut self) -> Vec<fs::SizeUpdate> {
        Vec::new()
    }
    fn size_pending(&self, path: &Path) -> bool {
        self.0.lock().unwrap().sizing.contains(path)
    }
}

fn file_row(dir: &Path, name: &str) -> FileEntry {
    let mut entry = fs::entry_for_parts(
        name,
        false,
        1,
        None,
        None,
        None,
        crate::cloud_sync::CloudFileStatus::default(),
    );
    entry.path = Some(dir.join(name));
    entry
}

fn folder_row(dir: &Path, name: &str, bytes: Option<u64>) -> FileEntry {
    let mut entry = fs::entry_for_parts(
        name,
        true,
        0,
        None,
        None,
        None,
        crate::cloud_sync::CloudFileStatus::default(),
    );
    entry.path = Some(dir.join(name));
    if let Some(bytes) = bytes {
        entry.folder_totals = Some(crate::FolderTotals {
            bytes,
            folders: 0,
            files: 1,
            complete: true,
        });
        entry.view = EntryView {
            size: "42 KB".into(),
            folder_usage: "42 KB".into(),
            ..entry.view
        };
    }
    entry
}

fn listing(dir: &Path, count: usize, rename: Option<(&str, &str)>) -> Vec<FileEntry> {
    let mut rows = vec![folder_row(dir, "a-folder", None)];
    rows.extend((0..count).map(|index| {
        let name = format!("file-{index:04}.txt");
        let name = match rename {
            Some((from, to)) if from == name => to.to_string(),
            _ => name,
        };
        file_row(dir, &name)
    }));
    rows
}

fn names(view: &Entity<Drift>, cx: &mut TestAppContext) -> Vec<String> {
    view.read_with(cx, |this, _| {
        this.panel_visible(PanelId::from(0))
            .into_iter()
            .map(|(_, entry)| entry.view.name.to_string())
            .collect()
    })
}

fn open_details(
    cx: &mut TestAppContext,
    dir: &Path,
    backend: &DeferredBackend,
) -> (AnyWindowHandle, Entity<Drift>) {
    let (window, view) = tab_test_window(cx, Box::new(backend.clone()));
    backend.release();
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), dir, cx);
            this.poll_backend();
            let panel = this.panels.get_mut(&PanelId::from(0)).unwrap();
            panel.view_options.view = ViewMode::Details;
            panel.view_options.sort_key = crate::SortKey::Name;
            panel.view_options.sort_asc = true;
            cx.notify();
        });
        window.render_frame(cx);
    })
    .unwrap();
    (window, view)
}

#[gpui_kit::test]
fn external_change_keeps_rows_and_scroll_until_the_new_read_lands(cx: &mut TestAppContext) {
    let _config = isolated_config("refresh-external");
    let dir = fixture_dir("refresh-external");
    let backend = DeferredBackend::default();
    backend.set_disk(&dir, listing(&dir, 300, None));
    let (window, view) = open_details(cx, &dir, &backend);
    assert_eq!(names(&view, cx).len(), 301);

    // The folder's size is known before the change.
    view.update(cx, |this, _| {
        let rows = this
            .datasets
            .get_mut(dir.to_string_lossy().as_ref())
            .unwrap();
        rows[0] = folder_row(&dir, "a-folder", Some(42_000));
    });

    let scroll = view.read_with(cx, |this, _| this.tab_scroll(PanelId::from(0), "details"));
    let row_height = view.read_with(cx, |this, _| this.settings.row_h());
    cx.update_window(window, |_, window, cx| {
        scroll.set_offset(point(px(0.0), px(-row_height * 150.0)));
        window.render_frame(cx);
    })
    .unwrap();
    let scrolled = scroll.offset().y;
    assert!(
        scrolled < px(-row_height * 100.0),
        "scrolled to {scrolled:?}"
    );

    // A file appears on disk. The watcher reports it; the read stays queued.
    let mut changed = listing(&dir, 300, None);
    changed.push(file_row(&dir, "zz-new.txt"));
    backend.set_disk(&dir, changed);
    backend.0.lock().unwrap().release = false;
    let (poll_tx, poll_rx) = std::sync::mpsc::channel();
    view.update(cx, |this, _| {
        this.directory_watch.poll_rx = poll_rx;
        this.directory_watch.poll_pending = true;
        this.directory_watch.stamps.insert(
            dir.to_path_buf(),
            crate::DirectoryStamp::Unavailable(std::io::ErrorKind::NotFound),
        );
    });
    poll_tx
        .send(vec![(
            dir.to_path_buf(),
            crate::DirectoryStamp::Unavailable(std::io::ErrorKind::PermissionDenied),
        )])
        .unwrap();
    view.update(cx, |this, _| {
        assert!(this.poll_backend(), "the change starts a refresh");
        assert!(this.backend.directory_read_pending(&dir));
    });

    // While the read is queued, the old rows stay, with no loading message,
    // and the scroll offset holds.
    cx.update_window(window, |_, window, cx| window.render_frame(cx))
        .unwrap();
    assert_eq!(names(&view, cx).len(), 301, "rows blanked during the read");
    assert_eq!(scroll.offset().y, scrolled, "scroll moved during the read");

    // The read lands: the new row appears, the folder keeps its last size
    // while it is recalculated, and the scroll offset holds.
    backend.release();
    view.update(cx, |this, _| {
        this.poll_backend();
        this.poll_backend();
    });
    cx.update_window(window, |_, window, cx| window.render_frame(cx))
        .unwrap();
    let after = names(&view, cx);
    assert_eq!(after.len(), 302);
    assert!(after.iter().any(|name| name == "zz-new.txt"));
    view.read_with(cx, |this, _| {
        let rows = this.datasets.get(dir.to_string_lossy().as_ref()).unwrap();
        let folder = rows.iter().find(|row| row.is_folder).unwrap();
        assert_eq!(folder.view.size.as_ref(), "42 KB", "the size flashed");
        assert!(folder.folder_totals.is_some());
    });
    assert_eq!(scroll.offset().y, scrolled, "scroll moved after the read");
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui_kit::test]
fn rename_refresh_keeps_rows_and_scroll_position(cx: &mut TestAppContext) {
    let _config = isolated_config("refresh-rename");
    let dir = fixture_dir("refresh-rename");
    let backend = DeferredBackend::default();
    backend.set_disk(&dir, listing(&dir, 300, None));
    let (window, view) = open_details(cx, &dir, &backend);

    let scroll = view.read_with(cx, |this, _| this.tab_scroll(PanelId::from(0), "details"));
    let row_height = view.read_with(cx, |this, _| this.settings.row_h());
    cx.update_window(window, |_, window, cx| {
        scroll.set_offset(point(px(0.0), px(-row_height * 200.0)));
        window.render_frame(cx);
    })
    .unwrap();
    let scrolled = scroll.offset().y;
    assert!(
        scrolled < px(-row_height * 150.0),
        "scrolled to {scrolled:?}"
    );

    // Rename a file in view, then refresh as the batch rename does.
    let from = dir.join("file-0200.txt");
    let to = dir.join("file-0200-renamed.txt");
    backend.set_disk(
        &dir,
        listing(&dir, 300, Some(("file-0200.txt", "file-0200-renamed.txt"))),
    );
    backend.0.lock().unwrap().release = false;
    view.update(cx, |this, _| {
        this.refresh_after_operation(crate::operation_impact::MutationImpact::from_changed_paths(
            [from.clone(), to.clone()],
            [(from.clone(), to.clone())],
        ));
        assert!(this.backend.directory_read_pending(&dir));
    });
    cx.update_window(window, |_, window, cx| window.render_frame(cx))
        .unwrap();
    assert_eq!(names(&view, cx).len(), 301, "rows blanked during the read");
    assert_eq!(scroll.offset().y, scrolled, "scroll moved during the read");

    backend.release();
    view.update(cx, |this, _| {
        this.poll_backend();
    });
    cx.update_window(window, |_, window, cx| window.render_frame(cx))
        .unwrap();
    let after = names(&view, cx);
    assert!(after.iter().any(|name| name == "file-0200-renamed.txt"));
    assert!(!after.iter().any(|name| name == "file-0200.txt"));
    assert_eq!(scroll.offset().y, scrolled, "scroll moved after the read");
    let _ = std::fs::remove_dir_all(dir);
}

/// A git status refresh for the same project keeps the folder badges on
/// screen until the new status lands, instead of clearing them first.
#[gpui_kit::test]
fn git_status_refresh_keeps_badges_until_the_new_status_lands(cx: &mut TestAppContext) {
    let _config = isolated_config("refresh-git-badges");
    let dir = fixture_dir("refresh-git-badges");
    gix::init(&dir).unwrap();
    std::fs::write(dir.join("sub").join("changed.txt"), "x").unwrap();
    let outside = fixture_dir("refresh-git-badges-outside");
    let (_window, view) = tab_test_window(cx, Box::new(fs::RealBackend::new()));
    let panel = PanelId::from(0);
    view.update(cx, |this, cx| {
        this.settings.show_git_status = true;
        this.panel_navigate_path(panel, &dir, cx);
        let snapshot = crate::git::snapshot_for_tests(&dir).expect("a git project");
        assert!(snapshot.entry_status_for(&dir.join("sub"), true).is_some());
        this.git.snapshots.insert(panel, snapshot);

        // Files change and the status is asked for again.
        this.request_git_statuses(true);
        assert!(this.git.status_pending.contains(&panel));
        assert!(
            this.git.snapshots.contains_key(&panel),
            "the badges blanked while the new status was read"
        );

        // A folder outside the project must not show the old project's badges.
        this.panel_navigate_path(panel, &outside, cx);
        this.request_git_statuses(true);
        assert!(!this.git.snapshots.contains_key(&panel));
    });
    let _ = std::fs::remove_dir_all(dir);
    let _ = std::fs::remove_dir_all(outside);
}

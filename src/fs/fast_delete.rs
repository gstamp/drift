//! Permanent delete without the Windows Shell.
//!
//! The Shell's delete engine counts everything first, then deletes one item
//! at a time and sends a change notification for each one. On a large build
//! folder that ran at about 1,400 items a second. This engine lists folders
//! with large-fetch `FindFirstFileExW`, deletes on a small pool of threads,
//! and removes each folder as soon as its last child is gone. Links
//! (symlinks and junctions) are removed, never followed.

use super::*;
use crate::operation_jobs::ProgressHandle;
use crate::platform::win32::file_delete as win32;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::PoisonError;
use std::time::Duration;

/// How often the coordinating thread reports progress and checks for cancel.
const TICK: Duration = Duration::from_millis(40);
/// A folder with more files than this shares them out between workers, so
/// one huge flat folder still deletes in parallel.
const CHUNK: usize = 256;
/// `IsReparseTagNameSurrogate`: the reparse point stands for another name
/// (symlink, junction). Other reparse points, such as cloud placeholders, are
/// ordinary files and folders.
const NAME_SURROGATE: u32 = 0x2000_0000;
const ATTR_READONLY: u32 = 0x1;
const ATTR_DIRECTORY: u32 = 0x10;
const ATTR_NORMAL: u32 = 0x80;

/// Worker threads for a delete. Deletes are bound by filesystem metadata
/// locks more than CPU, so a few threads capture most of the gain.
pub(crate) fn delete_threads() -> usize {
    std::thread::available_parallelism()
        .map_or(4, |count| count.get())
        .clamp(2, 8)
}

/// Whether the native engine can delete these paths. Recycle Bin items and
/// Shell namespace paths keep the Shell, which also updates the bin's index.
pub(crate) fn supports_native_delete(paths: &[PathBuf]) -> bool {
    paths.iter().all(|path| {
        path.is_absolute()
            && path.parent().is_some()
            && !path.to_string_lossy().starts_with("::")
            && !path.components().any(|component| {
                component
                    .as_os_str()
                    .to_string_lossy()
                    .eq_ignore_ascii_case("$Recycle.Bin")
            })
    })
}

/// A NUL-terminated wide path, always in the `\\?\` form.
type Wide = Vec<u16>;

fn join(parent: &[u16], name: &[u16]) -> Wide {
    let parent = &parent[..parent.len().saturating_sub(1)];
    let mut path = Vec::with_capacity(parent.len() + name.len() + 2);
    path.extend_from_slice(parent);
    path.push(b'\\' as u16);
    path.extend_from_slice(name);
    path.push(0);
    path
}

/// The path as the user knows it, without the `\\?\` prefix.
fn display(path: &[u16]) -> String {
    let text = String::from_utf16_lossy(&path[..path.len().saturating_sub(1)]);
    if let Some(unc) = text.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else if let Some(local) = text.strip_prefix(r"\\?\") {
        local.to_string()
    } else {
        text
    }
}

struct Entry {
    name: Vec<u16>,
    attributes: u32,
    /// A folder or a link to one. Links are removed like folders, without
    /// looking inside.
    dir: bool,
    link: bool,
}

impl Entry {
    fn descend(&self) -> bool {
        self.dir && !self.link
    }
}

/// A folder being emptied. It is removed when `pending` reaches zero.
struct Dir {
    path: Wide,
    attributes: u32,
    parent: Option<Arc<Dir>>,
    /// Its own listing, plus each file chunk and subfolder not yet done.
    pending: AtomicUsize,
    /// Something inside could not be deleted, so the folder stays.
    failed: AtomicBool,
}

impl Dir {
    fn new(path: Wide, attributes: u32, parent: Option<Arc<Dir>>) -> Arc<Self> {
        Arc::new(Self {
            path,
            attributes,
            parent,
            pending: AtomicUsize::new(1),
            failed: AtomicBool::new(false),
        })
    }
}

enum Task {
    List(Arc<Dir>),
    Delete(Arc<Dir>, Vec<Entry>),
}

/// Failures under the deleted items. Only the first few keep their text.
#[derive(Default)]
struct Failures {
    first: Mutex<Vec<(Wide, String)>>,
    count: AtomicU64,
}

impl Failures {
    const KEPT: usize = 64;

    fn record(&self, path: &[u16], error: &io::Error) {
        self.count.fetch_add(1, Ordering::Relaxed);
        let mut first = self.first.lock().unwrap_or_else(PoisonError::into_inner);
        if first.len() < Self::KEPT {
            first.push((path.to_vec(), error.to_string()));
        }
    }

    /// The kept failures at or under `root`, in the order they happened:
    /// where, what, and whether it was `root` itself.
    fn under(&self, root: &[u16]) -> Vec<(String, String, bool)> {
        let root = &root[..root.len().saturating_sub(1)];
        let first = self.first.lock().unwrap_or_else(PoisonError::into_inner);
        first
            .iter()
            .filter(|(path, _)| {
                let path = &path[..path.len().saturating_sub(1)];
                // Failure paths are built onto the root's own spelling.
                path.starts_with(root)
                    && (path.len() == root.len() || path[root.len()] == b'\\' as u16)
            })
            .map(|(path, error)| (display(path), error.clone(), path.len() == root.len() + 1))
            .collect()
    }
}

/// Items in flight, shared by every worker. LIFO order walks depth first, so
/// folders finish (and are removed) early and the queue stays short.
struct WorkQueue<T> {
    state: Mutex<(Vec<T>, usize)>,
    ready: Condvar,
}

impl<T> WorkQueue<T> {
    fn new(items: Vec<T>) -> Self {
        Self {
            state: Mutex::new((items, 0)),
            ready: Condvar::new(),
        }
    }

    /// The next item, or `None` once nothing is queued and no worker can add
    /// more, or the work was stopped.
    fn take(&self, stop: &AtomicBool) -> Option<T> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if stop.load(Ordering::Relaxed) {
                return None;
            }
            if let Some(item) = state.0.pop() {
                state.1 += 1;
                return Some(item);
            }
            if state.1 == 0 {
                return None;
            }
            state = self
                .ready
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// A worker finished an item and found `more`.
    fn finish(&self, more: &mut Vec<T>) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.1 -= 1;
        let added = !more.is_empty();
        state.0.append(more);
        let idle = state.1 == 0 && state.0.is_empty();
        drop(state);
        if added || idle {
            self.ready.notify_all();
        }
    }

    fn wake(&self) {
        let _state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        self.ready.notify_all();
    }
}

/// Run `work` over `seed` and everything it finds, on `threads` workers.
/// This thread calls `tick` every [`TICK`] and stops the work when it
/// returns true.
fn run_pool<T: Send>(
    seed: Vec<T>,
    threads: usize,
    stop: &AtomicBool,
    mut tick: impl FnMut() -> bool,
    work: impl Fn(T, &mut Vec<T>) + Sync,
) {
    if seed.is_empty() {
        return;
    }
    if tick() {
        stop.store(true, Ordering::Relaxed);
        return;
    }
    let queue = WorkQueue::new(seed);
    let coordinator = std::thread::current();
    std::thread::scope(|scope| {
        let workers = (0..threads)
            .map(|_| {
                let coordinator = coordinator.clone();
                let (queue, work) = (&queue, &work);
                scope.spawn(move || {
                    // A panicking worker would leave the others waiting for
                    // its results forever; stop them all instead.
                    struct Exit<'a, T> {
                        queue: &'a WorkQueue<T>,
                        stop: &'a AtomicBool,
                        coordinator: std::thread::Thread,
                    }
                    impl<T> Drop for Exit<'_, T> {
                        fn drop(&mut self) {
                            if std::thread::panicking() {
                                self.stop.store(true, Ordering::Relaxed);
                                self.queue.wake();
                            }
                            self.coordinator.unpark();
                        }
                    }
                    let _exit = Exit {
                        queue,
                        stop,
                        coordinator,
                    };
                    let mut found = Vec::new();
                    while let Some(item) = queue.take(stop) {
                        work(item, &mut found);
                        queue.finish(&mut found);
                    }
                })
            })
            .collect::<Vec<_>>();
        while !workers.iter().all(|worker| worker.is_finished()) {
            if tick() && !stop.swap(true, Ordering::Relaxed) {
                queue.wake();
            }
            std::thread::park_timeout(TICK);
        }
        tick();
    });
}

/// Every entry of `dir` except `.` and `..`.
fn list(dir: &[u16]) -> io::Result<Vec<Entry>> {
    Ok(win32::list_dir(dir)?
        .into_iter()
        .map(|found| Entry {
            name: found.name,
            attributes: found.attributes,
            dir: found.attributes & ATTR_DIRECTORY != 0,
            link: found.reparse_tag & NAME_SURROGATE != 0,
        })
        .collect())
}

/// Delete one file, link or empty folder. An item that is already gone
/// counts as deleted.
fn remove(path: &[u16], attributes: u32, dir: bool) -> io::Result<()> {
    const ERROR_FILE_NOT_FOUND: i32 = 2;
    const ERROR_PATH_NOT_FOUND: i32 = 3;
    const ERROR_ACCESS_DENIED: i32 = 5;
    const ERROR_DIR_NOT_EMPTY: i32 = 145;

    let clear_readonly = |attributes: u32| {
        let plain = match attributes & !ATTR_READONLY {
            0 => ATTR_NORMAL,
            plain => plain,
        };
        win32::set_attributes(path, plain)
    };
    let mut cleared = attributes & ATTR_READONLY != 0 && clear_readonly(attributes);
    let mut attempt = 0;
    loop {
        let removed = if dir {
            win32::remove_dir(path)
        } else {
            win32::delete_file(path)
        };
        let Err(error) = removed else {
            return Ok(());
        };
        match error.raw_os_error() {
            Some(ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND) => return Ok(()),
            Some(ERROR_ACCESS_DENIED) if !cleared => {
                // The listing can be stale, or a folder can be read-only.
                match win32::attributes(path) {
                    Some(now) if now & ATTR_READONLY != 0 && clear_readonly(now) => cleared = true,
                    _ => return Err(error),
                }
            }
            // A file deleted without POSIX semantics (FAT, some network
            // shares, or a scanner holding it open) lingers for a moment.
            Some(ERROR_DIR_NOT_EMPTY) if dir && attempt < 5 => {
                attempt += 1;
                std::thread::sleep(Duration::from_millis(5 * attempt));
            }
            _ => return Err(error),
        }
    }
}

/// Live counters shared by the workers.
#[derive(Default)]
struct Counters {
    found: AtomicU64,
    deleted: AtomicU64,
}

/// Count everything under `roots`, so progress can show a share.
fn count(roots: &[Arc<Dir>], counters: &Counters, stop: &AtomicBool, progress: &ProgressHandle) {
    let seed = roots.iter().map(|root| root.path.clone()).collect();
    run_pool(
        seed,
        delete_threads(),
        stop,
        || {
            progress.report_found(counters.found.load(Ordering::Relaxed));
            progress.cancel_requested()
        },
        |dir: Wide, more| {
            // An unreadable folder is reported by the delete pass.
            let Ok(entries) = list(&dir) else {
                return;
            };
            counters
                .found
                .fetch_add(entries.len() as u64, Ordering::Relaxed);
            more.extend(
                entries
                    .iter()
                    .filter(|entry| entry.descend())
                    .map(|entry| join(&dir, &entry.name)),
            );
        },
    );
}

/// Remove `dir` once its last task is done, then its parent once that one
/// is empty, and so on up.
fn finish(dir: Arc<Dir>, counters: &Counters, failures: &Failures) {
    let mut current = dir;
    loop {
        if current.pending.fetch_sub(1, Ordering::AcqRel) != 1 {
            return;
        }
        // A folder that keeps a child stays, and so do its parents, which
        // never reach zero; that reports one failure instead of a chain.
        if current.failed.load(Ordering::Relaxed) {
            return;
        }
        if let Err(error) = remove(&current.path, current.attributes, true) {
            failures.record(&current.path, &error);
            return;
        }
        counters.deleted.fetch_add(1, Ordering::Relaxed);
        match current.parent.clone() {
            Some(parent) => current = parent,
            None => return,
        }
    }
}

fn delete_entries(
    dir: &Dir,
    entries: Vec<Entry>,
    counters: &Counters,
    failures: &Failures,
    stop: &AtomicBool,
) {
    for entry in entries {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        let path = join(&dir.path, &entry.name);
        match remove(&path, entry.attributes, entry.dir) {
            Ok(()) => {
                counters.deleted.fetch_add(1, Ordering::Relaxed);
            }
            Err(error) => {
                dir.failed.store(true, Ordering::Relaxed);
                failures.record(&path, &error);
            }
        }
    }
}

fn run_task(
    task: Task,
    more: &mut Vec<Task>,
    counters: &Counters,
    failures: &Failures,
    stop: &AtomicBool,
) {
    match task {
        Task::List(dir) => {
            let entries = match list(&dir.path) {
                Ok(entries) => entries,
                Err(error) => {
                    failures.record(&dir.path, &error);
                    return;
                }
            };
            let (folders, mut leaves): (Vec<_>, Vec<_>) =
                entries.into_iter().partition(Entry::descend);
            for folder in folders {
                dir.pending.fetch_add(1, Ordering::Relaxed);
                more.push(Task::List(Dir::new(
                    join(&dir.path, &folder.name),
                    folder.attributes,
                    Some(dir.clone()),
                )));
            }
            while leaves.len() > CHUNK {
                let chunk = leaves.split_off(leaves.len() - CHUNK);
                dir.pending.fetch_add(1, Ordering::Relaxed);
                more.push(Task::Delete(dir.clone(), chunk));
            }
            delete_entries(&dir, leaves, counters, failures, stop);
            if !stop.load(Ordering::Relaxed) {
                finish(dir, counters, failures);
            }
        }
        Task::Delete(dir, entries) => {
            delete_entries(&dir, entries, counters, failures, stop);
            if !stop.load(Ordering::Relaxed) {
                finish(dir, counters, failures);
            }
        }
    }
}

/// Permanently delete `paths` and everything under them. Progress and cancel
/// go through the job running on this thread, if any. `known_items`, when
/// the listing already counted everything (each item and all it contains),
/// replaces the counting pass.
pub(crate) fn delete_natively(paths: &[PathBuf], known_items: Option<u64>) -> OperationReport {
    use std::os::windows::fs::MetadataExt;

    let progress = crate::operation_jobs::current();
    if let Some(progress) = &progress {
        progress.begin_batch();
        progress.mark_cancellable();
    }
    let cancel_requested = || {
        progress
            .as_ref()
            .is_some_and(ProgressHandle::cancel_requested)
    };
    let counters = Counters::default();
    let failures = Failures::default();
    let stop = AtomicBool::new(false);
    let mut report = OperationReport::default();
    // Requested items that failed without a delete attempt to record it.
    let mut unrecorded_failures = 0;

    // Each requested path, with what to check once the work is done.
    let mut targets: Vec<(&PathBuf, Wide)> = Vec::with_capacity(paths.len());
    let mut roots = Vec::new();
    let mut leaves = Vec::new();
    for path in paths {
        let metadata = match std::fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                report.failures.push(format!(
                    "{}: item was unavailable before deletion",
                    path.display()
                ));
                unrecorded_failures += 1;
                continue;
            }
            Err(error) => {
                report.failures.push(format!(
                    "{}: could not inspect item before deletion: {error}",
                    path.display()
                ));
                report.retry_paths.push(path.clone());
                unrecorded_failures += 1;
                continue;
            }
        };
        let wide = match native_path::verbatim_windows_path(path) {
            Ok(wide) => wide,
            Err(error) => {
                report.failures.push(format!("{}: {error}", path.display()));
                report.retry_paths.push(path.clone());
                unrecorded_failures += 1;
                continue;
            }
        };
        let attributes = metadata.file_attributes();
        counters.found.fetch_add(1, Ordering::Relaxed);
        if metadata.is_dir() && !metadata.file_type().is_symlink() {
            roots.push(Dir::new(wide.clone(), attributes, None));
        } else {
            leaves.push((wide.clone(), attributes));
        }
        targets.push((path, wide));
    }

    for (path, attributes) in &leaves {
        if cancel_requested() {
            stop.store(true, Ordering::Relaxed);
            break;
        }
        match remove(path, *attributes, attributes & ATTR_DIRECTORY != 0) {
            Ok(()) => {
                counters.deleted.fetch_add(1, Ordering::Relaxed);
            }
            Err(error) => failures.record(path, &error),
        }
    }

    if !roots.is_empty() && !stop.load(Ordering::Relaxed) {
        let total = match (&progress, known_items) {
            (Some(_), Some(known)) => known,
            (Some(progress), None) => {
                count(&roots, &counters, &stop, progress);
                counters.found.load(Ordering::Relaxed)
            }
            (None, _) => 0,
        };
        let report_progress = || {
            if let Some(progress) = &progress {
                let deleted = counters.deleted.load(Ordering::Relaxed);
                if deleted <= total {
                    progress.report_items(deleted, total);
                } else {
                    // The folder grew after it was counted (or after the
                    // listing counted it): stop claiming a share.
                    progress.report_items_open(deleted);
                }
            }
        };
        report_progress();
        run_pool(
            roots.into_iter().map(Task::List).collect(),
            delete_threads(),
            &stop,
            || {
                report_progress();
                cancel_requested()
            },
            |task, more| run_task(task, more, &counters, &failures, &stop),
        );
    }
    let stopped = stop.load(Ordering::Relaxed) || cancel_requested();
    if let Some(progress) = &progress {
        progress.clear_cancellable();
    }

    for (path, wide) in targets {
        match std::fs::symlink_metadata(path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                report.completed += 1;
                report.completed_paths.push(path.clone());
            }
            Err(error) => {
                report.failures.push(format!(
                    "{}: could not verify deletion: {error}",
                    path.display()
                ));
                report.retry_paths.push(path.clone());
                report.uncertain_paths.push(path.clone());
                unrecorded_failures += 1;
            }
            Ok(_) if stopped => {
                report.cancelled_items += 1;
                report.retry_paths.push(path.clone());
            }
            Ok(_) => {
                let reason = |(failed, error, own): &(String, String, bool)| {
                    if *own {
                        error.clone()
                    } else {
                        format!("could not delete {failed}: {error}")
                    }
                };
                let found = failures.under(&wide);
                let first = found.first().map_or_else(
                    || {
                        unrecorded_failures += 1;
                        "item remains after deletion".to_string()
                    },
                    reason,
                );
                report.failures.push(format!("{}: {first}", path.display()));
                // The rest show in the results without adding requested
                // items to the count.
                report.failure_details.extend(
                    found
                        .iter()
                        .skip(1)
                        .map(|failure| format!("{}: {}", path.display(), reason(failure))),
                );
                report.retry_paths.push(path.clone());
            }
        }
    }
    report.cancelled = stopped;
    report.items = Some(ItemTally {
        done: counters.deleted.load(Ordering::Relaxed),
        failed: failures.count.load(Ordering::Relaxed) + unrecorded_failures,
    });
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Instant, SystemTime, UNIX_EPOCH};

    fn fixture(name: &str) -> crate::test_support::TestPath {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = crate::test_support::TestPath::new(
            std::env::temp_dir().join(format!("drift-fast-delete-{name}-{stamp}")),
        );
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    /// `folders` folders of `files` files each, nested two deep.
    fn build_tree(root: &Path, folders: usize, files: usize) -> usize {
        let mut items = 0;
        for folder in 0..folders {
            let dir = root
                .join(format!("d{}", folder % 16))
                .join(format!("f{folder}"));
            std::fs::create_dir_all(&dir).unwrap();
            items += 1;
            for file in 0..files {
                std::fs::write(dir.join(format!("file{file}.txt")), b"x").unwrap();
                items += 1;
            }
        }
        items + 16.min(folders)
    }

    #[test]
    fn deletes_nested_folders_read_only_files_and_long_paths() {
        let root = fixture("nested");
        let tree = root.join("tree");
        build_tree(&tree, 40, 600);
        let readonly = tree.join("d0").join("readonly.txt");
        std::fs::write(&readonly, b"x").unwrap();
        let mut permissions = std::fs::metadata(&readonly).unwrap().permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(&readonly, permissions).unwrap();
        let mut deep = tree.join("deep");
        for _ in 0..30 {
            deep.push("a-rather-long-folder-name");
        }
        std::fs::create_dir_all(native_path_for(&deep)).unwrap();
        std::fs::write(native_path_for(&deep.join("leaf.txt")), b"x").unwrap();
        let single = root.join("single.txt");
        std::fs::write(&single, b"x").unwrap();

        let report = delete_natively(&[tree.clone(), single.clone()], None);

        assert_eq!(report.failures, Vec::<String>::new());
        assert_eq!(report.completed, 2);
        assert!(!tree.exists());
        assert!(!single.exists());
    }

    fn native_path_for(path: &Path) -> PathBuf {
        PathBuf::from(format!(r"\\?\{}", path.display()))
    }

    #[test]
    fn removes_a_junction_without_touching_its_target() {
        let root = fixture("junction");
        let target = root.join("target");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("keep.txt"), b"x").unwrap();
        let tree = root.join("tree");
        std::fs::create_dir_all(&tree).unwrap();
        let link = tree.join("link");
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&target)
            .output()
            .unwrap();
        assert!(status.status.success(), "{status:?}");

        let report = delete_natively(std::slice::from_ref(&tree), None);

        assert_eq!(report.completed, 1, "{:?}", report.failures);
        assert!(!tree.exists());
        assert!(
            target.join("keep.txt").exists(),
            "the junction target survives"
        );
    }

    #[test]
    fn an_open_file_fails_its_root_only_and_keeps_the_rest_deleted() {
        let root = fixture("locked");
        let tree = root.join("tree");
        build_tree(&tree, 4, 10);
        let locked_paths = [
            tree.join("d1").join("locked.txt"),
            tree.join("d2").join("held.txt"),
        ];
        // No FILE_SHARE_DELETE: a file cannot be deleted while open.
        let locked: Vec<_> = locked_paths
            .iter()
            .map(|path| {
                use std::os::windows::fs::OpenOptionsExt;
                std::fs::write(path, b"x").unwrap();
                std::fs::OpenOptions::new()
                    .read(true)
                    .share_mode(0)
                    .open(path)
                    .unwrap()
            })
            .collect();
        let other = root.join("other");
        build_tree(&other, 2, 5);
        // Every file and folder, the two requested folders included.
        fn count(path: &Path) -> u64 {
            1 + std::fs::read_dir(path).map_or(0, |entries| {
                entries
                    .map(|entry| count(&entry.unwrap().path()))
                    .sum::<u64>()
            })
        }
        let before = count(&tree) + count(&other);

        let report = delete_natively(&[tree.clone(), other.clone()], None);
        drop(locked);

        assert_eq!(report.completed, 1);
        assert_eq!(report.failures.len(), 1, "{:?}", report.failures);
        assert!(
            report.failures[0].contains("locked.txt") || report.failures[0].contains("held.txt"),
            "{}",
            report.failures[0]
        );
        // The second locked file shows in the results without counting as
        // another requested item.
        assert_eq!(
            report.failure_details.len(),
            1,
            "{:?}",
            report.failure_details
        );
        // Kept: both locked files, their folders and the requested folder.
        assert_eq!(
            report.items,
            Some(ItemTally {
                done: before - 5,
                failed: 2
            })
        );
        assert_eq!(report.retry_paths, vec![tree.clone()]);
        assert!(!other.exists());
        assert!(locked_paths.iter().all(|path| path.exists()));
        assert!(!tree.join("d0").exists(), "unaffected folders are gone");
    }

    #[test]
    fn a_cancelled_job_stops_and_reports_what_is_left() {
        let root = fixture("cancel");
        let tree = root.join("tree");
        build_tree(&tree, 20, 50);
        let progress = ProgressHandle::new(0);
        progress.request_cancel();

        let report = crate::operation_jobs::run_with(progress, || {
            delete_natively(std::slice::from_ref(&tree), None)
        });

        assert!(report.cancelled);
        assert_eq!(report.cancelled_items, 1);
        assert_eq!(report.retry_paths, vec![tree.clone()]);
        assert!(tree.exists());
    }

    #[test]
    fn job_progress_reaches_every_counted_item() {
        let root = fixture("progress");
        let tree = root.join("tree");
        let items = build_tree(&tree, 30, 40) as u64 + 1;
        let progress = ProgressHandle::new(0);

        let report = crate::operation_jobs::run_with(progress.clone(), || {
            delete_natively(std::slice::from_ref(&tree), None)
        });

        assert_eq!(report.completed, 1);
        assert_eq!(
            progress.items(),
            Some(crate::operation_jobs::ItemCount::Progress {
                done: items,
                total: items
            })
        );
        assert_eq!(progress.fraction(), Some(1.0));
    }

    /// Times Drift's Recycle Bin path end to end and in parts, then removes
    /// what it recycled. Set DRIFT_DELETE_BENCH_ITEMS to change the size.
    #[test]
    #[ignore = "manual benchmark that uses the real Recycle Bin; run with --release -- --ignored bench_recycle --nocapture"]
    fn bench_recycle() {
        let items: usize = std::env::var("DRIFT_DELETE_BENCH_ITEMS")
            .ok()
            .and_then(|items| items.parse().ok())
            .unwrap_or(20_000);
        let root = fixture("recycle");
        let tree = root.join("recycle-tree");
        let built = build_tree(&tree, items / 51, 50);
        let single = root.join("single.txt");
        std::fs::write(&single, b"x").unwrap();

        let started = Instant::now();
        let listed = super::super::read_recycle_bin().unwrap().len();
        let list_time = started.elapsed();
        let started = Instant::now();
        let bin_count = super::super::recycle_bin_item_count();
        let count_time = started.elapsed();

        let started = Instant::now();
        let report = crate::operation_jobs::run_with(ProgressHandle::new(0), || {
            super::super::delete::delete_paths_with_shell(std::slice::from_ref(&tree), true)
        });
        let shell_tree = started.elapsed();
        assert_eq!(report.completed, 1, "{:?}", report.failures);

        let started = Instant::now();
        let completion = crate::operation_jobs::run_with(ProgressHandle::new(0), || {
            crate::file_operations::delete_to_recycle_bin(vec![single.clone()])
        });
        let drift_single = started.elapsed();
        assert!(!single.exists(), "{}", completion.message);

        println!(
            "Recycle Bin holds {listed} items\n  list bin (PowerShell): {list_time:>10.2?}\n  count bin ({bin_count:?}): {count_time:>10.2?}\n  shell recycle {built} items: {shell_tree:>10.2?}\n  Drift recycle 1 file (end to end): {drift_single:>10.2?}"
        );

        // The Shell reports the tree's Recycle Bin ID. The temp folder may be
        // spelled in its 8.3 form, so the file is found by its folder's
        // unique name instead of its full path.
        let marker = root.file_name().unwrap().to_string_lossy().into_owned();
        let mut ours: Vec<PathBuf> = report
            .recycle_ids
            .iter()
            .map(|(_, id)| id.clone())
            .collect();
        ours.extend(
            super::super::read_recycle_bin()
                .unwrap()
                .into_iter()
                .filter(|item| {
                    item.name == "single.txt" && item.original_location.contains(&marker)
                })
                .map(|item| item.id),
        );
        assert_eq!(ours.len(), 2, "{ours:?}");
        let report = super::super::delete::delete_paths_with_shell(&ours, false);
        assert_eq!(report.completed, 2, "{:?}", report.failures);
    }

    #[test]
    fn a_known_total_replaces_the_counting_pass() {
        let root = fixture("known");
        let tree = root.join("tree");
        build_tree(&tree, 5, 10);
        let progress = ProgressHandle::new(0);

        // A total the count would never produce shows the hint was used.
        let report = crate::operation_jobs::run_with(progress.clone(), || {
            delete_natively(std::slice::from_ref(&tree), Some(1_000))
        });

        assert_eq!(report.completed, 1);
        assert!(matches!(
            progress.items(),
            Some(crate::operation_jobs::ItemCount::Progress { total: 1_000, .. })
        ));
    }

    #[test]
    fn a_total_that_proves_too_small_stops_claiming_a_share() {
        let root = fixture("stale");
        let tree = root.join("tree");
        let items = build_tree(&tree, 5, 10) as u64 + 1;
        let progress = ProgressHandle::new(0);

        let report = crate::operation_jobs::run_with(progress.clone(), || {
            delete_natively(std::slice::from_ref(&tree), Some(3))
        });

        assert_eq!(report.completed, 1);
        assert_eq!(
            progress.items(),
            Some(crate::operation_jobs::ItemCount::Open(items))
        );
        assert_eq!(progress.fraction(), None);
    }

    /// Compares the Shell's permanent delete with this engine on the same
    /// tree. Set DRIFT_DELETE_BENCH_ITEMS to change the size.
    #[test]
    #[ignore = "manual benchmark; run with --release -- --ignored bench_permanent_delete --nocapture"]
    fn bench_permanent_delete() {
        let files_per_folder = 50;
        let items: usize = std::env::var("DRIFT_DELETE_BENCH_ITEMS")
            .ok()
            .and_then(|items| items.parse().ok())
            .unwrap_or(50_000);
        let folders = items / (files_per_folder + 1);
        let root = fixture("bench");

        let shell_tree = root.join("shell");
        let built = build_tree(&shell_tree, folders, files_per_folder);
        let started = Instant::now();
        let progress = ProgressHandle::new(0);
        let report = crate::operation_jobs::run_with(progress, || {
            super::super::delete::delete_paths_with_shell(std::slice::from_ref(&shell_tree), false)
        });
        let shell = started.elapsed();
        assert_eq!(report.completed, 1, "{:?}", report.failures);

        let std_tree = root.join("std");
        build_tree(&std_tree, folders, files_per_folder);
        let started = Instant::now();
        std::fs::remove_dir_all(&std_tree).unwrap();
        let std_time = started.elapsed();

        let native_tree = root.join("native");
        build_tree(&native_tree, folders, files_per_folder);
        let started = Instant::now();
        let progress = ProgressHandle::new(0);
        let report = crate::operation_jobs::run_with(progress, || {
            delete_natively(std::slice::from_ref(&native_tree), None)
        });
        let native = started.elapsed();
        assert_eq!(report.completed, 1, "{:?}", report.failures);

        let hinted_tree = root.join("hinted");
        build_tree(&hinted_tree, folders, files_per_folder);
        let started = Instant::now();
        let progress = ProgressHandle::new(0);
        let report = crate::operation_jobs::run_with(progress, || {
            delete_natively(std::slice::from_ref(&hinted_tree), Some(built as u64 + 1))
        });
        let hinted = started.elapsed();
        assert_eq!(report.completed, 1, "{:?}", report.failures);
        println!("  native, count skipped: {hinted:>10.2?}");

        let rate = |time: Duration| built as f64 / time.as_secs_f64();
        println!(
            "{built} items ({} threads)\n  shell:            {shell:>10.2?}  {:>8.0} items/s\n  std remove_dir_all:{std_time:>10.2?}  {:>8.0} items/s\n  native:           {native:>10.2?}  {:>8.0} items/s  ({:.1}x shell)",
            delete_threads(),
            rate(shell),
            rate(std_time),
            rate(native),
            shell.as_secs_f64() / native.as_secs_f64()
        );
    }
}

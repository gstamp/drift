//! The live-disk directory backend: listing cache, background folder-size and
//! directory-read workers, and the Win32 directory reader they share.
//! [`RealBackend`] implements [`FsBackend`] on top of these parts.

use super::*;

/// Determine whether the folder-size worker should scan this local volume.
/// If Windows cannot classify the storage (for example, Storage Spaces), keep
/// the existing behavior and calculate the size.
fn should_calculate_local_folder_size(task: &ScanTask) -> bool {
    if is_network_location(&task.root) {
        return true;
    }
    if !task.calculate_ssd && !task.calculate_hdd {
        return false;
    }
    if task.calculate_ssd && task.calculate_hdd {
        return true;
    }
    match drive_media(&task.root) {
        DriveMedia::Ssd => task.calculate_ssd,
        DriveMedia::Hdd => task.calculate_hdd,
        DriveMedia::Unknown => true,
    }
}

/// Cached rows plus a worker receiver. Shared by backends.
pub struct DirCache {
    map: HashMap<PathBuf, Vec<FileEntry>>,
    order: VecDeque<PathBuf>,
}

impl DirCache {
    /// Upper bound for cached listings. Listings are larger than recursive
    /// stats, so this stays well below the stats cap.
    const MAX_LISTINGS: usize = 1_024;

    pub fn new() -> Self {
        Self {
            map: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    /// Return cached rows, or run `scan` once and keep the result.
    pub fn get_or_scan(
        &mut self,
        path: &Path,
        scan: impl FnOnce() -> Vec<FileEntry>,
    ) -> Vec<FileEntry> {
        if let Some(hit) = self.map.get(path).cloned() {
            self.touch(path);
            return hit;
        }
        let rows = scan();
        self.insert(path.to_path_buf(), rows.clone());
        rows
    }

    fn touch(&mut self, path: &Path) {
        if let Some(index) = self.order.iter().position(|candidate| candidate == path) {
            self.order.remove(index);
            self.order.push_back(path.to_path_buf());
        }
    }

    fn insert(&mut self, path: PathBuf, rows: Vec<FileEntry>) {
        if self.map.contains_key(&path) {
            self.touch(&path);
        } else {
            self.order.push_back(path.clone());
        }
        self.map.insert(path, rows);
        while self.map.len() > Self::MAX_LISTINGS {
            if let Some(oldest) = self.order.pop_front() {
                self.map.remove(&oldest);
            } else {
                break;
            }
        }
    }

    /// Drop the listing for `path` and everything below it.
    #[cfg(test)]
    fn remove_subtree(&mut self, path: &Path) {
        self.map
            .retain(|candidate, _| !crate::cloud_sync::path_is_within(candidate, path));
        self.order
            .retain(|candidate| !crate::cloud_sync::path_is_within(candidate, path));
    }

    fn remove_affected(&mut self, locations: &HashSet<String>, subtree_roots: &HashSet<String>) {
        self.map.retain(|candidate, _| {
            !locations.contains(&path_key(candidate))
                && !is_within_path_set(candidate, subtree_roots)
        });
        self.order.retain(|candidate| {
            !locations.contains(&path_key(candidate))
                && !is_within_path_set(candidate, subtree_roots)
        });
    }

    /// Read through the cache with an inline scan closure.
    pub fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
    }
}

/// Whether a cached recursive-stats entry is still valid after `refreshed`
/// changed on disk. The subtree below the refresh is stale, and every
/// ancestor total above it includes the changed folder, so both go.
#[cfg(test)]
fn stats_survive_refresh(candidate: &Path, refreshed: &Path) -> bool {
    !crate::cloud_sync::path_is_within(candidate, refreshed)
        && !crate::cloud_sync::path_is_within(refreshed, candidate)
}

fn path_key(path: &Path) -> String {
    path.to_string_lossy()
        .replace('/', "\\")
        .to_ascii_lowercase()
}

fn is_within_path_set(path: &Path, roots: &HashSet<String>) -> bool {
    path.ancestors()
        .any(|ancestor| roots.contains(&path_key(ancestor)))
}

fn add_path_ancestors(paths: &[PathBuf], ancestors: &mut HashSet<String>) {
    for path in paths {
        ancestors.extend(path.ancestors().map(path_key));
    }
}

/// One finished background size/count update for a subfolder.
#[derive(Clone, Debug)]
pub struct SizeUpdate {
    pub path: PathBuf,
    pub folders: u64,
    pub files: u64,
    pub bytes: u64,
    /// False when part of the subtree could not be enumerated.
    pub complete: bool,
    /// False when the root itself could not be opened, so no total is known.
    pub known: bool,
}

#[derive(Clone, Copy, Debug)]
struct FolderStats {
    folders: u64,
    files: u64,
    bytes: u64,
    complete: bool,
    known: bool,
}

impl Default for FolderStats {
    fn default() -> Self {
        Self {
            folders: 0,
            files: 0,
            bytes: 0,
            complete: true,
            known: true,
        }
    }
}

impl FolderStats {
    fn add_child(&mut self, child: Self) {
        self.folders = self.folders.saturating_add(1).saturating_add(child.folders);
        self.files = self.files.saturating_add(child.files);
        self.bytes = self.bytes.saturating_add(child.bytes);
        self.complete &= child.complete;
        self.known &= child.known;
    }
}

struct ScanTask {
    root: PathBuf,
    generation: u64,
    calculate_ssd: bool,
    calculate_hdd: bool,
    /// The shown folder this task sizes a child of. Such a task runs ahead of
    /// background work and stops when its folder is no longer shown, going
    /// back to the background queue.
    focus: Option<u64>,
    /// When its folder was last asked for. A walk steps aside for a newer
    /// shown folder's waiting work.
    stamp: u64,
}

enum ScanMessage {
    Stats {
        generation: u64,
        path: PathBuf,
        stats: Option<FolderStats>,
    },
    Finished {
        generation: u64,
        root: PathBuf,
    },
}

struct QueueState {
    /// Children of folders on screen, newest folder first.
    foreground: VecDeque<ScanTask>,
    /// Everything else, in arrival order.
    pending: VecDeque<ScanTask>,
    stopped: bool,
}

struct ScanQueue {
    state: Mutex<QueueState>,
    ready: Condvar,
}

struct DirectoryReadTask {
    path: PathBuf,
    show_hidden: bool,
    show_system_files: bool,
}

impl ScanQueue {
    /// The next task. A foreground-only worker never takes background work,
    /// so a newly shown folder always has a worker free within one step.
    fn take(&self, foreground_only: bool) -> Option<ScanTask> {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        loop {
            if state.stopped {
                return None;
            }
            if let Some(task) = state.foreground.pop_front() {
                return Some(task);
            }
            if !foreground_only {
                if let Some(task) = state.pending.pop_front() {
                    return Some(task);
                }
            }
            state = self
                .ready
                .wait(state)
                .unwrap_or_else(|error| error.into_inner());
        }
    }

    fn push(&self, task: ScanTask) {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        if !state.stopped {
            state.pending.push_back(task);
            self.ready.notify_all();
        }
    }

    /// Queues a shown folder's children ahead of all other work, keeping
    /// their listing order. A child already waiting in the background queue
    /// moves up with them.
    fn push_foreground(&self, tasks: Vec<ScanTask>, promote: &[PathBuf], focus: u64, stamp: u64) {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        if state.stopped {
            return;
        }
        let mut moved = Vec::new();
        if !promote.is_empty() {
            let mut index = 0;
            while index < state.pending.len() {
                if promote.contains(&state.pending[index].root) {
                    let Some(mut task) = state.pending.remove(index) else {
                        break;
                    };
                    task.focus = Some(focus);
                    task.stamp = stamp;
                    moved.push(task);
                } else {
                    index += 1;
                }
            }
        }
        for task in tasks.into_iter().chain(moved).rev() {
            state.foreground.push_front(task);
        }
        self.ready.notify_all();
    }

    /// Puts a walk that stepped aside back in line behind newer work.
    fn requeue_foreground(&self, task: ScanTask) {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        if !state.stopped {
            state.foreground.push_back(task);
            self.ready.notify_all();
        }
    }

    /// Whether a newer shown folder has work waiting.
    fn newer_waiting(&self, stamp: u64) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .foreground
            .front()
            .is_some_and(|task| task.stamp > stamp)
    }

    /// Moves waiting tasks of folders no longer shown to the background.
    fn demote(&self, focus: u64) {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        let mut index = 0;
        while index < state.foreground.len() {
            if state.foreground[index].focus == Some(focus) {
                let Some(mut task) = state.foreground.remove(index) else {
                    break;
                };
                task.focus = None;
                state.pending.push_back(task);
            } else {
                index += 1;
            }
        }
    }

    fn clear(&self) {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        state.foreground.clear();
        state.pending.clear();
    }

    fn stop(&self) {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        state.stopped = true;
        state.foreground.clear();
        state.pending.clear();
        self.ready.notify_all();
    }
}

/// How many recently shown folders keep foreground priority. Two panels, the
/// parent each refresh asks about and a few expanded Tree folders fit.
const FOCUS_LIMIT: usize = 8;

/// Live-disk backend.
pub struct RealBackend {
    /// The options the directory cache holds listings for.
    listing: ListingOptions,
    calculate_network_folder_sizes: bool,
    calculate_ssd_folder_sizes: bool,
    calculate_hdd_folder_sizes: bool,
    dirs: DirCache,
    dir_errors: HashMap<PathBuf, String>,
    scan_queue: Arc<ScanQueue>,
    generation: Arc<AtomicU64>,
    /// Focus IDs of folders still treated as shown. Foreground walks check
    /// this and stop once their folder drops out.
    live_focus: Arc<RwLock<HashSet<u64>>>,
    /// Recently shown folders with their focus IDs, oldest first.
    focus: VecDeque<(PathBuf, u64)>,
    next_focus: u64,
    next_stamp: u64,
    /// Set when a scan finishes, so the "calculating" marks refresh even when
    /// the scan produced no update for a shown row.
    pending_changed: bool,
    rx: Receiver<ScanMessage>,
    /// Listings read in the background, keyed by folder. Two threads, so one
    /// slow share does not hold up the others.
    directory_reads: Worker<PathBuf, DirectoryReadTask, DirectoryReadResult>,
    stats: HashMap<PathBuf, Option<FolderStats>>,
    stats_order: VecDeque<PathBuf>,
    scheduled: HashSet<PathBuf>,
}

impl RealBackend {
    pub fn new() -> Self {
        cleanup_expired_virtual_drop_cache();
        // Two workers take any task; one more takes only shown folders.
        const WORKERS: usize = 3;
        const UPDATE_BUFFER: usize = 4_096;
        let scan_queue = Arc::new(ScanQueue {
            state: Mutex::new(QueueState {
                foreground: VecDeque::new(),
                pending: VecDeque::new(),
                stopped: false,
            }),
            ready: Condvar::new(),
        });
        let generation = Arc::new(AtomicU64::new(0));
        let live_focus = Arc::new(RwLock::new(HashSet::new()));
        let (tx, rx) = mpsc::sync_channel(UPDATE_BUFFER);
        for worker_id in 0..WORKERS {
            let queue = Arc::clone(&scan_queue);
            let generation = Arc::clone(&generation);
            let live_focus = Arc::clone(&live_focus);
            let tx = tx.clone();
            let foreground_only = worker_id == WORKERS - 1;
            // A worker that fails to start only slows folder counts; listings still load.
            let _ = thread::Builder::new()
                .name(format!("drift-folder-count-{worker_id}"))
                .spawn(move || scan_worker(queue, generation, live_focus, tx, foreground_only));
        }
        let directory_reads =
            Worker::pooled("drift-directory-read", 2, |task: DirectoryReadTask| {
                read_directory_snapshot(&task.path, task.show_hidden, task.show_system_files)
            });
        Self {
            listing: ListingOptions::default(),
            calculate_network_folder_sizes: true,
            calculate_ssd_folder_sizes: true,
            calculate_hdd_folder_sizes: true,
            dirs: DirCache::new(),
            dir_errors: HashMap::new(),
            scan_queue,
            generation,
            live_focus,
            focus: VecDeque::new(),
            next_focus: 0,
            next_stamp: 0,
            pending_changed: false,
            rx,
            directory_reads,
            stats: HashMap::new(),
            stats_order: VecDeque::new(),
            scheduled: HashSet::new(),
        }
    }

    fn invalidate_stats(&mut self) {
        self.generation.fetch_add(1, Ordering::Relaxed);
        self.scan_queue.clear();
        self.scheduled.clear();
        self.pending_changed = true;
        self.stats.clear();
        self.stats_order.clear();
    }

    fn invalidate_directory_reads(&mut self, path: Option<&Path>) {
        match path {
            Some(path) => self
                .directory_reads
                .cancel_where(|candidate| crate::cloud_sync::path_is_within(candidate, path)),
            None => self.directory_reads.cancel_all(),
        }
    }

    /// The cache holds listings for one set of options. A read under other
    /// options drops the cache and the pending reads first, as a settings
    /// change did when the backend stored the flags.
    fn use_options(&mut self, options: ListingOptions) {
        if self.listing == options {
            return;
        }
        self.listing = options;
        self.dirs.clear();
        self.dir_errors.clear();
        self.invalidate_directory_reads(None);
    }

    fn enqueue_directory_read(
        &mut self,
        path: &Path,
        background: bool,
        options: ListingOptions,
    ) -> bool {
        self.use_options(options);
        if self.dirs.map.contains_key(path) {
            return false;
        }
        let key = path.to_path_buf();
        if self.directory_reads.is_pending(&key) {
            if !background {
                self.directory_reads.promote(&key);
            }
            return true;
        }
        let task = DirectoryReadTask {
            path: key.clone(),
            show_hidden: options.show_hidden,
            show_system_files: options.show_system_files,
        };
        if background {
            self.directory_reads.request_background(key, task)
        } else {
            self.directory_reads.request(key, task)
        }
    }

    fn queue_stats(&mut self, dir: &Path, names: Vec<String>) {
        if unc_server_path(dir).is_some() {
            return;
        }
        if !self.calculate_network_folder_sizes && is_network_location(dir) {
            return;
        }
        let generation = self.generation.load(Ordering::Relaxed);
        let focus = self.focus_on(dir);
        let stamp = self.next_stamp;
        self.next_stamp += 1;
        let mut tasks = Vec::new();
        let mut promote = Vec::new();
        for name in names {
            let root = dir.join(&name);
            if self.stats.contains_key(&root) {
                continue;
            }
            // A scan of an ancestor would reach this folder too, but only
            // after the rest of its walk. A shown folder is sized on its own.
            if self.scheduled.contains(&root) {
                promote.push(root);
                continue;
            }
            self.scheduled.insert(root.clone());
            tasks.push(ScanTask {
                root,
                generation,
                calculate_ssd: self.calculate_ssd_folder_sizes,
                calculate_hdd: self.calculate_hdd_folder_sizes,
                focus: Some(focus),
                stamp,
            });
        }
        if !tasks.is_empty() || !promote.is_empty() {
            self.pending_changed = true;
            self.scan_queue
                .push_foreground(tasks, &promote, focus, stamp);
        }
    }

    /// The focus ID for a folder being shown. It becomes the newest; the
    /// oldest drops out past `FOCUS_LIMIT`, and its work goes background.
    fn focus_on(&mut self, dir: &Path) -> u64 {
        if let Some(position) = self.focus.iter().position(|(path, _)| path == dir) {
            if let Some(entry) = self.focus.remove(position) {
                let id = entry.1;
                self.focus.push_back(entry);
                return id;
            }
        }
        let id = self.next_focus;
        self.next_focus += 1;
        self.focus.push_back((dir.to_path_buf(), id));
        self.live_focus
            .write()
            .unwrap_or_else(|error| error.into_inner())
            .insert(id);
        while self.focus.len() > FOCUS_LIMIT {
            if let Some((_, old)) = self.focus.pop_front() {
                self.live_focus
                    .write()
                    .unwrap_or_else(|error| error.into_inner())
                    .remove(&old);
                self.scan_queue.demote(old);
            }
        }
        id
    }
}
impl Drop for RealBackend {
    fn drop(&mut self) {
        self.generation.fetch_add(1, Ordering::Relaxed);
        self.scan_queue.stop();
        // A read may be blocked on a slow device. Do not wait for it on exit.
        self.directory_reads.detach();
    }
}

impl ListingPort for RealBackend {
    fn read_dir(&mut self, path: &Path, options: ListingOptions) -> Vec<FileEntry> {
        self.use_options(options);
        self.directory_reads.cancel(&path.to_path_buf());
        let show_hidden = options.show_hidden;
        let show_system_files = options.show_system_files;
        let was_cached = self.dirs.map.contains_key(path);
        let mut read_error = None;
        let mut rows = self.dirs.get_or_scan(path, || {
            let result = read_directory_snapshot(path, show_hidden, show_system_files);
            read_error = result.error;
            result.rows
        });
        if !was_cached {
            if let Some(error) = read_error {
                self.dir_errors.insert(path.to_path_buf(), error);
            } else {
                self.dir_errors.remove(path);
            }
        }
        for row in rows.iter_mut().filter(|row| row.is_folder) {
            if let Some(Some(stats)) = self.stats.get(&path.join(row.view.name.as_str())) {
                apply_stats(row, *stats);
            }
        }
        rows
    }

    fn read_dir_error(&self, path: &Path) -> Option<String> {
        self.dir_errors.get(path).cloned()
    }

    fn cached_directory(&self, path: &Path, options: ListingOptions) -> Option<Vec<FileEntry>> {
        if options != self.listing {
            return None;
        }
        self.dirs.map.get(path).cloned()
    }

    fn install_directory_read(
        &mut self,
        path: &Path,
        result: DirectoryReadResult,
    ) -> Vec<FileEntry> {
        let mut rows = result.rows;
        for row in rows.iter_mut().filter(|row| row.is_folder) {
            if let Some(Some(stats)) = self.stats.get(&path.join(row.view.name.as_str())) {
                apply_stats(row, *stats);
            }
        }
        self.dirs.insert(path.to_path_buf(), rows.clone());
        if let Some(error) = result.error {
            self.dir_errors.insert(path.to_path_buf(), error);
        } else {
            self.dir_errors.remove(path);
        }
        rows
    }

    fn request_directory_read(&mut self, path: &Path, options: ListingOptions) -> bool {
        self.enqueue_directory_read(path, false, options)
    }

    fn request_background_directory_read(&mut self, path: &Path, options: ListingOptions) -> bool {
        self.enqueue_directory_read(path, true, options)
    }

    fn poll_directory_reads(&mut self) -> Vec<DirectoryReadUpdate> {
        let mut updates = Vec::new();
        for (path, result) in self.directory_reads.drain() {
            let rows = self.install_directory_read(&path, result);
            updates.push(DirectoryReadUpdate { path, rows });
        }
        updates
    }

    fn directory_read_pending(&self, path: &Path) -> bool {
        self.directory_reads
            .pending_keys()
            .any(|candidate| crate::cloud_sync::path_equal(candidate, path))
    }

    fn cancel_directory_read(&mut self, path: &Path) {
        self.directory_reads
            .cancel_where(|candidate| crate::cloud_sync::path_equal(candidate, path));
    }
}

impl InvalidationPort for RealBackend {
    fn invalidate(&mut self, impact: &crate::operation_impact::MutationImpact) {
        use crate::operation_impact::MutationImpact;
        match impact {
            MutationImpact::NoChange => {}
            MutationImpact::Unknown => {
                self.dirs.clear();
                self.dir_errors.clear();
                self.invalidate_directory_reads(None);
                self.invalidate_stats();
            }
            MutationImpact::Known { .. } => {
                self.invalidate_affected_paths(impact.locations(), impact.subtree_roots());
            }
        }
    }
}

impl RealBackend {
    /// Drop the listings, pending reads, errors and stats under the given
    /// folders and subtrees. Used by `InvalidationPort::invalidate`.
    fn invalidate_affected_paths(&mut self, locations: &[PathBuf], subtree_roots: &[PathBuf]) {
        if locations.is_empty() && subtree_roots.is_empty() {
            return;
        }

        let location_keys = locations
            .iter()
            .map(|path| path_key(path))
            .collect::<HashSet<_>>();
        let subtree_keys = subtree_roots
            .iter()
            .map(|path| path_key(path))
            .collect::<HashSet<_>>();
        self.dirs.remove_affected(&location_keys, &subtree_keys);
        self.dir_errors.retain(|candidate, _| {
            !location_keys.contains(&path_key(candidate))
                && !is_within_path_set(candidate, &subtree_keys)
        });
        self.directory_reads.cancel_where(|candidate| {
            location_keys.contains(&path_key(candidate))
                || is_within_path_set(candidate, &subtree_keys)
        });

        let mut stale_stats_ancestors = HashSet::new();
        add_path_ancestors(locations, &mut stale_stats_ancestors);
        add_path_ancestors(subtree_roots, &mut stale_stats_ancestors);
        self.stats.retain(|candidate, _| {
            !stale_stats_ancestors.contains(&path_key(candidate))
                && !is_within_path_set(candidate, &subtree_keys)
        });
        self.stats_order.retain(|candidate| {
            !stale_stats_ancestors.contains(&path_key(candidate))
                && !is_within_path_set(candidate, &subtree_keys)
        });

        self.generation.fetch_add(1, Ordering::Relaxed);
        self.scan_queue.clear();
        self.scheduled.clear();
        self.pending_changed = true;
    }
}

impl FolderSizePort for RealBackend {
    fn request_sizes(&mut self, dir: &Path, names: Vec<String>) {
        // Archive listings already carry exact folder totals from their index.
        if crate::archives::is_location(dir) {
            return;
        }
        self.queue_stats(dir, names);
    }

    fn set_calculate_network_folder_sizes(&mut self, enabled: bool) {
        self.calculate_network_folder_sizes = enabled;
    }

    fn set_calculate_local_folder_sizes(&mut self, ssd_enabled: bool, hdd_enabled: bool) {
        self.calculate_ssd_folder_sizes = ssd_enabled;
        self.calculate_hdd_folder_sizes = hdd_enabled;
    }

    fn size_pending(&self, path: &Path) -> bool {
        if self.scheduled.is_empty() || self.stats.contains_key(path) {
            return false;
        }
        path.ancestors()
            .any(|candidate| self.scheduled.contains(candidate))
    }

    fn take_size_pending_changed(&mut self) -> bool {
        std::mem::take(&mut self.pending_changed)
    }

    fn poll_sizes(&mut self) -> Vec<SizeUpdate> {
        const MAX_CACHED_DIRS: usize = 65_536;
        const MAX_MESSAGES_PER_POLL: usize = 1_024;
        let mut out = Vec::new();
        let current_generation = self.generation.load(Ordering::Relaxed);
        for _ in 0..MAX_MESSAGES_PER_POLL {
            match self.rx.try_recv() {
                Ok(ScanMessage::Stats {
                    generation,
                    path,
                    stats,
                }) => {
                    if generation != current_generation {
                        continue;
                    }
                    if !self.stats.contains_key(&path) {
                        self.stats_order.push_back(path.clone());
                    }
                    self.stats.insert(path.clone(), stats);
                    while self.stats.len() > MAX_CACHED_DIRS {
                        if let Some(oldest) = self.stats_order.pop_front() {
                            self.stats.remove(&oldest);
                        } else {
                            break;
                        }
                    }
                    if let Some(stats) = stats {
                        out.push(SizeUpdate {
                            path,
                            folders: stats.folders,
                            files: stats.files,
                            bytes: stats.bytes,
                            complete: stats.complete,
                            known: stats.known,
                        });
                    }
                }
                Ok(ScanMessage::Finished { generation, root }) => {
                    if generation == current_generation {
                        self.scheduled.remove(&root);
                        self.pending_changed = true;
                    }
                }
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => break,
            }
        }
        out
    }
}

fn scan_worker(
    queue: Arc<ScanQueue>,
    generation: Arc<AtomicU64>,
    live_focus: Arc<RwLock<HashSet<u64>>>,
    tx: SyncSender<ScanMessage>,
    foreground_only: bool,
) {
    while let Some(mut task) = queue.take(foreground_only) {
        if task.generation == generation.load(Ordering::Relaxed)
            && should_calculate_local_folder_size(&task)
        {
            match scan_tree(&task, &generation, &live_focus, &queue, &tx) {
                ScanEnd::Done => {}
                // Its folder is no longer shown: finish it later, in the
                // background. Subfolders already sized keep their results.
                ScanEnd::Unfocused => {
                    task.focus = None;
                    queue.push(task);
                    continue;
                }
                ScanEnd::Yielded => {
                    queue.requeue_foreground(task);
                    continue;
                }
            }
        }
        let _ = tx.send(ScanMessage::Finished {
            generation: task.generation,
            root: task.root,
        });
    }
}

enum ScanEnd {
    Done,
    /// The task's folder is no longer shown.
    Unfocused,
    /// A newer shown folder has work waiting.
    Yielded,
}

/// Whether a foreground task's folder is still shown. Checked every few
/// hundred entries, so a walk stops soon after the user moves on.
fn focus_live(task: &ScanTask, live_focus: &RwLock<HashSet<u64>>) -> bool {
    task.focus.is_none_or(|focus| {
        live_focus
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .contains(&focus)
    })
}

struct DirFrame {
    path: PathBuf,
    reader: DirReader,
    stats: FolderStats,
}

/// Windows attribute bits, shared without pulling `windows-sys` into common logic.
const FILE_ATTR_HIDDEN: u32 = 0x2;
const FILE_ATTR_SYSTEM: u32 = 0x4;
const FILE_ATTR_DIRECTORY: u32 = 0x10;
const FILE_ATTR_REPARSE_POINT: u32 = 0x400;

/// One directory entry with its metadata captured during enumeration.
///
/// On Windows the fields come straight from the `FindFirstFileExW` record, so
/// a listing or recursive scan costs one kernel query per directory (with a
/// large fetch buffer) instead of one metadata call per file. Elsewhere the
/// entry is mapped from `std::fs`.
#[derive(Clone, Debug)]
pub(super) struct RawDirEntry {
    pub(super) name: OsString,
    pub(super) path: PathBuf,
    pub(super) attributes: u32,
    pub(super) is_dir: bool,
    pub(super) is_symlink: bool,
    pub(super) size: u64,
    pub(super) created: Option<std::time::SystemTime>,
    pub(super) accessed: Option<std::time::SystemTime>,
    pub(super) modified: Option<std::time::SystemTime>,
    /// False when the name is known but its metadata could not be read.
    pub(super) metadata_ok: bool,
    /// True when size/times/kind already describe the link target.
    /// `std` follows links; fast enumeration reports the link itself.
    pub(super) target_resolved: bool,
    /// Cloud Files state parsed from the same Windows enumeration record.
    pub(super) cloud_status: crate::cloud_sync::CloudFileStatus,
}

impl RawDirEntry {
    pub(super) fn name_lossy(&self) -> String {
        self.name.to_string_lossy().into_owned()
    }

    pub(super) fn is_reparse(&self) -> bool {
        self.attributes & FILE_ATTR_REPARSE_POINT != 0
    }

    /// True for filesystem links. Cloud Files placeholders remain ordinary
    /// files and directories for listing and scanning purposes.
    pub(super) fn is_link(&self) -> bool {
        self.is_symlink || (self.is_reparse() && !self.cloud_status.is_cloud_file())
    }

    pub(super) fn is_hidden(&self) -> bool {
        self.name.to_string_lossy().starts_with('.') || self.attributes & FILE_ATTR_HIDDEN != 0
    }

    pub(super) fn is_system(&self) -> bool {
        self.attributes & FILE_ATTR_SYSTEM != 0
    }
}

/// Map a `std` entry to the shared record. `metadata()` follows links, so the
/// result already describes the target.
fn map_std_entry(entry: &std::fs::DirEntry) -> io::Result<RawDirEntry> {
    let name = entry.file_name();
    let path = entry.path();
    let file_type = entry.file_type()?;
    let metadata = entry.metadata().ok();
    let attributes = {
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            metadata.as_ref().map_or(0, MetadataExt::file_attributes)
        }
        #[cfg(not(windows))]
        {
            let _ = &metadata;
            0u32
        }
    };
    Ok(RawDirEntry {
        name,
        path,
        attributes,
        is_dir: metadata.as_ref().is_some_and(|meta| meta.is_dir()),
        is_symlink: file_type.is_symlink(),
        size: metadata.as_ref().map_or(0, |meta| meta.len()),
        created: metadata.as_ref().and_then(|meta| meta.created().ok()),
        accessed: metadata.as_ref().and_then(|meta| meta.accessed().ok()),
        modified: metadata.as_ref().and_then(|meta| meta.modified().ok()),
        metadata_ok: metadata.is_some(),
        target_resolved: true,
        cloud_status: crate::cloud_sync::CloudFileStatus::default(),
    })
}

#[cfg(windows)]
fn filetime_to_system_time(
    time: windows_sys::Win32::Foundation::FILETIME,
) -> Option<std::time::SystemTime> {
    let ticks = (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime);
    if ticks == 0 {
        return None;
    }
    const WINDOWS_TO_UNIX_EPOCH_100NS: u64 = 116_444_736_000_000_000;
    let unix_100ns = ticks.checked_sub(WINDOWS_TO_UNIX_EPOCH_100NS)?;
    Some(
        std::time::UNIX_EPOCH
            + std::time::Duration::new(
                unix_100ns / 10_000_000,
                ((unix_100ns % 10_000_000) * 100) as u32,
            ),
    )
}

/// Streaming Windows directory reader backed by `FindFirstFileExW` with
/// `FIND_FIRST_EX_LARGE_FETCH`, so large directories arrive in kernel-sized
/// batches. Skips `.` and `..`; all other entries (including reparse points)
/// are yielded with their find-record metadata.
#[cfg(windows)]
pub(super) struct WindowsDirReader {
    handle: Option<windows_sys::Win32::Foundation::HANDLE>,
    dir: PathBuf,
    pending: Option<windows_sys::Win32::Storage::FileSystem::WIN32_FIND_DATAW>,
    finished: bool,
}

#[cfg(windows)]
impl WindowsDirReader {
    fn open(dir: &Path) -> io::Result<Self> {
        use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
        use windows_sys::Win32::Foundation::{GetLastError, ERROR_FILE_NOT_FOUND};
        use windows_sys::Win32::Storage::FileSystem::{
            FindExInfoBasic, FindExSearchNameMatch, FindFirstFileExW, FIND_FIRST_EX_LARGE_FETCH,
            WIN32_FIND_DATAW,
        };

        let mut pattern = windows_api_path(dir)?;
        pattern.pop();
        if !pattern.ends_with(&[b'\\' as u16]) && !pattern.ends_with(&[b'/' as u16]) {
            pattern.push(b'\\' as u16);
        }
        pattern.extend_from_slice(&[b'*' as u16, 0]);

        let mut data = WIN32_FIND_DATAW::default();
        // SAFETY: pattern is NUL-terminated (pushed 0 above) and lives for the call. data is a live out-parameter. A handle is kept only if it is not INVALID_HANDLE_VALUE.
        let handle = unsafe {
            FindFirstFileExW(
                pattern.as_ptr(),
                FindExInfoBasic,
                (&mut data as *mut WIN32_FIND_DATAW).cast::<std::ffi::c_void>(),
                FindExSearchNameMatch,
                std::ptr::null(),
                FIND_FIRST_EX_LARGE_FETCH,
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            let error = io::Error::last_os_error();
            // SAFETY: GetLastError is read right after the failing FindFirstFileExW call, on the same thread, before any other call can change it.
            if unsafe { GetLastError() } == ERROR_FILE_NOT_FOUND {
                // `dir\*` matches nothing: an empty but readable directory.
                return Ok(Self {
                    handle: None,
                    dir: dir.to_path_buf(),
                    pending: None,
                    finished: true,
                });
            }
            return Err(error);
        }
        Ok(Self {
            handle: Some(handle),
            dir: dir.to_path_buf(),
            pending: Some(data),
            finished: false,
        })
    }

    fn entry_from_data(
        &self,
        data: &windows_sys::Win32::Storage::FileSystem::WIN32_FIND_DATAW,
    ) -> Option<RawDirEntry> {
        use std::os::windows::ffi::OsStringExt;

        let end = data
            .cFileName
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(data.cFileName.len());
        let name = OsString::from_wide(&data.cFileName[..end]);
        let lossy = name.to_string_lossy();
        if lossy == "." || lossy == ".." {
            return None;
        }
        let cloud_status =
            crate::cloud_sync::status_from_attributes(data.dwFileAttributes, data.dwReserved0);
        let is_link =
            data.dwFileAttributes & FILE_ATTR_REPARSE_POINT != 0 && !cloud_status.is_cloud_file();
        Some(RawDirEntry {
            path: self.dir.join(&name),
            name,
            attributes: data.dwFileAttributes,
            is_dir: data.dwFileAttributes & FILE_ATTR_DIRECTORY != 0,
            is_symlink: false,
            size: (u64::from(data.nFileSizeHigh) << 32) | u64::from(data.nFileSizeLow),
            created: filetime_to_system_time(data.ftCreationTime),
            accessed: filetime_to_system_time(data.ftLastAccessTime),
            modified: filetime_to_system_time(data.ftLastWriteTime),
            metadata_ok: true,
            target_resolved: !is_link,
            cloud_status,
        })
    }
}

#[cfg(windows)]
impl Iterator for WindowsDirReader {
    type Item = io::Result<RawDirEntry>;

    fn next(&mut self) -> Option<Self::Item> {
        use windows_sys::Win32::Foundation::{GetLastError, ERROR_NO_MORE_FILES};
        use windows_sys::Win32::Storage::FileSystem::{FindNextFileW, WIN32_FIND_DATAW};

        loop {
            if self.finished {
                return None;
            }
            let data = if let Some(data) = self.pending.take() {
                data
            } else {
                let handle = self.handle?;
                let mut data = WIN32_FIND_DATAW::default();
                // SAFETY: handle is the valid find handle from FindFirstFileExW, kept until Drop closes it. data is a live out-parameter.
                if unsafe { FindNextFileW(handle, &mut data) } == 0 {
                    self.finished = true;
                    // SAFETY: GetLastError is read right after the failing FindNextFileW call, on the same thread.
                    if unsafe { GetLastError() } == ERROR_NO_MORE_FILES {
                        return None;
                    }
                    return Some(Err(io::Error::last_os_error()));
                }
                data
            };
            if let Some(entry) = self.entry_from_data(&data) {
                return Some(Ok(entry));
            }
        }
    }
}

#[cfg(windows)]
impl Drop for WindowsDirReader {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            // SAFETY: handle is the find handle from FindFirstFileExW, taken out of the Option so it closes exactly once.
            unsafe { windows_sys::Win32::Storage::FileSystem::FindClose(handle) };
        }
    }
}

pub(super) enum DirReader {
    #[cfg(windows)]
    Windows(WindowsDirReader),
    Std(std::fs::ReadDir),
}

pub(super) fn open_dir_reader(path: &Path) -> io::Result<DirReader> {
    #[cfg(windows)]
    {
        match WindowsDirReader::open(path) {
            Ok(reader) => Ok(DirReader::Windows(reader)),
            Err(_) => Ok(DirReader::Std(std::fs::read_dir(path)?)),
        }
    }
    #[cfg(not(windows))]
    {
        Ok(DirReader::Std(std::fs::read_dir(path)?))
    }
}

impl Iterator for DirReader {
    type Item = io::Result<RawDirEntry>;

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            #[cfg(windows)]
            Self::Windows(reader) => reader.next(),
            Self::Std(entries) => entries.next().map(|item| {
                let entry = item?;
                map_std_entry(&entry)
            }),
        }
    }
}

/// Walks `task.root`, sending stats for each folder as its subtree finishes.
/// `scan_tree` with no focus or queue, for tests of the walk itself.
#[cfg(test)]
fn scan_tree_alone(task: &ScanTask, generation: &AtomicU64, tx: &SyncSender<ScanMessage>) {
    let queue = ScanQueue {
        state: Mutex::new(QueueState {
            foreground: VecDeque::new(),
            pending: VecDeque::new(),
            stopped: false,
        }),
        ready: Condvar::new(),
    };
    scan_tree(task, generation, &RwLock::default(), &queue, tx);
}

/// A foreground walk stops early when its folder leaves focus, or steps aside
/// when a newer shown folder has work waiting.
fn scan_tree(
    task: &ScanTask,
    generation: &AtomicU64,
    live_focus: &RwLock<HashSet<u64>>,
    queue: &ScanQueue,
    tx: &SyncSender<ScanMessage>,
) -> ScanEnd {
    let reader = match open_dir_reader(&task.root) {
        Ok(reader) => reader,
        Err(_) => {
            let _ = tx.send(ScanMessage::Stats {
                generation: task.generation,
                path: task.root.clone(),
                stats: Some(FolderStats {
                    complete: false,
                    known: false,
                    ..FolderStats::default()
                }),
            });
            return ScanEnd::Done;
        }
    };
    let mut steps: u32 = 0;
    let mut stack = vec![DirFrame {
        path: task.root.clone(),
        reader,
        stats: FolderStats::default(),
    }];

    while !stack.is_empty() {
        if generation.load(Ordering::Relaxed) != task.generation {
            return ScanEnd::Done;
        }
        steps = steps.wrapping_add(1);
        if task.focus.is_some() && steps.is_multiple_of(256) {
            if !focus_live(task, live_focus) {
                return ScanEnd::Unfocused;
            }
            if queue.newer_waiting(task.stamp) {
                return ScanEnd::Yielded;
            }
        }
        let next = stack.last_mut().and_then(|frame| frame.reader.next());
        match next {
            Some(Ok(entry)) => {
                if entry.is_link() {
                    continue;
                }
                if !entry.metadata_ok {
                    if let Some(parent) = stack.last_mut() {
                        parent.stats.complete = false;
                    }
                    let _ = tx.send(ScanMessage::Stats {
                        generation: task.generation,
                        path: entry.path,
                        stats: None,
                    });
                    continue;
                }
                if entry.is_dir {
                    match open_dir_reader(&entry.path) {
                        Ok(reader) => stack.push(DirFrame {
                            path: entry.path,
                            reader,
                            stats: FolderStats::default(),
                        }),
                        Err(_) => {
                            if let Some(parent) = stack.last_mut() {
                                parent.stats.folders = parent.stats.folders.saturating_add(1);
                                parent.stats.complete = false;
                            }
                            let _ = tx.send(ScanMessage::Stats {
                                generation: task.generation,
                                path: entry.path,
                                stats: None,
                            });
                        }
                    }
                } else if let Some(frame) = stack.last_mut() {
                    frame.stats.files = frame.stats.files.saturating_add(1);
                    frame.stats.bytes = frame.stats.bytes.saturating_add(entry.size);
                }
            }
            Some(Err(_)) => {
                if let Some(frame) = stack.last_mut() {
                    frame.stats.complete = false;
                }
            }
            None => {
                let Some(frame) = stack.pop() else {
                    break;
                };
                let _ = tx.send(ScanMessage::Stats {
                    generation: task.generation,
                    path: frame.path,
                    stats: Some(frame.stats),
                });
                if let Some(parent) = stack.last_mut() {
                    parent.stats.add_child(frame.stats);
                }
            }
        }
    }
    ScanEnd::Done
}

fn apply_stats(row: &mut FileEntry, stats: FolderStats) {
    row.folder_totals = stats.known.then_some(crate::FolderTotals {
        bytes: stats.bytes,
        folders: stats.folders,
        files: stats.files,
        complete: stats.complete,
    });
    if !stats.known {
        row.view.folders = "Partial".into();
        row.view.files = "Partial".into();
        row.view.folder_usage = "Partial".into();
        row.view.size = "Partial".into();
        row.size_mb = -1.0;
        return;
    }
    let (size, mb) = format_size(stats.bytes);
    let marker = if stats.complete { "" } else { "≥ " };
    row.view.folders = format!("{marker}{}", format_count(stats.folders)).into();
    row.view.files = format!("{marker}{}", format_count(stats.files)).into();
    row.view.folder_usage = format!("{marker}{size}").into();
    row.view.size = format!("{marker}{size}").into();
    row.size_mb = mb;
}

/// Fill a folder row's recursive totals when they are already known exactly.
pub(crate) fn apply_folder_totals(row: &mut FileEntry, files: u64, folders: u64, bytes: u64) {
    apply_stats(
        row,
        FolderStats {
            folders,
            files,
            bytes,
            complete: true,
            known: true,
        },
    );
}

#[cfg(test)]
mod tests;

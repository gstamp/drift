//! Read-only Git status queries for visible file panels.
//!
//! Repository discovery and gitoxide calls run on one worker. A request batches
//! the visible panels so panels inside the same repository share one status
//! read.

use gix::bstr::ByteSlice;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use crate::worker::Worker;

const STATUS_THREAD_LIMIT: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeKind {
    Added,
    Conflict,
    Deleted,
    Modified,
    Renamed,
    Staged,
    StagedAndModified,
    Untracked,
}

impl ChangeKind {
    pub fn marker(self) -> &'static str {
        match self {
            Self::Added => "A",
            Self::Conflict => "!",
            Self::Deleted => "D",
            Self::Modified => "M",
            Self::Renamed => "R",
            Self::Staged => "S",
            Self::StagedAndModified => "±",
            Self::Untracked => "?",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Added => "Added",
            Self::Conflict => "Conflict",
            Self::Deleted => "Deleted",
            Self::Modified => "Modified",
            Self::Renamed => "Renamed",
            Self::Staged => "Staged",
            Self::StagedAndModified => "Staged and modified",
            Self::Untracked => "Untracked",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryStatus {
    Changed(ChangeKind),
    ContainsChanges(usize),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub root: PathBuf,
    pub branch: Option<String>,
    root_key: String,
    changes: HashMap<String, ChangeKind>,
    changed_descendants: Arc<HashMap<String, usize>>,
}

impl Snapshot {
    /// Whether `path` is the project's root or lies inside it.
    pub fn contains(&self, path: &Path) -> bool {
        let path = normalized_path(path);
        path.strip_prefix(&self.root_key)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    }

    pub fn entry_status_for(&self, path: &Path, is_directory: bool) -> Option<EntryStatus> {
        let path = normalized_path(path);
        let relative = path.strip_prefix(&self.root_key)?;
        let relative = relative.strip_prefix('/')?;
        if let Some(change) = self.changes.get(relative).copied() {
            return Some(EntryStatus::Changed(change));
        }
        if is_directory {
            return self
                .changed_descendants
                .get(relative)
                .copied()
                .map(EntryStatus::ContainsChanges);
        }
        None
    }
}

#[derive(Clone, Debug)]
pub struct PanelRequest {
    pub panel: crate::panels::PanelId,
    pub directory: PathBuf,
}

#[derive(Clone, Debug)]
pub struct PanelResult {
    pub panel: crate::panels::PanelId,
    pub directory: PathBuf,
    pub snapshot: Option<Snapshot>,
}

/// Keyed by panel. Batched, so panels in one repository share one read.
pub type StatusWorker = Worker<crate::panels::PanelId, PanelRequest, PanelResult>;

pub fn new_status_worker() -> StatusWorker {
    Worker::batched(
        "drift-git-status",
        |requests: Vec<PanelRequest>, shutdown: &Arc<AtomicBool>| {
            let mut snapshots = HashMap::<String, Option<Snapshot>>::new();
            requests
                .into_iter()
                .map(|request| {
                    let key = discovery_key(&request.directory);
                    let snapshot = snapshots
                        .entry(key)
                        .or_insert_with(|| {
                            read_snapshot_with_shutdown(&request.directory, shutdown)
                        })
                        .clone();
                    PanelResult {
                        panel: request.panel,
                        directory: request.directory,
                        snapshot,
                    }
                })
                .collect()
        },
    )
}

#[cfg(test)]
pub(crate) fn snapshot_for_tests(directory: &Path) -> Option<Snapshot> {
    read_snapshot(directory)
}

#[cfg(test)]
fn read_snapshot(directory: &Path) -> Option<Snapshot> {
    read_snapshot_with_shutdown(directory, &Arc::new(AtomicBool::new(false)))
}

fn read_snapshot_with_shutdown(directory: &Path, shutdown: &Arc<AtomicBool>) -> Option<Snapshot> {
    if shutdown.load(Ordering::Acquire) {
        return None;
    }
    let repo = gix::discover(directory).ok()?;
    let root = repo.workdir()?.to_path_buf();
    let branch = branch_name(&repo);
    let platform = repo
        .status(gix::progress::Discard)
        .ok()?
        .should_interrupt_owned(Arc::clone(shutdown))
        .index_worktree_options_mut(|options| {
            options.thread_limit = Some(STATUS_THREAD_LIMIT);
        })
        .untracked_files(gix::status::UntrackedFiles::Collapsed);
    let iterator = platform
        .into_iter(std::iter::empty::<gix::bstr::BString>())
        .ok()?;
    let mut changes = HashMap::new();
    for item in iterator {
        let item = item.ok()?;
        match item {
            gix::status::Item::TreeIndex(change) => {
                let kind = match change {
                    gix::diff::index::Change::Addition { .. } => ChangeKind::Added,
                    gix::diff::index::Change::Deletion { .. } => ChangeKind::Deleted,
                    gix::diff::index::Change::Modification { .. } => ChangeKind::Staged,
                    gix::diff::index::Change::Rewrite { copy: true, .. } => ChangeKind::Added,
                    gix::diff::index::Change::Rewrite { copy: false, .. } => ChangeKind::Renamed,
                };
                insert_change(&mut changes, change.location(), kind);
            }
            gix::status::Item::IndexWorktree(change) => {
                let Some(summary) = change.summary() else {
                    continue;
                };
                let kind = match change {
                    gix::status::index_worktree::Item::DirectoryContents { .. } => {
                        ChangeKind::Untracked
                    }
                    gix::status::index_worktree::Item::Rewrite { copy: true, .. } => {
                        ChangeKind::Added
                    }
                    gix::status::index_worktree::Item::Rewrite { copy: false, .. } => {
                        ChangeKind::Renamed
                    }
                    gix::status::index_worktree::Item::Modification { .. } => match summary {
                        gix::status::index_worktree::iter::Summary::Conflict => {
                            ChangeKind::Conflict
                        }
                        gix::status::index_worktree::iter::Summary::Removed => ChangeKind::Deleted,
                        gix::status::index_worktree::iter::Summary::Added
                        | gix::status::index_worktree::iter::Summary::IntentToAdd => {
                            ChangeKind::Added
                        }
                        gix::status::index_worktree::iter::Summary::Renamed => ChangeKind::Renamed,
                        gix::status::index_worktree::iter::Summary::Copied => ChangeKind::Added,
                        gix::status::index_worktree::iter::Summary::Modified
                        | gix::status::index_worktree::iter::Summary::TypeChange => {
                            ChangeKind::Modified
                        }
                    },
                };
                insert_change(&mut changes, change.rela_path(), kind);
            }
        }
    }
    let changed_descendants = Arc::new(changed_descendant_counts(&changes));
    let root_key = normalized_path(&root);
    Some(Snapshot {
        root,
        branch,
        root_key,
        changes,
        changed_descendants,
    })
}

fn changed_descendant_counts(changes: &HashMap<String, ChangeKind>) -> HashMap<String, usize> {
    let mut counts = HashMap::with_capacity(changes.len());
    for path in changes.keys() {
        let mut prefix_end = path.rfind('/');
        while let Some(end) = prefix_end {
            let directory = &path[..end];
            *counts.entry(directory.to_string()).or_default() += 1;
            prefix_end = directory.rfind('/');
        }
    }
    counts
}

fn branch_name(repo: &gix::Repository) -> Option<String> {
    repo.head_name()
        .ok()
        .flatten()
        .map(|head| head.shorten().to_string())
        .or_else(|| {
            repo.head()
                .ok()
                .filter(|head| head.is_detached())
                .map(|_| "HEAD".to_string())
        })
}

fn discovery_key(directory: &Path) -> String {
    gix::discover(directory)
        .ok()
        .and_then(|repo| repo.workdir().map(normalized_path))
        .unwrap_or_else(|| normalized_path(directory))
}

fn insert_change(
    changes: &mut HashMap<String, ChangeKind>,
    path: &gix::bstr::BStr,
    kind: ChangeKind,
) {
    let path = path.to_str_lossy();
    let key = normalized_path(Path::new(path.as_ref()));
    changes
        .entry(key)
        .and_modify(|existing| *existing = merge_change(*existing, kind))
        .or_insert(kind);
}

fn merge_change(existing: ChangeKind, incoming: ChangeKind) -> ChangeKind {
    use ChangeKind::*;
    if existing == Conflict || incoming == Conflict {
        return Conflict;
    }
    if existing == Renamed || incoming == Renamed {
        return Renamed;
    }
    if (matches!(existing, Added | Staged | Deleted) && matches!(incoming, Modified | Untracked))
        || (matches!(incoming, Added | Staged | Deleted)
            && matches!(existing, Modified | Untracked))
    {
        return StagedAndModified;
    }
    match (existing, incoming) {
        (Untracked, _) | (_, Untracked) => Untracked,
        (Deleted, _) | (_, Deleted) => Deleted,
        (Added, _) | (_, Added) => Added,
        (Staged, _) | (_, Staged) => Staged,
        _ => Modified,
    }
}

fn normalized_path(path: &Path) -> String {
    path.to_string_lossy()
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn fixture_dir() -> crate::test_support::TestPath {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = crate::test_support::TestPath::new(
            std::env::temp_dir().join(format!("drift-git-{nonce}")),
        );
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn reports_branch_and_collapses_untracked_directories() {
        let root = fixture_dir();
        gix::init(&root).unwrap();
        fs::create_dir_all(root.join("new-folder/deep")).unwrap();
        fs::write(root.join("new-folder/deep/file.txt"), "untracked\n").unwrap();

        let snapshot = read_snapshot(&root).unwrap();
        assert!(snapshot.branch.is_some());
        assert_eq!(
            snapshot.entry_status_for(&root.join("new-folder"), true),
            Some(EntryStatus::Changed(ChangeKind::Untracked))
        );
        assert_eq!(snapshot.changes.len(), 1);
        assert!(snapshot.changes.contains_key("new-folder"));
    }

    #[test]
    fn counts_changed_paths_for_each_parent_directory() {
        let root = PathBuf::from(r"C:\repo");
        let changes = HashMap::from([
            ("src/main.rs".to_string(), ChangeKind::Modified),
            ("src/ui/panel.rs".to_string(), ChangeKind::Added),
            ("docs/git.md".to_string(), ChangeKind::Staged),
        ]);
        let changed_descendants = changed_descendant_counts(&changes);
        let snapshot = Snapshot {
            root: root.clone(),
            branch: None,
            root_key: normalized_path(&root),
            changes,
            changed_descendants: Arc::new(changed_descendants),
        };

        assert_eq!(
            snapshot.entry_status_for(&root.join("src"), true),
            Some(EntryStatus::ContainsChanges(2))
        );
        assert_eq!(
            snapshot.entry_status_for(&root.join("src/ui"), true),
            Some(EntryStatus::ContainsChanges(1))
        );
        assert_eq!(
            snapshot.entry_status_for(&root.join("docs"), true),
            Some(EntryStatus::ContainsChanges(1))
        );
        assert_eq!(
            snapshot.entry_status_for(&root.join("src/main.rs"), false),
            Some(EntryStatus::Changed(ChangeKind::Modified))
        );
    }

    #[test]
    fn contains_paths_inside_the_project_only() {
        let root = PathBuf::from(r"C:\repo");
        let snapshot = Snapshot {
            root: root.clone(),
            branch: None,
            root_key: normalized_path(&root),
            changes: HashMap::new(),
            changed_descendants: Arc::new(HashMap::new()),
        };
        assert!(snapshot.contains(&root));
        assert!(snapshot.contains(Path::new(r"C:\repo\src\ui")));
        assert!(
            snapshot.contains(Path::new(r"c:\REPO\src")),
            "case-insensitive"
        );
        assert!(
            !snapshot.contains(Path::new(r"C:\repository")),
            "a sibling sharing a prefix"
        );
        assert!(!snapshot.contains(Path::new(r"C:\other")));
    }

    #[test]
    fn labels_detached_head_without_a_branch_name() {
        let root = fixture_dir();
        let repo = gix::init(&root).unwrap();
        fs::write(
            repo.path().join("HEAD"),
            "0000000000000000000000000000000000000000\n",
        )
        .unwrap();

        assert_eq!(branch_name(&repo).as_deref(), Some("HEAD"));
    }

    #[test]
    fn combines_staged_and_worktree_changes() {
        assert_eq!(
            merge_change(ChangeKind::Staged, ChangeKind::Modified),
            ChangeKind::StagedAndModified,
        );
    }
}

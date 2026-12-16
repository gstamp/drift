//! Git state for the panels: status snapshots per panel, the project diff
//! cache and its scroll positions, and the diff mode for each panel.

use crate::git;
use crate::git_diff::{self, DiffWorker};
use crate::panels::PanelId;
use gpui_kit::ScrollHandle;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;

pub(crate) struct Git {
    pub(crate) status_worker: git::StatusWorker,
    pub(crate) snapshots: HashMap<PanelId, git::Snapshot>,
    pub(crate) latest_requests: HashMap<PanelId, PathBuf>,
    pub(crate) status_pending: HashSet<PanelId>,
    pub(crate) diff_worker: DiffWorker,
    pub(crate) diff_mode: HashSet<PanelId>,
    pub(crate) diff_staged: HashSet<PanelId>,
    pub(crate) diff_cache: HashMap<PathBuf, Result<git_diff::ProjectDiff, git_diff::GitError>>,
    pub(crate) diff_cache_order: VecDeque<PathBuf>,
    pub(crate) diff_scrolls: HashMap<PanelId, (PathBuf, ScrollHandle)>,
    pub(crate) diff_scroll_targets: HashMap<PanelId, PathBuf>,
    pub(crate) diff_expanded_contexts: HashSet<(PanelId, PathBuf, bool, usize)>,
}

impl Git {
    pub(crate) fn new() -> Self {
        Self {
            status_worker: git::new_status_worker(),
            snapshots: HashMap::new(),
            latest_requests: HashMap::new(),
            status_pending: HashSet::new(),
            diff_worker: git_diff::new_diff_worker(),
            diff_mode: HashSet::new(),
            diff_staged: HashSet::new(),
            diff_cache: HashMap::new(),
            diff_cache_order: VecDeque::new(),
            diff_scrolls: HashMap::new(),
            diff_scroll_targets: HashMap::new(),
            diff_expanded_contexts: HashSet::new(),
        }
    }
}

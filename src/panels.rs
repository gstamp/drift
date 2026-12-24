//! Split panels and per-panel state for Drift (plan claim 2).
//!
//! The window holds one [`PanelNode`] tree. Each leaf owns a [`PanelView`]
//! with its own tabs, history, selection, sort, view and filters. Folder rows
//! live in a shared [`Store`] so panels reuse cached listings.

use crate::fs;
use crate::model::{Location, Selection, ViewMode};
use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};

pub mod history;
pub mod listing;
pub mod view_options;
pub use history::History;
pub use listing::Listing;
pub use view_options::ViewOptions;

#[cfg(test)]
fn breadcrumb_paths(path: &Path) -> Vec<String> {
    breadcrumb_paths_with_home(path, profile_home().as_deref())
}

/// User profile directory (`USERPROFILE` on Windows, `HOME` elsewhere),
/// expanded to the long display form so `SAMPLE~1`-style short components
/// never leak into breadcrumb prefix matching.
pub fn profile_home() -> Option<PathBuf> {
    #[cfg(windows)]
    let home = std::env::var_os("USERPROFILE");
    #[cfg(not(windows))]
    let home = std::env::var_os("HOME");
    home.map(PathBuf::from)
        .map(|home| fs::long_path_for(&home))
        .filter(|home| home.is_absolute())
}

/// Case-aware ancestor check: Windows paths compare case-insensitively.
fn path_starts_with(path: &Path, base: &Path) -> bool {
    if let Some(server) = fs::unc_server_path(base) {
        let path = path.to_string_lossy().to_lowercase();
        let server = server.to_string_lossy().to_lowercase();
        return path == server || path.starts_with(&format!("{server}\\"));
    }
    if path.starts_with(base) {
        return true;
    }
    #[cfg(windows)]
    {
        let mut parts = path.components();
        base.components().all(|part| {
            parts.next().is_some_and(|candidate| {
                candidate
                    .as_os_str()
                    .to_string_lossy()
                    .eq_ignore_ascii_case(&part.as_os_str().to_string_lossy())
            })
        })
    }
    #[cfg(not(windows))]
    {
        let _ = (path, base);
        false
    }
}

/// Breadcrumb keys for `path`, rooted at the profile folder when `home` is an
/// ancestor (profile paths are shown relative to the user folder).
/// Navigation keys stay absolute full paths; only the root segment changes.
fn breadcrumb_paths_with_home(path: &Path, home: Option<&Path>) -> Vec<String> {
    if let Some(server) = fs::unc_server_path(path) {
        return vec!["This PC".into(), server.to_string_lossy().into_owned()];
    }
    if let Some(home) = home {
        if path == home || path_starts_with(path, home) {
            let mut crumbs = vec![home.to_string_lossy().into_owned()];
            let skip = home.components().count();
            let mut accumulated = home.to_path_buf();
            for component in path.components().skip(skip) {
                if let Component::Normal(piece) = component {
                    accumulated.push(piece);
                    crumbs.push(accumulated.to_string_lossy().into_owned());
                }
            }
            return crumbs;
        }
    }
    let mut crumbs = vec!["This PC".to_string()];
    let mut accumulated = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(prefix) => {
                if let std::path::Prefix::UNC(server, _)
                | std::path::Prefix::VerbatimUNC(server, _) = prefix.kind()
                {
                    crumbs.push(format!(r"\\{}", server.to_string_lossy()));
                }
                accumulated.push(prefix.as_os_str());
                crumbs.push(accumulated.to_string_lossy().into_owned());
            }
            Component::RootDir => {
                accumulated.push(component.as_os_str());
                if crumbs.len() > 1 {
                    if let Some(last) = crumbs.last_mut() {
                        *last = accumulated.to_string_lossy().into_owned();
                    }
                } else {
                    crumbs.push(accumulated.to_string_lossy().into_owned());
                }
            }
            Component::Normal(part) => {
                accumulated.push(part);
                crumbs.push(accumulated.to_string_lossy().into_owned());
            }
            Component::CurDir | Component::ParentDir => {}
        }
    }
    crumbs
}

/// Display path for window titles and copy surfaces: profile paths render
/// relative to the profile parent (`Sam\.t3`), everything else stays full.
pub fn home_relative_display(key: &str, home: Option<&Path>) -> Option<String> {
    let home = home?;
    let parent = home.parent()?;
    let candidate = PathBuf::from(key);
    if !path_starts_with(&candidate, parent) {
        return None;
    }
    let skip = parent.components().count();
    let parts: Vec<String> = candidate
        .components()
        .skip(skip)
        .filter_map(|component| match component {
            Component::Normal(piece) => Some(piece.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    (!parts.is_empty()).then(|| parts.join("\\"))
}

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{AppContext, Context, Modifiers, Subscription, Window};

use crate::{FileEntry, FilterMode, SortKey};

pub use crate::model::PanelId;

/// Split direction. Side-by-side renders as a row, stacked as a column.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SplitDir {
    SideBySide,
    Stacked,
}

/// Unlimited split tree. Leaves point at panels by id.
#[derive(Clone, Debug, PartialEq)]
pub enum PanelNode {
    Leaf(PanelId),
    Split {
        dir: SplitDir,
        ratio: f32,
        first: Box<PanelNode>,
        second: Box<PanelNode>,
    },
}

impl PanelNode {
    /// All leaf ids, left to right.
    pub fn leaf_ids(&self, out: &mut Vec<PanelId>) {
        match self {
            PanelNode::Leaf(id) => out.push(*id),
            PanelNode::Split { first, second, .. } => {
                first.leaf_ids(out);
                second.leaf_ids(out);
            }
        }
    }

    /// Replace the leaf `id` with a split holding it plus `fresh`.
    #[cfg(test)]
    pub fn split_leaf(&mut self, id: PanelId, fresh: PanelId, dir: SplitDir) -> bool {
        self.split_leaf_ordered(id, fresh, dir, false)
    }

    /// Replace the leaf `id` with a split holding it plus `fresh`, optionally
    /// placing the fresh leaf first (left or top) in the split.
    pub fn split_leaf_ordered(
        &mut self,
        id: PanelId,
        fresh: PanelId,
        dir: SplitDir,
        fresh_first: bool,
    ) -> bool {
        match self {
            PanelNode::Leaf(leaf) if *leaf == id => {
                let original = Box::new(PanelNode::Leaf(id));
                let fresh = Box::new(PanelNode::Leaf(fresh));
                let (first, second) = if fresh_first {
                    (fresh, original)
                } else {
                    (original, fresh)
                };
                *self = PanelNode::Split {
                    dir,
                    ratio: 0.5,
                    first,
                    second,
                };
                true
            }
            PanelNode::Leaf(_) => false,
            PanelNode::Split { first, second, .. } => {
                first.split_leaf_ordered(id, fresh, dir, fresh_first)
                    || second.split_leaf_ordered(id, fresh, dir, fresh_first)
            }
        }
    }

    /// Clamp against the actual minimum sizes of both nested subtrees.
    pub fn set_split_ratio_with_minimum(&mut self, path: &[bool], ratio: f32, extent: f32) -> bool {
        let mut node = self;
        for branch in path {
            match node {
                Self::Split { first, second, .. } => node = if *branch { second } else { first },
                Self::Leaf(_) => return false,
            }
        }
        let Self::Split {
            dir,
            ratio: current,
            first,
            second,
        } = node
        else {
            return false;
        };
        let a = crate::tab_workspace::minimum_size(first);
        let b = crate::tab_workspace::minimum_size(second);
        let (a, b) = if *dir == SplitDir::SideBySide {
            (a.0, b.0)
        } else {
            (a.1, b.1)
        };
        if extent >= a + b {
            *current = ratio.clamp(a / extent, 1.0 - b / extent);
        } else {
            *current = ratio.clamp(0.15, 0.85);
        }
        true
    }

    /// Get a split's available axis size after applying same-axis ancestor
    /// proportions. `path` identifies the split itself, not one of its leaves.
    pub fn split_extent_at_path(
        &self,
        path: &[bool],
        axis: SplitDir,
        extent: f32,
        divider: f32,
    ) -> Option<f32> {
        if path.is_empty() {
            return matches!(self, PanelNode::Split { .. }).then_some(extent);
        }
        let PanelNode::Split {
            dir,
            ratio,
            first,
            second,
        } = self
        else {
            return None;
        };
        let first_branch = !path[0];
        let child_extent = if *dir == axis {
            (extent - divider).max(0.0) * if first_branch { *ratio } else { 1.0 - *ratio }
        } else {
            extent
        };
        let child = if first_branch { first } else { second };
        child.split_extent_at_path(&path[1..], axis, child_extent, divider)
    }

    /// Resolve the extent available to one leaf after applying all splits on
    /// the requested axis.
    pub fn leaf_extent_for_axis(
        &self,
        id: PanelId,
        axis: SplitDir,
        extent: f32,
        divider: f32,
    ) -> Option<f32> {
        match self {
            PanelNode::Leaf(leaf) => (*leaf == id).then_some(extent),
            PanelNode::Split {
                dir,
                ratio,
                first,
                second,
            } => {
                let (first_extent, second_extent) = if *dir == axis {
                    let available = (extent - divider).max(0.0);
                    (available * *ratio, available * (1.0 - *ratio))
                } else {
                    (extent, extent)
                };
                first
                    .leaf_extent_for_axis(id, axis, first_extent, divider)
                    .or_else(|| second.leaf_extent_for_axis(id, axis, second_extent, divider))
            }
        }
    }

    /// Drop the leaf `id`, collapsing its parent. Returns false to keep the
    /// last panel: the tree always holds at least one leaf.
    pub fn remove_leaf(&mut self, id: PanelId) -> bool {
        match self {
            PanelNode::Leaf(_) => false,
            PanelNode::Split { first, second, .. } => {
                if matches!(**first, PanelNode::Leaf(l) if l == id) {
                    *self = (**second).clone();
                    return true;
                }
                if matches!(**second, PanelNode::Leaf(l) if l == id) {
                    *self = (**first).clone();
                    return true;
                }
                first.remove_leaf(id) || second.remove_leaf(id)
            }
        }
    }

    pub fn leaf_count(&self) -> usize {
        match self {
            Self::Leaf(_) => 1,
            Self::Split { first, second, .. } => first.leaf_count() + second.leaf_count(),
        }
    }

    fn contains_leaf(&self, id: PanelId) -> bool {
        match self {
            Self::Leaf(leaf) => *leaf == id,
            Self::Split { first, second, .. } => {
                first.contains_leaf(id) || second.contains_leaf(id)
            }
        }
    }

    /// Set each split ratio in proportion to the number of leaves below it.
    /// This gives every leaf the same share of its parent region.
    pub fn equalize_all(&mut self) {
        if let Self::Split {
            ratio,
            first,
            second,
            ..
        } = self
        {
            let first_count = first.leaf_count();
            let total_count = first_count + second.leaf_count();
            *ratio = first_count as f32 / total_count as f32;
            first.equalize_all();
            second.equalize_all();
        }
    }

    /// Equalize the nearest split that contains `id`, leaving other branches
    /// untouched.
    pub fn equalize_siblings(&mut self, id: PanelId) -> bool {
        match self {
            Self::Leaf(_) => false,
            Self::Split {
                ratio,
                first,
                second,
                ..
            } => {
                if first.contains_leaf(id) {
                    if matches!(**first, Self::Split { .. }) && first.equalize_siblings(id) {
                        return true;
                    }
                } else if second.contains_leaf(id) {
                    if matches!(**second, Self::Split { .. }) && second.equalize_siblings(id) {
                        return true;
                    }
                } else {
                    return false;
                }
                let first_count = first.leaf_count();
                let total_count = first_count + second.leaf_count();
                *ratio = first_count as f32 / total_count as f32;
                true
            }
        }
    }
}

/// Shared folder cache plus backend, passed into panel ops so panel borrows
/// stay disjoint from the rest of the app state.
pub struct Store<'a> {
    pub datasets: &'a mut HashMap<String, Vec<FileEntry>>,
    pub backend: &'a mut Box<dyn fs::FsBackend>,
    /// The listing options every folder read in this store is made with.
    pub listing: fs::ListingOptions,
    pub portable: Option<&'a mut crate::portable_devices::PortableDeviceWorker>,
    /// Queue uncached folder reads instead of scanning them on the UI thread.
    pub async_directory_reads: bool,
}

impl Store<'_> {
    pub fn ensure_dataset(&mut self, key: &str, path: Option<&Path>) -> Vec<FileEntry> {
        if let Some(rows) = self.datasets.get(key) {
            return rows.clone();
        }

        let (rows, pending) = match path {
            Some(path) => match self.backend.cached_directory(path, self.listing) {
                Some(rows) => (rows, false),
                None if self.async_directory_reads
                    && self.backend.request_directory_read(path, self.listing) =>
                {
                    (Vec::new(), true)
                }
                None => (self.backend.read_dir(path, self.listing), false),
            },
            None if crate::portable_devices::parse_location_key(key).is_some() => {
                let Some(location) = crate::portable_devices::parse_location_key(key) else {
                    return Vec::new();
                };
                match self.portable.as_deref_mut() {
                    Some(worker) => match worker.cached_directory(key) {
                        Some(directory) if location.is_device_root() => (
                            crate::portable_devices::storage_file_entries(
                                &location,
                                &directory.entries,
                                worker.storages(),
                            ),
                            false,
                        ),
                        Some(directory) => (
                            crate::portable_devices::file_entries(&location, &directory.entries),
                            false,
                        ),
                        None => (Vec::new(), worker.request_directory(key)),
                    },
                    None => (Vec::new(), false),
                }
            }
            None if key == "This PC" => (fs::logical_drives(), false),
            None => (Vec::new(), false),
        };

        if !pending {
            if let Some(path) = path {
                let names = rows
                    .iter()
                    .filter(|entry| entry.is_folder)
                    .map(|entry| entry.view.name.to_string())
                    .collect();
                self.backend.request_sizes(path, names);
            }
        }
        self.datasets.insert(key.to_string(), rows.clone());
        rows
    }
}

pub struct ScopedSelection {
    pub names: Vec<String>,
    pub anchor: Option<String>,
    pub preview: Option<String>,
}

// Counts `PanelView::visible` passes (each one filters and sorts the whole
// listing), so tests can assert how often a key press sorts the listing.
#[cfg(test)]
thread_local! {
    pub(crate) static VISIBLE_PASSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Full file-view state for one leaf panel (plan shared record).
pub struct PanelView {
    pub tabs: crate::tabs::Tabs,
    pub active_tab: usize,
    pub current: String,
    pub current_path: Option<PathBuf>,
    /// Whether `current_path` can be bookmarked, remembered with the path it
    /// was worked out for so render never repeats the archive lookup.
    bookmark_cache: std::cell::RefCell<Option<(PathBuf, bool)>>,
    /// The panel's one selection, keyed by row location, for every view (P2.2).
    pub selection: Selection,
    /// The Columns column the selection is in. Selecting in another column
    /// starts a new selection there.
    pub column_selection_parent: Option<PathBuf>,
    /// Select the first visible child after a Columns directory read completes.
    pub column_pending_first_item: Option<PathBuf>,
    /// File selection deferred until an asynchronous parent-folder read ends.
    pub pending_selection: Option<(String, bool)>,
    pub pending_selection_reveal: bool,
    pub history: History,
    pub view_options: ViewOptions,
    pub collapsed_groups: HashSet<String>,
    pub expanded_tree_dirs: HashSet<PathBuf>,
    pub listing: Listing,
    pub show_menu: bool,
    pub content_zoom: i32,
    /// Current listing width, computed from panel and Inspector layout.
    pub content_width: f32,
    pub content_height: f32,
    pub columns_scroll_pending: bool,
    pub inspector_layout: String,
    pub preview: Option<usize>,
    pub preview_fit: bool,
    pub preview_expanded: bool,
    pub preview_ratio: f32,
    _sub: Subscription,
}

/// Where keyboard movement starts. Ctrl+arrows move the cursor, which sits on
/// its anchor without selecting it; otherwise the focus is the selection's
/// moving end, as before.
#[cfg(test)]
pub(crate) fn keyboard_cursor_position<T: PartialEq>(
    order: &[T],
    selected: &[T],
    anchor: Option<&T>,
) -> Option<usize> {
    keyboard_cursor_position_by(selected, anchor, |item| {
        order.iter().position(|row| row == item)
    })
}

/// `keyboard_cursor_position` with the row lookup supplied by the caller.
pub(crate) fn keyboard_cursor_position_by<T: PartialEq>(
    selected: &[T],
    anchor: Option<&T>,
    position: impl Fn(&T) -> Option<usize>,
) -> Option<usize> {
    anchor
        .filter(|anchor| !selected.contains(anchor))
        .and_then(&position)
        .or_else(|| selection_focus_position_by(selected, anchor, &position))
}

pub(crate) fn selection_focus_position<T: PartialEq>(
    order: &[T],
    selected: &[T],
    anchor: Option<&T>,
) -> Option<usize> {
    selection_focus_position_by(selected, anchor, |item| {
        order.iter().position(|row| row == item)
    })
}

/// `selection_focus_position` with the row lookup supplied by the caller.
pub(crate) fn selection_focus_position_by<T>(
    selected: &[T],
    anchor: Option<&T>,
    position: impl Fn(&T) -> Option<usize>,
) -> Option<usize> {
    let anchor_position = anchor.and_then(&position);
    let selected_positions: Vec<usize> = selected.iter().filter_map(&position).collect();
    let Some(first) = selected_positions.iter().min().copied() else {
        return anchor_position;
    };
    let last = selected_positions.iter().max().copied().unwrap_or(first);

    match anchor_position {
        Some(anchor) if anchor == first => Some(last),
        Some(anchor) if anchor == last => Some(first),
        _ => selected.iter().rev().find_map(&position),
    }
}

/// A cursor move worked out by `PanelView::plan_move`. With no anchor, the
/// single item becomes the whole selection.
pub struct SelectionMove {
    pub row: usize,
    pub items: Vec<Location>,
    pub extend: bool,
    pub anchor: Option<Location>,
}

pub(crate) fn item_visible(
    entry: &FileEntry,
    filter: FilterMode,
    show_files: bool,
    show_folders: bool,
    query: &str,
) -> bool {
    let kind_ok = (show_files && !entry.is_folder) || (show_folders && entry.is_folder);
    let mode_ok = match filter {
        FilterMode::All => true,
        FilterMode::FoldersOnly => entry.is_folder,
        FilterMode::FilesOnly => !entry.is_folder,
        FilterMode::LargeOnly => entry.size_mb >= 100.0,
    };
    kind_ok && mode_ok && (query.is_empty() || entry.view.name.to_lowercase().contains(query))
}

impl PanelView {
    /// The folder this panel shows, when it can be bookmarked. The answer is
    /// worked out once per location, so render can ask every frame.
    pub(crate) fn bookmarkable_directory(&self) -> Option<&Path> {
        let path = self.current_path.as_deref()?;
        let mut cache = self.bookmark_cache.borrow_mut();
        let eligible = match cache.as_ref() {
            Some((cached, eligible)) if cached == path => *eligible,
            _ => {
                let eligible =
                    !fs::is_recycle_bin_path(path) && crate::recent_locations::can_bookmark(path);
                *cache = Some((path.to_path_buf(), eligible));
                eligible
            }
        };
        eligible.then_some(path)
    }

    /// Build a leaf over `start_key` with an initial filter input.
    pub fn build(
        window: &mut Window,
        cx: &mut Context<crate::Drift>,
        id: PanelId,
        start_key: &str,
        store: &mut Store,
        tab_ids: &mut crate::ids::IdGen<crate::tabs::TabId>,
    ) -> Self {
        let file_filter = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("type to filter")
                .clean_on_escape()
        });
        let pid = id;
        let sub = cx.subscribe_in(
            &file_filter,
            window,
            move |this: &mut crate::Drift, s, e: &InputEvent, _, cx| {
                if matches!(e, InputEvent::Change) {
                    if let Some(p) = this.panels.get_mut(&pid) {
                        p.listing.file_query = s.read(cx).value().to_string();
                    }
                    cx.notify();
                }
            },
        );
        // Key the panel the way `navigate` does. A sidebar label such as
        // "Primary Disk (C:)" lists under its real path, so keeping the label
        // would look up a dataset that is never filled.
        let (start_key, start_path) = Self::canonical_key(start_key);
        let start_key = start_key.as_str();
        let mut view = Self {
            tabs: crate::tabs::Tabs::restore(vec![start_key.to_string()], Vec::new(), tab_ids),
            active_tab: 0,
            current: start_key.to_string(),
            current_path: start_path,
            bookmark_cache: std::cell::RefCell::new(None),
            selection: Selection::new(),
            column_selection_parent: None,
            column_pending_first_item: None,
            pending_selection: None,
            pending_selection_reveal: false,
            history: History::new(start_key.to_string()),
            view_options: ViewOptions::default(),
            collapsed_groups: HashSet::new(),
            expanded_tree_dirs: HashSet::new(),
            listing: Listing::new(file_filter),
            show_menu: false,
            content_zoom: 0,
            content_width: 800.0,
            content_height: 600.0,
            columns_scroll_pending: true,
            inspector_layout: "auto".into(),
            preview: None,
            preview_fit: true,
            preview_expanded: false,
            preview_ratio: crate::config::DEFAULT_PREVIEW_RATIO,
            _sub: sub,
        };
        view.ensure_rows(store, start_key);
        view
    }

    /// Canonical cache key plus real path for any sidebar label or path.
    pub fn canonical_key(key: &str) -> (String, Option<PathBuf>) {
        if key == "This PC" {
            return ("This PC".to_string(), None);
        }
        if crate::portable_devices::parse_location_key(key).is_some() {
            return (key.to_string(), None);
        }
        let as_path = PathBuf::from(key);
        if let Some(server) = fs::unc_server_path(&as_path) {
            return (server.to_string_lossy().into_owned(), Some(server));
        }
        if fs::is_recycle_bin_path(&as_path) {
            return (
                fs::RECYCLE_BIN_PATH.to_string(),
                Some(PathBuf::from(fs::RECYCLE_BIN_PATH)),
            );
        }
        if as_path.is_absolute() {
            // Expand 8.3 short components (`SAMPLE~1`) so breadcrumbs, titles
            // and recents show full folder names even when the request came
            // from a short path (e.g. `%TEMP%`).
            let long = fs::long_path_for(&as_path);
            return (long.to_string_lossy().into_owned(), Some(long));
        }
        match fs::resolve_place(key) {
            Some(p) => (p.to_string_lossy().into_owned(), Some(p)),
            None => (key.to_string(), None),
        }
    }

    /// Short display label for a cache key (tab strip, history).
    pub fn short_label(key: &str) -> String {
        if key == "This PC" {
            return "This PC".to_string();
        }
        if let Some(location) = crate::portable_devices::parse_location_key(key) {
            return location.name;
        }
        let path = PathBuf::from(key);
        if let Some(server) = fs::unc_server_path(&path) {
            return server
                .to_string_lossy()
                .trim_start_matches('\\')
                .to_string();
        }
        if fs::is_recycle_bin_path(&path) {
            return "Recycle Bin".to_string();
        }
        if !path.is_absolute() {
            return key.to_string();
        }
        #[cfg(windows)]
        if path.components().count() <= 2 {
            if let Some(Component::Prefix(prefix)) = path.components().next() {
                if let std::path::Prefix::UNC(server, share)
                | std::path::Prefix::VerbatimUNC(server, share) = prefix.kind()
                {
                    return format!(
                        "{} (\\\\{})",
                        share.to_string_lossy(),
                        server.to_string_lossy()
                    );
                }
            }
        }
        let drive = path.to_string_lossy().to_string();
        if drive == "C:\\" {
            return "Primary Disk (C:)".to_string();
        }
        if drive.len() == 3 && drive.ends_with(":\\") {
            let letter = drive.chars().next().unwrap_or('?');
            if key.len() <= 3 {
                return match letter {
                    'E' => "SecondaryDisk (E:)".to_string(),
                    'F' => "Local Disk (F:)".to_string(),
                    _ => format!("Local Disk ({letter}:)"),
                };
            }
        }
        path.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or(key.to_string())
    }

    /// Fill the row cache for `key` through the backend.
    pub fn ensure_rows(&mut self, store: &mut Store, key: &str) {
        let (ckey, path) = Self::canonical_key(key);
        if store.datasets.contains_key(&ckey) {
            // Refresh size scans for cache hits too.
            if let Some(rows) = store.datasets.get(&ckey) {
                let names = rows
                    .iter()
                    .filter(|e| e.is_folder)
                    .map(|e| e.view.name.to_string())
                    .collect();
                if let Some(dir) = &path {
                    store.backend.request_sizes(dir, names);
                }
            }
        } else {
            store.ensure_dataset(&ckey, path.as_deref());
        }
        if ckey == self.current {
            self.current_path = path;
        }
    }

    pub fn content_scale(&self) -> f32 {
        1.0 + self.content_zoom.clamp(-50, 200) as f32 / 100.0
    }

    pub fn entries<'a>(
        &'a self,
        datasets: &'a std::collections::HashMap<String, Vec<FileEntry>>,
    ) -> &'a [FileEntry] {
        if self.listing.include_subfolders {
            return self
                .listing
                .descendants
                .as_ref()
                .map(|scan| scan.rows.as_slice())
                .unwrap_or_default();
        }
        datasets
            .get(&self.current)
            .map(Vec::as_slice)
            .unwrap_or_default()
    }

    pub fn navigate(&mut self, store: &mut Store, key: &str) {
        self.listing.filter_typing = false;
        self.listing.descendants = None;
        self.listing.pending_scope_selection = None;
        if !self.listing.filter_pinned {
            self.listing.file_query.clear();
            self.listing.filter_reset_pending = true;
        }
        let (ckey, path) = Self::canonical_key(key);
        store.ensure_dataset(&ckey, path.as_deref());
        self.current = ckey.clone();
        self.current_path = path;
        self.selection.clear();
        self.column_selection_parent = None;
        self.column_pending_first_item = None;
        self.pending_selection = None;
        self.pending_selection_reveal = false;
        self.show_menu = false;
        self.listing.show_filter = false;
        self.preview = None;
        self.history.entries.truncate(self.history.index + 1);
        self.history.entries.push(ckey.clone());
        self.history.index = self.history.entries.len() - 1;
        if self.active_tab < self.tabs.len() {
            self.tabs.set_location(self.active_tab, ckey);
        }
    }

    /// Open an explicit disk path (GoTo, search results, tests).
    pub fn navigate_path(&mut self, store: &mut Store, path: &Path) {
        self.listing.filter_typing = false;
        self.listing.descendants = None;
        self.listing.pending_scope_selection = None;
        if !self.listing.filter_pinned {
            self.listing.file_query.clear();
            self.listing.filter_reset_pending = true;
        }
        let long = fs::unc_server_path(path).unwrap_or_else(|| fs::long_path_for(path));
        let key = long.to_string_lossy().into_owned();
        store.ensure_dataset(&key, Some(&long));
        self.current_path = Some(long);
        self.current = key.clone();
        self.selection.clear();
        self.column_selection_parent = None;
        self.column_pending_first_item = None;
        self.pending_selection = None;
        self.pending_selection_reveal = false;
        self.show_menu = false;
        self.listing.show_filter = false;
        self.preview = None;
        self.history.entries.truncate(self.history.index + 1);
        self.history.entries.push(key.clone());
        self.history.index = self.history.entries.len() - 1;
        if self.active_tab < self.tabs.len() {
            self.tabs.set_location(self.active_tab, key);
        }
    }

    pub fn go_history(&mut self, store: &mut Store, idx: usize) {
        if idx >= self.history.entries.len() {
            return;
        }
        self.listing.filter_typing = false;
        self.listing.descendants = None;
        self.listing.pending_scope_selection = None;
        if !self.listing.filter_pinned {
            self.listing.file_query.clear();
            self.listing.filter_reset_pending = true;
        }
        self.history.index = idx;
        let k = self.history.entries[idx].clone();
        let (ckey, path) = Self::canonical_key(&k);
        store.ensure_dataset(&ckey, path.as_deref());
        self.current = ckey.clone();
        self.current_path = path;
        self.selection.clear();
        self.column_selection_parent = None;
        self.column_pending_first_item = None;
        self.pending_selection = None;
        self.pending_selection_reveal = false;
        self.preview = None;
        if self.active_tab < self.tabs.len() {
            self.tabs.set_location(self.active_tab, ckey);
        }
    }

    /// Whether this panel lists Recycle Bin items, whose rows carry shell
    /// item IDs rather than paths.
    pub fn in_recycle_bin(&self) -> bool {
        self.current_path
            .as_deref()
            .is_some_and(fs::is_recycle_bin_path)
    }

    /// Whether the view selects by folder path (Tree and Columns) rather
    /// than by listing row. The Recycle Bin always shows a flat listing.
    pub fn uses_path_selection(&self) -> bool {
        matches!(self.view_options.view, ViewMode::Tree | ViewMode::Columns)
            && self
                .current_path
                .as_deref()
                .is_some_and(|path| !fs::is_recycle_bin_path(path))
    }

    /// Drops selected items that are not shown in the flat listing. The anchor
    /// falls back to the last item left.
    pub fn prune_selection_to_shown(&mut self, datasets: &HashMap<String, Vec<FileEntry>>) {
        if self.selection.is_empty() {
            return;
        }
        let shown: HashSet<Location> = self
            .shown_rows(datasets)
            .into_iter()
            .map(|(_, entry)| self.location_of(entry))
            .collect();
        self.selection.retain(|location| shown.contains(location));
        if self.selection.anchor().is_none() {
            let last = self.selection.items().last().cloned();
            self.selection.set_anchor(last);
        }
    }

    /// The selection key of a row in this panel's listing. A portable target
    /// wins, then the Recycle Bin item ID, then the row's own path, then the
    /// folder joined with the name. A row with none of those (This PC) is named
    /// by the listing key.
    pub fn location_of(&self, entry: &FileEntry) -> Location {
        if let Some(target) = &entry.portable_target {
            return Location::Portable(target.clone());
        }
        if self.in_recycle_bin() {
            return match &entry.path {
                Some(id) => Location::Shell(id.to_string_lossy().into_owned()),
                None => Location::virtual_row(&self.current, &entry.view.name),
            };
        }
        if let Some(path) = &entry.path {
            return Location::Native(path.clone());
        }
        match &self.current_path {
            Some(dir) => Location::Native(dir.join(entry.view.name.as_ref())),
            None => Location::virtual_row(&self.current, &entry.view.name),
        }
    }

    /// Whether `entry` is the row named by `location`, without building the
    /// row's location. Used for linear scans over large listings.
    pub fn entry_matches(&self, entry: &FileEntry, location: &Location, in_bin: bool) -> bool {
        match location {
            Location::Portable(target) => entry.portable_target.as_ref() == Some(target),
            _ if entry.portable_target.is_some() => false,
            Location::Shell(id) => {
                in_bin
                    && entry
                        .path
                        .as_ref()
                        .is_some_and(|path| path.as_os_str() == std::ffi::OsStr::new(id))
            }
            Location::Native(path) => {
                !in_bin
                    && match &entry.path {
                        Some(own) => own == path,
                        // The name rejects almost every row, so it goes
                        // before the longer folder comparison.
                        None => {
                            path.file_name() == Some(std::ffi::OsStr::new(entry.view.name.as_ref()))
                                && self
                                    .current_path
                                    .as_deref()
                                    .is_some_and(|dir| path.parent() == Some(dir))
                        }
                    }
            }
            Location::Virtual(_) => self.location_of(entry) == *location,
        }
    }

    pub fn is_entry_selected(&self, entry: &FileEntry) -> bool {
        match self.selection.len() {
            0 => false,
            // Renders check every row; a small selection is matched without
            // building the row's location.
            1..=8 => {
                let in_bin = self.in_recycle_bin();
                self.selection
                    .items()
                    .iter()
                    .any(|item| self.entry_matches(entry, item, in_bin))
            }
            _ => self.selection.contains(&self.location_of(entry)),
        }
    }

    /// The positions in `rows` (the raw listing, `entries`) of the selected
    /// rows, in selection order. Selected locations with no row are skipped.
    pub fn selected_indices(&self, rows: &[FileEntry]) -> Vec<usize> {
        let count = self.selection.len();
        if count == 0 {
            return Vec::new();
        }
        let in_bin = self.in_recycle_bin();
        if count <= 4 {
            return self
                .selection
                .items()
                .iter()
                .filter_map(|item| {
                    rows.iter()
                        .position(|entry| self.entry_matches(entry, item, in_bin))
                })
                .collect();
        }
        let order: HashMap<&Location, usize> = self
            .selection
            .items()
            .iter()
            .enumerate()
            .map(|(position, item)| (item, position))
            .collect();
        let mut hits: Vec<(usize, usize)> = rows
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| {
                order
                    .get(&self.location_of(entry))
                    .map(|position| (*position, index))
            })
            .collect();
        hits.sort_unstable();
        hits.into_iter().map(|(_, index)| index).collect()
    }

    /// The position in `rows` of the selection anchor.
    pub fn anchor_index(&self, rows: &[FileEntry]) -> Option<usize> {
        let anchor = self.selection.anchor()?;
        let in_bin = self.in_recycle_bin();
        rows.iter()
            .position(|entry| self.entry_matches(entry, anchor, in_bin))
    }

    /// The position in `rows` of the first selected row.
    pub fn first_selected_index(&self, rows: &[FileEntry]) -> Option<usize> {
        self.selected_indices(rows).into_iter().next()
    }

    /// The locations of `indices` in `rows`. Indices past the end are skipped.
    pub fn locations_at(&self, rows: &[FileEntry], indices: &[usize]) -> Vec<Location> {
        indices
            .iter()
            .filter_map(|index| rows.get(*index).map(|entry| self.location_of(entry)))
            .collect()
    }

    pub fn click_row(&mut self, rows: &[(usize, FileEntry)], idx: usize, modifiers: Modifiers) {
        let Some(position) = rows.iter().position(|(row_idx, _)| *row_idx == idx) else {
            return;
        };
        let clicked = self.location_of(&rows[position].1);
        if modifiers.shift {
            let in_bin = self.in_recycle_bin();
            let find = |location: &Location| {
                rows.iter()
                    .position(|(_, entry)| self.entry_matches(entry, location, in_bin))
            };
            let anchor_position = self
                .selection
                .anchor()
                .and_then(find)
                .or_else(|| self.selection.items().iter().find_map(find))
                .unwrap_or(position);
            let anchor = self.location_of(&rows[anchor_position].1);
            let start = anchor_position.min(position);
            let end = anchor_position.max(position);
            let range: Vec<Location> = rows[start..=end]
                .iter()
                .map(|(_, entry)| self.location_of(entry))
                .collect();
            if modifiers.control {
                self.selection.extend(range);
            } else {
                self.selection.replace(range, None);
            }
            self.selection.set_anchor(Some(anchor));
            if self.preview.is_some() {
                self.preview = (self.selection.len() == 1).then_some(idx);
            }
            return;
        }
        if modifiers.control {
            if self.selection.remove(&clicked) {
                if self.preview == Some(idx) {
                    self.preview = None;
                }
            } else {
                self.selection.insert(clicked.clone());
            }
            self.selection.set_anchor(Some(clicked));
            return;
        }
        self.selection.select_only(clicked);
        if self.preview.is_some() {
            self.preview = Some(idx);
        }
    }

    pub fn toggle_preview(&mut self, store: &Store) {
        if self.preview.is_some() {
            self.preview = None;
            return;
        }
        let first = self.first_selected_index(self.entries(store.datasets));
        if let Some(idx) = first {
            self.preview = Some(idx);
        } else if let Some((idx, entry)) = self.visible(store.datasets).into_iter().next() {
            let location = self.location_of(entry);
            self.selection.select_only(location);
            self.preview = Some(idx);
        }
    }

    /// Moves the cursor through `order`, the selectable rows in display order
    /// as (listing index, location).
    /// Works out a cursor move through `order`, the selectable rows in display
    /// order. Only the rows the move touches get a location built, so a key
    /// press on a large listing does not allocate per row.
    pub fn plan_move(
        &self,
        order: &[(usize, &FileEntry)],
        delta: isize,
        modifiers: Modifiers,
    ) -> Option<SelectionMove> {
        if order.is_empty() {
            return None;
        }
        let entries: Vec<&FileEntry> = order.iter().map(|(_, entry)| *entry).collect();
        let locate = self.row_locator(&entries);
        let anchor = self
            .selection
            .anchor()
            .filter(|anchor| locate(anchor).is_some())
            .or_else(|| {
                self.selection
                    .items()
                    .iter()
                    .find(|item| locate(item).is_some())
            });
        let anchor_position = anchor.and_then(&locate);
        let position = keyboard_cursor_position_by(self.selection.items(), anchor, &locate);
        let pos = position.unwrap_or(if delta < 0 { order.len() - 1 } else { 0 });
        let next = position.map_or(pos, |pos| {
            (pos as isize + delta).clamp(0, order.len() as isize - 1) as usize
        });
        let row = order[next].0;
        if !modifiers.shift {
            return Some(SelectionMove {
                row,
                items: vec![self.location_of(entries[next])],
                extend: false,
                anchor: None,
            });
        }
        let anchor_position = anchor_position.unwrap_or(pos);
        let start = anchor_position.min(next);
        let end = anchor_position.max(next);
        Some(SelectionMove {
            row,
            items: entries[start..=end]
                .iter()
                .map(|entry| self.location_of(entry))
                .collect(),
            extend: modifiers.control,
            anchor: Some(self.location_of(entries[anchor_position])),
        })
    }

    pub fn apply_move(&mut self, step: SelectionMove) {
        match step.anchor {
            None => {
                let only = step.items.into_iter().next();
                if let Some(location) = only {
                    self.selection.select_only(location);
                }
            }
            Some(anchor) => {
                if step.extend {
                    self.selection.extend(step.items);
                } else {
                    self.selection.replace(step.items, None);
                }
                self.selection.set_anchor(Some(anchor));
            }
        }
        if self.preview.is_some() {
            self.preview = (self.selection.len() == 1).then_some(step.row);
        }
    }

    /// Finds the position of a location in `rows` without building a location
    /// per row. A large selection indexes the rows once instead, so looking up
    /// each selected item stays linear overall.
    pub fn row_locator<'r>(
        &'r self,
        rows: &'r [&'r FileEntry],
    ) -> impl Fn(&Location) -> Option<usize> + 'r {
        let in_bin = self.in_recycle_bin();
        let index: Option<HashMap<Location, usize>> = (self.selection.len() > 8).then(|| {
            rows.iter()
                .enumerate()
                .rev()
                .map(|(position, entry)| (self.location_of(entry), position))
                .collect()
        });
        move |location: &Location| match &index {
            Some(index) => index.get(location).copied(),
            None => rows
                .iter()
                .position(|entry| self.entry_matches(entry, location, in_bin)),
        }
    }

    /// Where keyboard movement starts in `rows`, as in
    /// `keyboard_cursor_position`.
    pub fn cursor_position(&self, rows: &[&FileEntry]) -> Option<usize> {
        let locate = self.row_locator(rows);
        keyboard_cursor_position_by(self.selection.items(), self.selection.anchor(), &locate)
    }

    /// The selection's moving end in `rows`, as in `selection_focus_position`.
    pub fn focus_position(&self, rows: &[&FileEntry]) -> Option<usize> {
        let locate = self.row_locator(rows);
        selection_focus_position_by(self.selection.items(), self.selection.anchor(), &locate)
    }

    /// The rows that pass the filter, in listing order, borrowed and unsorted.
    /// Use this when only membership or counts matter; `visible` also sorts.
    pub fn shown_rows<'a>(
        &'a self,
        datasets: &'a HashMap<String, Vec<FileEntry>>,
    ) -> Vec<(usize, &'a FileEntry)> {
        let q = self.listing.file_query.to_lowercase();
        self.entries(datasets)
            .iter()
            .enumerate()
            .filter(|(_, f)| {
                item_visible(
                    f,
                    self.listing.filter,
                    self.listing.show_files,
                    self.listing.show_folders,
                    &q,
                )
            })
            .collect()
    }

    /// The visible rows in listing order sorted by the view's sort, borrowed
    /// from the dataset (no clones). Sorts on every call; key paths should
    /// call it once.
    pub fn visible<'a>(
        &'a self,
        datasets: &'a HashMap<String, Vec<FileEntry>>,
    ) -> Vec<(usize, &'a FileEntry)> {
        #[cfg(test)]
        VISIBLE_PASSES.with(|count| count.set(count.get() + 1));
        let mut v = self.shown_rows(datasets);
        v.sort_by(|a, b| {
            if self.current == "This PC"
                && self.view_options.sort_key == SortKey::Name
                && self.view_options.sort_asc
            {
                fn drive_letter(entry: &FileEntry) -> Option<char> {
                    let path = entry.path.as_ref()?.to_string_lossy();
                    let bytes = path.as_bytes();
                    (bytes.len() == 3
                        && bytes[1] == b':'
                        && (bytes[2] == b'\\' || bytes[2] == b'/'))
                        .then(|| (bytes[0] as char).to_ascii_uppercase())
                }

                match (drive_letter(a.1), drive_letter(b.1)) {
                    (Some(left), Some(right)) => left.cmp(&right),
                    (Some(_), None) => std::cmp::Ordering::Less,
                    (None, Some(_)) => std::cmp::Ordering::Greater,
                    (None, None) => {
                        a.1.view
                            .name
                            .to_lowercase()
                            .cmp(&b.1.view.name.to_lowercase())
                    }
                }
            } else {
                crate::listing_sort::compare_file_entries(
                    a.1,
                    b.1,
                    self.view_options.sort_key,
                    self.view_options.sort_asc,
                    self.view_options.folder_order,
                )
            }
        });
        v
    }

    pub fn has_visible_entries(&self, datasets: &HashMap<String, Vec<FileEntry>>) -> bool {
        let query = self.listing.file_query.to_lowercase();
        self.entries(datasets).iter().any(|entry| {
            item_visible(
                entry,
                self.listing.filter,
                self.listing.show_files,
                self.listing.show_folders,
                &query,
            )
        })
    }

    /// Breadcrumb keys from the current path (virtual roots stay short).
    pub fn crumbs(&self) -> Vec<String> {
        self.crumbs_for_path(self.current_path.as_deref(), &self.current)
    }

    pub fn visited_crumbs(&self) -> Vec<String> {
        if self.current == "This PC"
            || crate::portable_devices::parse_location_key(&self.current).is_some()
        {
            return self.crumbs();
        }
        let Some(tab) = self.tabs.record(self.active_tab) else {
            return self.crumbs();
        };
        let path = Path::new(&tab.breadcrumb_path);
        if self.current != "This PC" && !path_starts_with(path, Path::new(&self.current)) {
            return self.crumbs();
        }
        self.crumbs_for_path(
            (path.is_absolute() || fs::unc_server_path(path).is_some()).then_some(path),
            &tab.breadcrumb_path,
        )
    }

    fn crumbs_for_path(&self, path: Option<&Path>, key: &str) -> Vec<String> {
        if key == "This PC" {
            return vec!["This PC".to_string()];
        }
        if let Some(location) = crate::portable_devices::parse_location_key(key) {
            return std::iter::once("This PC".to_string())
                .chain(
                    location
                        .breadcrumb_locations()
                        .into_iter()
                        .map(|(key, _)| key),
                )
                .collect();
        }
        if path.is_some_and(fs::is_recycle_bin_path) {
            return vec!["This PC".to_string(), fs::RECYCLE_BIN_PATH.to_string()];
        }
        match path {
            None => vec!["This PC".to_string(), key.to_string()],
            // Profile paths are rooted at the user folder, so
            // C:\Users\<name>\Desktop becomes <name> › Desktop. Navigation keys
            // stay absolute; only the displayed crumbs are collapsed.
            Some(dir) => breadcrumb_paths_with_home(dir, profile_home().as_deref()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::EntryView;

    #[test]
    fn keyboard_cursor_stays_on_an_unselected_anchor() {
        let order = [0, 1, 2, 3, 4];
        // Ctrl+Down moved the cursor to row 3 without selecting it.
        assert_eq!(keyboard_cursor_position(&order, &[1], Some(&3)), Some(3));
        // A selected anchor keeps the existing focus rule.
        assert_eq!(keyboard_cursor_position(&order, &[1, 2], Some(&1)), Some(2));
        // Nothing selected and no anchor: no cursor.
        assert_eq!(keyboard_cursor_position(&order, &[], None), None);
    }

    fn entry(name: &str, is_folder: bool) -> FileEntry {
        FileEntry {
            view: EntryView {
                name: name.into(),
                kind: "--".into(),
                created: "--".into(),
                modified: "--".into(),
                accessed: "--".into(),
                folders: "--".into(),
                files: "--".into(),
                filesystem: "--".into(),
                free_space: "--".into(),
                deleted: "--".into(),
                original_location: "--".into(),
                size: "--".into(),
                volume_usage: "--".into(),
                folder_usage: "--".into(),
            },
            path: None,
            portable_target: None,
            mord: 0,
            modified_time: None,
            size_bytes: None,
            created_secs: None,
            accessed_secs: None,
            deleted_secs: None,
            size_mb: 0.0,
            folder_totals: None,
            volume_bytes: None,
            is_folder,
            cloud_status: crate::cloud_sync::CloudFileStatus::default(),
        }
    }

    #[test]
    fn file_and_folder_visibility_switches_compose_independently() {
        let file = entry("document.txt", false);
        let folder = entry("Documents", true);
        assert!(item_visible(&file, FilterMode::All, true, true, ""));
        assert!(item_visible(&folder, FilterMode::All, true, true, ""));
        assert!(!item_visible(&file, FilterMode::All, false, true, ""));
        assert!(item_visible(&folder, FilterMode::All, false, true, ""));
        assert!(item_visible(&file, FilterMode::All, true, false, ""));
        assert!(!item_visible(&folder, FilterMode::All, true, false, ""));
        assert!(!item_visible(&file, FilterMode::All, false, false, ""));
        assert!(!item_visible(&folder, FilterMode::All, false, false, ""));
    }

    #[test]
    fn recycle_bin_history_keeps_a_virtual_directory_target() {
        let (key, path) = PanelView::canonical_key(fs::RECYCLE_BIN_PATH);
        assert_eq!(key, fs::RECYCLE_BIN_PATH);
        assert_eq!(path, Some(PathBuf::from(fs::RECYCLE_BIN_PATH)));
        assert_eq!(PanelView::short_label(fs::RECYCLE_BIN_PATH), "Recycle Bin");
    }

    #[cfg(windows)]
    #[test]
    #[cfg(windows)]
    fn unc_root_labels_keep_the_share_and_host() {
        assert_eq!(
            PanelView::short_label(r"\\server\share"),
            r"share (\\server)"
        );
        assert_eq!(PanelView::short_label(r"\\server\share\folder"), "folder");
    }

    #[cfg(windows)]
    #[test]
    fn breadcrumbs_preserve_drive_and_unc_share_roots_and_spaced_names() {
        assert_eq!(breadcrumb_paths(Path::new(r"C:\")), vec!["This PC", r"C:\"]);
        assert_eq!(
            breadcrumb_paths(Path::new(r"\\server\share\folder")),
            vec![
                "This PC",
                r"\\server",
                r"\\server\share\",
                r"\\server\share\folder"
            ]
        );
        assert_eq!(
            breadcrumb_paths(Path::new(r"\\服务器\共享\目录")),
            vec![
                "This PC",
                r"\\服务器",
                r"\\服务器\共享\",
                r"\\服务器\共享\目录"
            ]
        );
        assert_eq!(
            breadcrumb_paths(Path::new(r"C:\Program Files\Vendor App")),
            vec![
                "This PC",
                r"C:\",
                r"C:\Program Files",
                r"C:\Program Files\Vendor App"
            ]
        );
        assert_eq!(
            breadcrumb_paths(Path::new(r"\\server\share\my folder")),
            vec![
                "This PC",
                r"\\server",
                r"\\server\share\",
                r"\\server\share\my folder"
            ]
        );
        assert_eq!(
            PanelView::short_label(r"C:\Program Files\Vendor App"),
            "Vendor App"
        );
        assert_eq!(PanelView::short_label(r"C:\"), "Primary Disk (C:)");
    }

    #[cfg(windows)]
    #[test]
    fn profile_paths_root_crumbs_at_the_home_folder() {
        let home = Path::new(r"C:\Users\Sam Example");
        assert_eq!(
            breadcrumb_paths_with_home(Path::new(r"C:\Users\Sam Example\.t3"), Some(home)),
            vec![r"C:\Users\Sam Example", r"C:\Users\Sam Example\.t3"]
        );
        assert_eq!(
            breadcrumb_paths_with_home(home, Some(home)),
            vec![r"C:\Users\Sam Example"]
        );
        // Drive-letter case must not defeat the home match.
        let lower_home = Path::new(r"c:\users\sam example");
        assert_eq!(
            breadcrumb_paths_with_home(Path::new(r"C:\Users\Sam Example\.t3"), Some(lower_home)),
            vec![r"c:\users\sam example", r"c:\users\sam example\.t3"]
        );
        // Outside the profile the This PC root stays.
        assert_eq!(
            breadcrumb_paths_with_home(Path::new(r"C:\Program Files"), Some(home))[0],
            "This PC"
        );
        assert_eq!(
            home_relative_display(r"C:\Users\Sam Example\.t3", Some(home)).as_deref(),
            Some(r"Sam Example\.t3")
        );
        assert_eq!(home_relative_display(r"C:\Program Files", Some(home)), None);
    }

    #[cfg(windows)]
    #[test]
    fn canonical_key_expands_short_names_before_breadcrumbs() {
        use std::os::windows::ffi::OsStrExt;
        use std::time::{SystemTime, UNIX_EPOCH};
        use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;

        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = crate::test_support::TestPath::new(
            std::env::temp_dir().join(format!("drift-crumb-short-fixture-{stamp}")),
        );
        let long = root.join("Long Folder Name With Spaces");
        std::fs::create_dir_all(&long).unwrap();
        let input: Vec<u16> = long.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut buffer = vec![0u16; 32768];
        let length =
            // SAFETY: input is NUL-terminated and buffer is 32768 units with its length passed, so the call writes within it.
            unsafe { GetShortPathNameW(input.as_ptr(), buffer.as_mut_ptr(), buffer.len() as u32) };
        assert!(length > 0);
        let short = String::from_utf16_lossy(&buffer[..length as usize]);
        assert!(short.contains('~'), "{short}");

        // `%TEMP%`-style short prefixes must not survive navigation: the key,
        // the stored path and the final crumb all use the long display form.
        let expected = fs::long_path_for(&long);
        let (key, path) = PanelView::canonical_key(&short);
        assert_eq!(key, expected.to_string_lossy());
        assert_eq!(path, Some(expected.clone()));
        let crumbs = breadcrumb_paths(&expected);
        assert_eq!(
            PanelView::short_label(crumbs.last().unwrap()),
            "Long Folder Name With Spaces"
        );
    }

    #[test]
    fn canonical_key_keeps_portable_location_as_a_provider_identity() {
        let key = crate::portable_devices::PortableItemRef::device_root("pnp-device", "Phone")
            .child("storage:primary", "Internal storage")
            .key();

        assert_eq!(PanelView::canonical_key(&key), (key.clone(), None));
        assert_eq!(PanelView::short_label(&key), "Internal storage");
    }

    #[test]
    fn split_then_remove_collapses() {
        let mut tree = PanelNode::Leaf(PanelId::from(0));
        assert!(tree.split_leaf(PanelId::from(0), PanelId::from(1), SplitDir::SideBySide));
        let mut ids = Vec::new();
        tree.leaf_ids(&mut ids);
        assert_eq!(ids, vec![PanelId::from(0), PanelId::from(1)]);
        assert!(tree.remove_leaf(PanelId::from(0)));
        assert!(matches!(tree, PanelNode::Leaf(id) if id == PanelId::from(1)));
        // The last leaf stays: nothing to collapse into.
        assert!(!tree.remove_leaf(PanelId::from(1)));
    }

    #[test]
    fn equalize_all_balances_recursive_leaf_areas() {
        let mut tree = PanelNode::Leaf(PanelId::from(0));
        assert!(tree.split_leaf(PanelId::from(0), PanelId::from(1), SplitDir::SideBySide));
        assert!(tree.split_leaf(PanelId::from(0), PanelId::from(2), SplitDir::Stacked));
        if let PanelNode::Split { ratio, first, .. } = &mut tree {
            *ratio = 0.9;
            if let PanelNode::Split { ratio, .. } = first.as_mut() {
                *ratio = 0.9;
            }
        }

        tree.equalize_all();

        let PanelNode::Split { ratio, first, .. } = tree else {
            panic!("expected root split")
        };
        assert!((ratio - 2.0 / 3.0).abs() < f32::EPSILON);
        let PanelNode::Split { ratio, .. } = *first else {
            panic!("expected nested split")
        };
        assert!((ratio - 0.5).abs() < f32::EPSILON);
    }

    #[test]
    fn equalize_siblings_changes_only_the_nearest_split() {
        let mut tree = PanelNode::Leaf(PanelId::from(0));
        assert!(tree.split_leaf(PanelId::from(0), PanelId::from(1), SplitDir::SideBySide));
        assert!(tree.split_leaf(PanelId::from(0), PanelId::from(2), SplitDir::Stacked));
        if let PanelNode::Split { ratio, first, .. } = &mut tree {
            *ratio = 0.9;
            if let PanelNode::Split { ratio, .. } = first.as_mut() {
                *ratio = 0.8;
            }
        }

        assert!(tree.equalize_siblings(PanelId::from(0)));

        let PanelNode::Split { ratio, first, .. } = tree else {
            panic!("expected root split")
        };
        assert!((ratio - 0.9).abs() < f32::EPSILON);
        let PanelNode::Split { ratio, .. } = *first else {
            panic!("expected nested split")
        };
        assert!((ratio - 0.5).abs() < f32::EPSILON);
    }

    #[test]
    fn equalize_siblings_weights_by_descendant_leaves() {
        let mut tree = PanelNode::Leaf(PanelId::from(0));
        assert!(tree.split_leaf(PanelId::from(0), PanelId::from(1), SplitDir::SideBySide));
        assert!(tree.split_leaf(PanelId::from(0), PanelId::from(2), SplitDir::Stacked));
        if let PanelNode::Split { ratio, first, .. } = &mut tree {
            *ratio = 0.9;
            if let PanelNode::Split { ratio, .. } = first.as_mut() {
                *ratio = 0.8;
            }
        }

        assert!(tree.equalize_siblings(PanelId::from(1)));

        let PanelNode::Split { ratio, first, .. } = tree else {
            panic!("expected root split")
        };
        assert!((ratio - 2.0 / 3.0).abs() < f32::EPSILON);
        let PanelNode::Split { ratio, .. } = *first else {
            panic!("expected nested split")
        };
        assert!((ratio - 0.8).abs() < f32::EPSILON);
    }

    #[test]
    fn remove_unknown_leaf_changes_nothing() {
        let mut tree = PanelNode::Leaf(PanelId::from(0));
        assert!(!tree.remove_leaf(PanelId::from(9)));
        assert!(matches!(tree, PanelNode::Leaf(id) if id == PanelId::from(0)));
    }
}

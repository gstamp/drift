use super::*;
use crate::state::bookmark_motion::BookmarkMotion;
use crate::state::chrome::BookmarkUndo;

impl Drift {
    pub(super) fn remember_network_share(&mut self, path: &Path) {
        let Some((root, _)) = fs::network_share_target(&path.to_string_lossy()) else {
            return;
        };
        let root = root.to_string_lossy().into_owned();
        if self
            .settings
            .known_network_shares
            .iter()
            .any(|saved| saved.eq_ignore_ascii_case(&root))
        {
            return;
        }
        let listing_state = self.capture_listing_refresh_state();
        self.settings.known_network_shares.push(root);
        self.locations.network_shares = fs::merge_network_shares(
            std::mem::take(&mut self.locations.network_shares),
            &self.settings.known_network_shares,
        );
        self.datasets
            .insert("This PC".into(), self.this_pc_entries());
        self.restore_listing_refresh_state(listing_state);
        self.save_settings();
        self.start_network_share_discovery();
    }

    pub(super) fn record_recent(&mut self, path: &Path) {
        if self.datasets.contains_key(path.to_string_lossy().as_ref())
            && !self.directory_read_pending(path)
            && self.backend.read_dir_error(path).is_none()
        {
            self.remember_network_share(path);
        }
        if self.settings.recent_storage() == config::RecentStorage::Never {
            return;
        }
        let key = fs::long_path_for(path).to_string_lossy().into_owned();
        let mut changed = false;
        if self.settings.recent_items.first() != Some(&key) {
            self.settings.recent_items.retain(|item| item != &key);
            self.settings.recent_items.insert(0, key.clone());
            self.settings.recent_items.truncate(20);
            changed = true;
        }
        if self.settings.track_recents && self.settings.recents.first() != Some(&key) {
            self.settings.recents.retain(|item| item != &key);
            self.settings.recents.insert(0, key);
            self.settings.recents.truncate(20);
            changed = true;
        }
        if changed {
            self.save_settings();
        }
    }

    pub(super) fn record_recent_item(&mut self, path: &Path) {
        if self.settings.recent_storage() == config::RecentStorage::Never {
            return;
        }
        let key = fs::long_path_for(path).to_string_lossy().into_owned();
        if self.settings.recent_items.first() == Some(&key) {
            return;
        }
        self.settings.recent_items.retain(|item| item != &key);
        self.settings.recent_items.insert(0, key);
        self.settings.recent_items.truncate(20);
        self.save_settings();
    }

    pub(super) fn recent_location_paths(&self, limit: usize) -> Vec<String> {
        if limit == 0 {
            return Vec::new();
        }
        let mut paths = Vec::new();
        for path in self
            .settings
            .recent_items
            .iter()
            .chain(self.settings.recents.iter())
        {
            if !paths.contains(path) {
                paths.push(path.clone());
                if paths.len() == limit {
                    break;
                }
            }
        }
        paths
    }

    pub(super) fn is_recent_file(&self, path: &Path) -> bool {
        let key = path.to_string_lossy();
        self.settings
            .recent_items
            .iter()
            .any(|item| item == key.as_ref())
            && !self
                .settings
                .recents
                .iter()
                .any(|item| item == key.as_ref())
    }

    pub(super) fn is_recent_item(&self, path: &Path) -> bool {
        self.settings.highlight_recents
            && (self
                .settings
                .recent_items
                .iter()
                .chain(self.settings.recents.iter())
                .any(|item| Path::new(item) == path))
    }

    /// The folder a panel shows, when it can be bookmarked. This PC, portable
    /// devices, the Recycle Bin and folders inside archives have no such folder.
    pub(super) fn bookmark_target(&self, id: PanelId) -> Option<PathBuf> {
        self.panel_directory(id)
            .filter(|path| !crate::archives::is_location(path))
    }

    /// Whether `path` is one of the saved bookmarks, compared as Windows paths.
    pub(crate) fn is_bookmarked(&self, path: &Path) -> bool {
        let path = path.to_string_lossy();
        self.settings
            .bookmarks
            .iter()
            .any(|item| same_bookmark_path(item, &path))
    }

    pub(super) fn toggle_bookmark(&mut self, path: &Path, cx: &mut Context<Self>) {
        let key = path.to_string_lossy();
        let label = bookmark_label(path);
        if let Some(idx) = self
            .settings
            .bookmarks
            .iter()
            .position(|item| same_bookmark_path(item, &key))
        {
            self.remove_bookmark_at(idx, cx);
        } else {
            self.settings.bookmarks.push(key.into_owned());
            self.chrome.status_message = Some(format!("Bookmarked \"{label}\""));
            self.record_bookmark_motion(path, true);
            self.save_settings();
        }
    }

    /// Removes the bookmark at `index` and offers Undo through the status area.
    pub(crate) fn remove_bookmark_at(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.settings.bookmarks.len() {
            return;
        }
        let stored = self.settings.bookmarks.remove(index);
        let path = PathBuf::from(&stored);
        let label = bookmark_label(&path);
        let message = format!("Removed bookmark \"{label}\"");
        self.chrome.status_message = Some(message.clone());
        // One one-shot timer per removal; replacing the undo cancels the old one.
        let expiry = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(BookmarkUndo::LIFETIME).await;
            let _ = this.update(cx, |this, cx| {
                if this.chrome.bookmark_undo.as_ref().is_some_and(|undo| {
                    this.chrome.status_message.as_deref() == Some(&undo.message)
                }) {
                    this.chrome.status_message = None;
                }
                this.chrome.bookmark_undo = None;
                cx.notify();
            });
        });
        self.chrome.bookmark_undo = Some(BookmarkUndo {
            path: stored,
            index,
            label,
            message,
            _expiry: expiry,
        });
        self.record_bookmark_motion(&path, false);
        self.save_settings();
    }

    /// The pending Undo, only while the status area still shows its message.
    pub(crate) fn live_bookmark_undo(&self) -> Option<&BookmarkUndo> {
        self.chrome
            .bookmark_undo
            .as_ref()
            .filter(|undo| self.chrome.status_message.as_deref() == Some(undo.message.as_str()))
    }

    /// Puts the last removed bookmark back where it was.
    pub(crate) fn undo_bookmark_removal(&mut self) {
        let Some(undo) = self.chrome.bookmark_undo.take() else {
            return;
        };
        if !self
            .settings
            .bookmarks
            .iter()
            .any(|item| same_bookmark_path(item, &undo.path))
        {
            let at = undo.index.min(self.settings.bookmarks.len());
            self.settings.bookmarks.insert(at, undo.path.clone());
            self.record_bookmark_motion(Path::new(&undo.path), true);
            self.save_settings();
        }
        self.chrome.status_message = Some(format!("Restored bookmark \"{}\"", undo.label));
    }

    /// Moves the bookmark at `index` one place up or down.
    pub(crate) fn move_bookmark(&mut self, index: usize, down: bool) {
        let len = self.settings.bookmarks.len();
        let target = if down {
            index + 1
        } else {
            match index.checked_sub(1) {
                Some(target) => target,
                None => return,
            }
        };
        if index >= len || target >= len {
            return;
        }
        self.settings.bookmarks.swap(index, target);
        self.save_settings();
    }

    /// Starts the add or remove animation. Every way of toggling a bookmark
    /// comes through `toggle_bookmark`, so they all animate alike.
    fn record_bookmark_motion(&mut self, path: &Path, added: bool) {
        self.chrome.bookmark_toggles += 1;
        // Last frame's row bounds belong to an earlier bookmark.
        self.layout_cache.sidebar_new_bookmark_bounds.set(None);
        self.chrome.bookmark_motion = Some(BookmarkMotion::new(
            path.to_path_buf(),
            added,
            self.chrome.bookmark_toggles,
            std::time::Instant::now(),
        ));
    }

    /// Advances the bookmark animation to `now` and drops it once it has
    /// finished or motion is off. True while another frame is needed.
    pub(super) fn tick_bookmark_motion(&mut self, now: std::time::Instant, reduce: bool) -> bool {
        let Some(motion) = self.chrome.bookmark_motion.as_mut() else {
            return false;
        };
        if !reduce && motion.sample(now) {
            return true;
        }
        self.chrome.bookmark_motion = None;
        false
    }
}

/// The part of a stored bookmark path that is compared: a trailing backslash is
/// ignored, except that a drive root keeps its `\` so `C:\` stays distinct from `C:`.
fn bookmark_compare_form(path: &str) -> &str {
    let trimmed = path.trim_end_matches('\\');
    if trimmed.is_empty() {
        return path;
    }
    if trimmed.ends_with(':') {
        return path.get(..trimmed.len() + 1).unwrap_or(path);
    }
    trimmed
}

/// Windows paths are case-insensitive. Compared without allocating, since the
/// address bar asks this every frame.
pub(crate) fn same_bookmark_path(stored: &str, path: &str) -> bool {
    bookmark_compare_form(stored)
        .chars()
        .flat_map(char::to_lowercase)
        .eq(bookmark_compare_form(path)
            .chars()
            .flat_map(char::to_lowercase))
}

/// The folder's own name for status messages, or the full path for a drive root.
fn bookmark_label(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.to_string_lossy().into_owned(),
        |name| name.to_string_lossy().into_owned(),
    )
}

use super::*;
use crate::state::bookmark_motion::BookmarkMotion;
use crate::state::chrome::{BookmarkUndo, MissingBookmarkPrompt};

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
        self.panels
            .get(&id)?
            .bookmarkable_directory()
            .map(Path::to_path_buf)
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

    /// Removes the bookmark for `path`, if there is one, offering Undo.
    pub(crate) fn remove_bookmark_path(&mut self, path: &Path, cx: &mut Context<Self>) {
        let key = path.to_string_lossy();
        if let Some(index) = self
            .settings
            .bookmarks
            .iter()
            .position(|item| same_bookmark_path(item, &key))
        {
            self.remove_bookmark_at(index, cx);
        }
    }

    /// Removes the bookmark at `index` and offers Undo through the status area.
    pub(crate) fn remove_bookmark_at(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.settings.bookmarks.len() {
            return;
        }
        let stored = self.settings.bookmarks.remove(index);
        if self.sidebar_state.bookmark_rename.as_deref() == Some(stored.as_str()) {
            self.sidebar_state.bookmark_rename = None;
        }
        let custom_label = self.settings.bookmark_labels.remove(&stored);
        let path = PathBuf::from(&stored);
        let message = format!("Removed bookmark \"{}\"", bookmark_label(&path));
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
            custom_label,
            index,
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
            if let Some(custom) = undo.custom_label.clone() {
                self.settings
                    .bookmark_labels
                    .insert(undo.path.clone(), custom);
            }
            self.record_bookmark_motion(Path::new(&undo.path), true);
            self.save_settings();
        }
        self.chrome.status_message = Some(format!(
            "Restored bookmark \"{}\"",
            bookmark_label(Path::new(&undo.path))
        ));
    }

    /// Points bookmarks at their new paths after folders were renamed or
    /// moved, keeping each custom label and a pending Undo with its bookmark.
    pub(crate) fn remap_bookmarks(&mut self, remap: impl Fn(&str) -> Option<String>) {
        for value in &mut self.settings.bookmarks {
            if let Some(key) = remap(value) {
                *value = key;
            }
        }
        if !self.settings.bookmark_labels.is_empty() {
            self.settings.bookmark_labels = std::mem::take(&mut self.settings.bookmark_labels)
                .into_iter()
                .map(|(key, label)| (remap(&key).unwrap_or(key), label))
                .collect();
        }
        if let Some(undo) = self.chrome.bookmark_undo.as_mut() {
            if let Some(key) = remap(&undo.path) {
                undo.path = key;
            }
        }
        if let Some(rename) = self.sidebar_state.bookmark_rename.as_mut() {
            if let Some(key) = remap(rename) {
                *rename = key;
            }
        }
    }

    /// Moves the bookmark at `index` one place up or down.
    pub(crate) fn move_bookmark(&mut self, index: usize, down: bool) {
        let target = if down {
            index + 1
        } else {
            match index.checked_sub(1) {
                Some(target) => target,
                None => return,
            }
        };
        self.reorder_bookmark(index, target);
    }

    /// The label a bookmark shows: its custom label, else `None`.
    pub(crate) fn bookmark_custom_label(&self, stored: &str) -> Option<&str> {
        self.settings
            .bookmark_labels
            .get(stored)
            .map(String::as_str)
            .filter(|label| !label.is_empty())
    }

    /// The text of a bookmark's sidebar row.
    pub(crate) fn sidebar_bookmark_label(&self, stored: &str) -> String {
        if let Some(custom) = self.bookmark_custom_label(stored) {
            custom.to_owned()
        } else if self
            .settings
            .sidebar_path_groups
            .iter()
            .any(|group| group == "Bookmarks")
        {
            stored.to_owned()
        } else {
            self.path_short_label(stored)
        }
    }

    /// Sets or clears (empty or whitespace-only text) a bookmark's custom label.
    pub(crate) fn set_bookmark_label(&mut self, stored: &str, label: &str) {
        if !self.settings.bookmarks.iter().any(|item| item == stored) {
            return;
        }
        let label = label.trim();
        if label.is_empty() {
            self.settings.bookmark_labels.remove(stored);
        } else {
            self.settings
                .bookmark_labels
                .insert(stored.to_owned(), label.to_owned());
        }
        self.save_settings();
    }

    /// Adds the folders among `paths` as bookmarks, at `at` (or at the end).
    /// Files, archive and virtual locations, and folders already bookmarked are
    /// ignored; `folders` is what the drag source knew to be a folder, so the
    /// drop never stats the disk. Returns how many were added, and says why
    /// when none were.
    pub(crate) fn add_bookmarks_from_drop(
        &mut self,
        paths: &[PathBuf],
        folders: &[PathBuf],
        at: Option<usize>,
    ) -> usize {
        let mut added: Vec<PathBuf> = Vec::new();
        let mut already = false;
        for path in paths.iter().filter(|path| folders.contains(path)) {
            let key = path.to_string_lossy();
            if !can_bookmark(path) {
                continue;
            }
            if self.is_bookmarked(path)
                || added
                    .iter()
                    .any(|seen| same_bookmark_path(&seen.to_string_lossy(), &key))
            {
                already = true;
                continue;
            }
            added.push(path.clone());
        }
        if added.is_empty() {
            self.chrome.status_message = Some(
                if already {
                    "Already bookmarked"
                } else {
                    "Only folders can be bookmarked"
                }
                .into(),
            );
            return 0;
        }
        let at = at.unwrap_or(usize::MAX).min(self.settings.bookmarks.len());
        self.settings.bookmarks.splice(
            at..at,
            added.iter().map(|path| path.to_string_lossy().into_owned()),
        );
        self.chrome.status_message = Some(match added.as_slice() {
            [only] => format!("Bookmarked \"{}\"", bookmark_label(only)),
            many => format!("Bookmarked {} folders", many.len()),
        });
        if let Some(last) = added.last() {
            self.record_bookmark_motion(last, true);
        }
        self.save_settings();
        added.len()
    }

    /// Moves the bookmark at `from` so it ends up at index `to`.
    pub(crate) fn reorder_bookmark(&mut self, from: usize, to: usize) {
        let len = self.settings.bookmarks.len();
        if from >= len || to >= len || from == to {
            return;
        }
        let item = self.settings.bookmarks.remove(from);
        self.settings.bookmarks.insert(to, item);
        self.save_settings();
    }

    /// Starts renaming a bookmark's label in its sidebar row.
    pub(crate) fn start_bookmark_rename(
        &mut self,
        stored: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.settings.bookmarks.iter().any(|item| item == stored) {
            return;
        }
        let current = self
            .bookmark_custom_label(stored)
            .map_or_else(|| self.path_short_label(stored), str::to_owned);
        self.close_overlays();
        self.sidebar_state.bookmark_rename = Some(stored.to_owned());
        let input = self.sidebar_state.bookmark_rename_input.clone();
        input.update(cx, |state, cx| {
            state.set_value(current, window, cx);
            state.select_all(window, cx);
        });
        let handle = input.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    /// Applies the edited label. Empty text clears back to the folder name.
    pub(crate) fn commit_bookmark_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(stored) = self.sidebar_state.bookmark_rename.take() else {
            return;
        };
        let text = self
            .sidebar_state
            .bookmark_rename_input
            .read(cx)
            .value()
            .to_string();
        // Typing back the folder's own name is no custom label at all.
        let text = if text.trim() == self.path_short_label(&stored) {
            String::new()
        } else {
            text
        };
        self.set_bookmark_label(&stored, &text);
        window.focus(&self.chrome.focus_handle, cx);
        cx.notify();
    }

    /// Whether a rename input is on screen: the bookmark still exists and its
    /// row is drawn, which needs the expanded sidebar, an open Bookmarks group
    /// and a filter that does not hide it.
    pub(crate) fn bookmark_rename_showing(&self) -> bool {
        let Some(stored) = self.sidebar_state.bookmark_rename.as_deref() else {
            return false;
        };
        if self.sidebar_state.collapsed
            || self.sidebar_state.hide_bookmarks
            || !self.settings.quick_access_visible
            || !self.settings.bookmarks.iter().any(|item| item == stored)
        {
            return false;
        }
        let query = self.sidebar.text().to_lowercase();
        query.is_empty()
            || self
                .sidebar_bookmark_label(stored)
                .to_lowercase()
                .contains(&query)
            || stored.to_lowercase().contains(&query)
    }

    /// Drops a rename whose input is no longer drawn, so it cannot linger and
    /// swallow the next click or Escape. Run at the top of each frame.
    pub(crate) fn drop_hidden_bookmark_rename(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.sidebar_state.bookmark_rename.is_some() && !self.bookmark_rename_showing() {
            self.sidebar_state.bookmark_rename = None;
        }
        if self.sidebar_state.bookmark_rename.is_none() {
            let input = self
                .sidebar_state
                .bookmark_rename_input
                .read(cx)
                .focus_handle(cx);
            if input.is_focused(window) {
                window.focus(&self.chrome.focus_handle, cx);
            }
        }
    }

    pub(crate) fn cancel_bookmark_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sidebar_state.bookmark_rename.take().is_some() {
            window.focus(&self.chrome.focus_handle, cx);
            cx.notify();
        }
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

    /// Whether the folder of a stored bookmark was missing at the last check.
    pub(crate) fn is_bookmark_missing(&self, stored: &str) -> bool {
        self.chrome.missing_bookmarks.contains(stored)
    }

    /// Asks for the bookmarks to be checked again. The next backend poll runs
    /// the check, so callers without a `Context` can ask too.
    pub(crate) fn request_bookmark_check(&mut self) {
        if !self.settings.bookmarks.is_empty() || !self.chrome.missing_bookmarks.is_empty() {
            self.chrome.bookmark_check_due = true;
        }
    }

    /// Starts a requested check off the UI thread. A folder on an offline share
    /// can take seconds to answer, so the check never blocks, and only one runs
    /// at a time; a request made meanwhile runs once it finishes.
    pub(crate) fn start_due_bookmark_check(&mut self, cx: &mut Context<Self>) {
        if !self.chrome.bookmark_check_due || self.chrome.bookmark_check_running {
            return;
        }
        self.chrome.bookmark_check_due = false;
        self.chrome.bookmark_check_running = true;
        let paths = self.settings.bookmarks.clone();
        let check = cx
            .background_executor()
            .spawn(async move { missing_folders(&paths) });
        cx.spawn(async move |this, cx| {
            let missing = check.await;
            let _ = this.update(cx, |this, cx| {
                this.chrome.bookmark_check_running = false;
                if this.chrome.missing_bookmarks != missing {
                    this.chrome.missing_bookmarks = missing;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// A folder read for `path` finished. A failed read of a bookmarked folder
    /// asks for a check, so the sidebar shows it missing; a good read of one
    /// marked missing shows that it is back.
    pub(crate) fn note_bookmark_read(&mut self, path: &Path, failed: bool) {
        if self.settings.bookmarks.is_empty() || !self.is_bookmarked(path) {
            return;
        }
        if failed {
            self.request_bookmark_check();
            return;
        }
        let key = path.to_string_lossy();
        self.chrome
            .missing_bookmarks
            .retain(|stored| !same_bookmark_path(stored, &key));
    }

    /// Opens a bookmark from the sidebar. A bookmark known to be missing is
    /// checked again first, off the UI thread: if the folder is back it opens,
    /// otherwise the status line says so and offers to remove it, rather than
    /// opening a listing that can only fail.
    pub(crate) fn open_bookmark(
        &mut self,
        stored: &str,
        new_tab: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_bookmark_missing(stored) {
            self.open_bookmark_now(stored, new_tab, window, cx);
            return;
        }
        let stored = stored.to_string();
        let probe = PathBuf::from(&stored);
        let check = cx
            .background_executor()
            .spawn(async move { probe.is_dir() });
        cx.spawn_in(window, async move |this, cx| {
            let exists = check.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if exists {
                    this.chrome.missing_bookmarks.remove(&stored);
                    this.open_bookmark_now(&stored, new_tab, window, cx);
                } else {
                    this.prompt_missing_bookmark(&stored);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn open_bookmark_now(
        &mut self,
        stored: &str,
        new_tab: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if new_tab {
            self.open_location_tab(self.active, stored, window, cx);
        } else {
            let active = self.active;
            self.panel_navigate_path(active, &PathBuf::from(stored), cx);
        }
    }

    /// Says a bookmark's folder no longer exists, with Remove on offer.
    fn prompt_missing_bookmark(&mut self, stored: &str) {
        let label = self
            .bookmark_custom_label(stored)
            .map_or_else(|| bookmark_label(Path::new(stored)), str::to_owned);
        let message = format!("\"{label}\" no longer exists");
        self.chrome.status_message = Some(message.clone());
        self.chrome.missing_bookmark_prompt = Some(MissingBookmarkPrompt {
            path: stored.to_string(),
            message,
        });
    }

    /// The missing bookmark on offer for removal, only while the status line
    /// still shows its message.
    pub(crate) fn live_missing_bookmark_prompt(&self) -> Option<&MissingBookmarkPrompt> {
        self.chrome
            .missing_bookmark_prompt
            .as_ref()
            .filter(|prompt| self.chrome.status_message.as_deref() == Some(prompt.message.as_str()))
    }

    /// Removes the bookmark the status line offered, with the usual Undo.
    pub(crate) fn remove_prompted_bookmark(&mut self, cx: &mut Context<Self>) {
        let Some(prompt) = self.chrome.missing_bookmark_prompt.take() else {
            return;
        };
        self.remove_bookmark_path(Path::new(&prompt.path), cx);
    }
}

/// The stored bookmark paths that are not folders on disk now. Run off the UI
/// thread: each check can wait on a slow or offline drive.
fn missing_folders(paths: &[String]) -> std::collections::HashSet<String> {
    paths
        .iter()
        .filter(|path| !Path::new(path).is_dir())
        .cloned()
        .collect()
}

/// Whether a folder can be bookmarked at all: archives and the folders inside
/// them cannot. Every way of bookmarking asks this one question.
pub(crate) fn can_bookmark(path: &Path) -> bool {
    !crate::archives::is_location(path)
}

/// Wording for adding or removing a bookmark, shared by every menu and tooltip.
pub(crate) const ADD_BOOKMARK: &str = "Add to Bookmarks";
pub(crate) const REMOVE_BOOKMARK: &str = "Remove from Bookmarks";

pub(crate) fn bookmark_toggle_label(bookmarked: bool) -> &'static str {
    if bookmarked {
        REMOVE_BOOKMARK
    } else {
        ADD_BOOKMARK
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

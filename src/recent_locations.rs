use super::*;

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

    pub(super) fn toggle_bookmark(&mut self, path: &Path) {
        let key = path.to_string_lossy().into_owned();
        if let Some(idx) = self.settings.bookmarks.iter().position(|item| item == &key) {
            self.settings.bookmarks.remove(idx);
            self.chrome.status_message = Some("Bookmark removed".to_string());
        } else {
            self.settings.bookmarks.push(key);
            self.chrome.status_message = Some("Folder added to Quick Access".to_string());
        }
        self.save_settings();
    }
}

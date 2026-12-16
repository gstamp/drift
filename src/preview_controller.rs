use super::*;

impl Drift {
    pub(super) fn cache_preview(
        &mut self,
        key: preview::PreviewKey,
        result: Result<preview::PreviewContent, preview::PreviewError>,
    ) {
        if key.image_target.is_some()
            && result.as_ref().is_ok_and(|content| content.image.is_some())
        {
            let old_images: Vec<_> = self
                .previews
                .cache_order
                .iter()
                .filter(|cached| cached.image_target.is_some())
                .cloned()
                .collect();
            for old in old_images {
                self.previews.cache.remove(&old);
                self.previews.cache_order.retain(|cached| cached != &old);
            }
        }
        self.previews.cache_order.retain(|cached| cached != &key);
        self.previews.cache_order.push_back(key.clone());
        self.previews.cache.insert(key, result);
        while self.previews.cache_order.len() > 12 {
            if let Some(oldest) = self.previews.cache_order.pop_front() {
                self.previews.cache.remove(&oldest);
            }
        }
    }

    pub(super) fn request_preview(
        &mut self,
        source: preview::PreviewSource,
        name: &str,
        image_target: Option<preview::ImageTarget>,
    ) -> Option<Result<preview::PreviewContent, preview::PreviewError>> {
        let key = preview::PreviewKey {
            source,
            image_target,
        };
        let fallback_image = image_target.and_then(|_| {
            self.previews
                .cache_order
                .iter()
                .rev()
                .filter(|cached| cached.source == key.source && cached.image_target.is_some())
                .filter_map(|cached| self.previews.cache.get(cached))
                .find(|result| matches!(result, Ok(content) if content.image.is_some()))
                .cloned()
        });
        if let Some(result) = self.previews.cache.get(&key) {
            if result.is_err() {
                if let Some(fallback) = fallback_image.as_ref() {
                    return Some(fallback.clone());
                }
            }
            return Some(result.clone());
        }
        if self.previews.worker.is_pending(&key) {
            return fallback_image;
        }
        self.previews
            .worker
            .request(key.clone(), (key, name.to_string()));
        fallback_image
    }

    pub(super) fn cache_git_diff(
        &mut self,
        root: PathBuf,
        result: Result<git_diff::ProjectDiff, git_diff::GitError>,
    ) {
        self.git.diff_cache_order.retain(|cached| cached != &root);
        self.git.diff_cache_order.push_back(root.clone());
        self.git.diff_cache.insert(root, result);
        while self.git.diff_cache_order.len() > 12 {
            if let Some(oldest) = self.git.diff_cache_order.pop_front() {
                self.git.diff_cache.remove(&oldest);
            }
        }
    }

    pub(super) fn request_git_diff(
        &mut self,
        root: &Path,
    ) -> Option<Result<git_diff::ProjectDiff, git_diff::GitError>> {
        let key = root.to_path_buf();
        if let Some(result) = self.git.diff_cache.get(&key) {
            return Some(result.clone());
        }
        if self.git.diff_worker.is_pending(&key) {
            return None;
        }
        if !self.git.diff_worker.request(key.clone(), key.clone()) {
            self.cache_git_diff(
                key.clone(),
                Err(git_diff::GitError::failed("Git diff worker stopped")),
            );
            return self.git.diff_cache.get(&key).cloned();
        }
        None
    }

    pub(super) fn invalidate_git_diff_cache(&mut self) {
        self.git.diff_cache.clear();
        self.git.diff_cache_order.clear();
        self.git.diff_worker.cancel_all();
        self.git.diff_scroll_targets.clear();
        self.git.diff_expanded_contexts.clear();
    }

    pub(super) fn invalidate_preview_cache(&mut self) {
        self.previews.cache.clear();
        self.previews.cache_order.clear();
        self.previews.worker.cancel_all();
    }

    pub(super) fn request_git_statuses(&mut self, force: bool) {
        if !self.settings.show_git_status {
            self.git.snapshots.clear();
            self.git.latest_requests.clear();
            self.git.status_pending.clear();
            self.invalidate_git_diff_cache();
            return;
        }

        let mut visible_panels = Vec::new();
        self.tree.leaf_ids(&mut visible_panels);
        let visible_panels: HashSet<_> = visible_panels.into_iter().collect();
        self.git
            .snapshots
            .retain(|panel, _| visible_panels.contains(panel));
        self.git
            .latest_requests
            .retain(|panel, _| visible_panels.contains(panel));
        self.git
            .status_pending
            .retain(|panel| visible_panels.contains(panel));
        self.git
            .diff_mode
            .retain(|panel| visible_panels.contains(panel));
        self.git
            .diff_staged
            .retain(|panel| visible_panels.contains(panel));
        self.git
            .diff_scrolls
            .retain(|panel, _| visible_panels.contains(panel));
        self.git
            .diff_scroll_targets
            .retain(|panel, _| visible_panels.contains(panel));
        self.git
            .diff_expanded_contexts
            .retain(|(panel, _, _, _)| visible_panels.contains(panel));

        let mut requests = Vec::new();
        for panel_id in visible_panels {
            let directory = self
                .panels
                .get(&panel_id)
                .and_then(|panel| panel.current_path.as_ref())
                .filter(|path| !fs::is_recycle_bin_path(path))
                .cloned();
            let Some(directory) = directory else {
                self.git.snapshots.remove(&panel_id);
                self.git.latest_requests.remove(&panel_id);
                self.git.status_pending.remove(&panel_id);
                continue;
            };
            if !force
                && self
                    .git
                    .latest_requests
                    .get(&panel_id)
                    .is_some_and(|requested| requested == &directory)
            {
                continue;
            }

            // The worker drops the result of an earlier request for this panel, so the
            // panel's directory is the only thing a result must still match.
            self.git.latest_requests.insert(panel_id, directory.clone());
            self.git.status_pending.insert(panel_id);
            // A refresh within the same project keeps the current status on
            // screen until the new one replaces it, so the folder badges do
            // not blink out while files change. A status for another project
            // would be wrong for this folder, so that one goes now.
            if self
                .git
                .snapshots
                .get(&panel_id)
                .is_some_and(|snapshot| !snapshot.contains(&directory))
            {
                self.git.snapshots.remove(&panel_id);
            }
            requests.push(git::PanelRequest {
                panel: panel_id,
                directory,
            });
        }
        for request in requests {
            let panel = request.panel;
            if !self.git.status_worker.request(panel, request) {
                self.git.status_pending.clear();
                self.chrome.status_message = Some("Git status worker stopped".to_string());
                break;
            }
        }
    }

    pub(super) fn poll_git_status_results(&mut self) -> bool {
        let results: Vec<_> = self
            .git
            .status_worker
            .drain()
            .into_iter()
            .map(|(_, result)| result)
            .collect();
        let mut changed = false;
        let mut received_current_status = false;
        for result in results {
            let current_directory = self
                .panels
                .get(&result.panel)
                .and_then(|panel| panel.current_path.as_ref());
            let is_current = self
                .git
                .latest_requests
                .get(&result.panel)
                .is_some_and(|directory| {
                    directory == &result.directory && current_directory == Some(directory)
                });
            if !is_current {
                continue;
            }
            self.git.status_pending.remove(&result.panel);
            received_current_status = true;
            if let Some(snapshot) = result.snapshot {
                self.git.snapshots.insert(result.panel, snapshot);
            } else {
                self.git.snapshots.remove(&result.panel);
            }
            changed = true;
        }
        if received_current_status {
            self.invalidate_git_diff_cache();
        }
        changed
    }
}

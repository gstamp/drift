use super::tabs::TabId;
use super::{
    deduplicate_goto_suggestions, fs, goto_cached_search_results, goto_completion_parent,
    goto_input_is_path, goto_match_rank, goto_paths_equal, goto_search_root, is_recycle_bin_input,
    natural_name_cmp, normalize_goto_input, panels, parse_search_query, search, Drift, GoToSection,
    GoToSuggestion, GoToTargetKind, PanelId, SearchQueryKey, Window,
};
use crate::content_index::{ContentIndexKey, ContentIndexOp, ContentIndexReply};
use crate::goto_index::{GoToIndexKey, GoToIndexOp, GoToIndexReply};
use crate::overlay::Overlay;
use crate::portable_devices::{self, PortableItemRef};
use crate::portable_search::{PortableSearchKey, PortableSearchOp, PortableSearchReply};
use gpui_kit::Context;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::sync::Arc;

impl Drift {
    pub(super) fn reset_search_index(&mut self) {
        self.cancel_search_query();
        self.search_state
            .content_index
            .request(ContentIndexKey::Configure, ContentIndexOp::Clear);
        if let Some(cancel) = self.search_state.portable_search_cancel.take() {
            cancel.store(true, AtomicOrdering::Relaxed);
        }
        self.search_state
            .portable_search
            .request(PortableSearchKey::Clear, PortableSearchOp::Clear);
        self.search_state
            .goto_index
            .request(GoToIndexKey::Clear, GoToIndexOp::Clear);
        self.search_state.goto_configured = None;
        // The clear dropped the index's roots, so the next configure must send them again.
        self.search_state.content_configured = None;
        self.search_state.portable_search_configured = None;
        self.search_state.portable_search_error = None;
        if self.overlays.is(Overlay::Search) {
            self.ensure_search_indexed();
        }
    }

    pub(super) fn cancel_search_query(&mut self) {
        if let Some(cancel) = self.search_state.query_cancel.as_ref() {
            cancel.store(true, AtomicOrdering::Relaxed);
        }
        self.search_state.query_generation =
            self.search_state.query_generation.wrapping_add(1).max(1);
        self.search_state.query_key = None;
        self.search_state.query_results = None;
        self.search_state.query_stale_during_indexing = false;
        self.search_state.query_stale_since = None;
    }

    pub(super) fn close_search_overlay(&mut self) {
        if self.overlays.is(Overlay::Search) {
            self.cancel_search_query();
        }
        self.close_overlay_if(Overlay::Search);
    }

    pub(super) fn current_search_query_key(&self) -> SearchQueryKey {
        let (query, extension) = parse_search_query(self.search.text());
        let root = self
            .panels
            .get(&self.active)
            .map(|panel| {
                if portable_devices::parse_location_key(&panel.current).is_some() {
                    PathBuf::from(&panel.current)
                } else {
                    panel.current_path.clone().unwrap_or_else(fs::default_root)
                }
            })
            .unwrap_or_else(fs::default_root);
        SearchQueryKey {
            root,
            query,
            extension,
            offset: self.search_offset,
        }
    }

    pub(super) fn current_search_results(&self) -> Option<&search::SearchResults> {
        let key = self.current_search_query_key();
        self.search_state
            .query_results
            .as_ref()
            .filter(|(cached_key, _)| cached_key == &key)
            .map(|(_, results)| results)
    }

    pub(super) fn start_search_query(&mut self, key: SearchQueryKey) {
        let cancel = Arc::new(AtomicBool::new(false));
        let portable_root = portable_devices::parse_location_key(&key.root.to_string_lossy());
        let sent = if portable_root.is_some() {
            self.search_state.portable_search.request(
                PortableSearchKey::Query,
                PortableSearchOp::Query {
                    generation: self.search_state.query_generation,
                    key,
                    cancel: Arc::clone(&cancel),
                },
            )
        } else {
            self.search_state.content_index.request(
                ContentIndexKey::Query,
                ContentIndexOp::Query {
                    generation: self.search_state.query_generation,
                    key,
                    cancel: Arc::clone(&cancel),
                },
            )
        };
        if !sent {
            return;
        }
        self.search_state.query_cancel = Some(cancel);
        self.search_state.query_pending = true;
        self.search_state.query_stale_during_indexing = false;
        self.search_state.query_stale_since = None;
    }

    /// Asks the content index for a progress poll. `poll` is what collects a scan's
    /// progress, so it runs every frame. One poll is kept in flight at a time, so no
    /// progress reply is lost.
    pub(super) fn request_content_index_poll(&mut self) {
        if !self
            .search_state
            .content_index
            .is_pending(&ContentIndexKey::Poll)
        {
            self.search_state
                .content_index
                .request(ContentIndexKey::Poll, ContentIndexOp::Poll);
        }
    }

    /// Applies the content index's replies. Returns true when a reply changed the
    /// search results or their staleness, so the caller redraws.
    pub(super) fn poll_content_index_replies(&mut self) -> bool {
        let now = self.clock.now();
        let mut changed = false;
        for (_, reply) in self.search_state.content_index.drain() {
            match reply {
                ContentIndexReply::Query {
                    generation,
                    key,
                    results,
                } => {
                    self.search_state.query_pending = false;
                    self.search_state.query_cancel = None;
                    if generation == self.search_state.query_generation
                        && self.search_state.query_key.as_ref() == Some(&key)
                    {
                        self.search_state.query_results = Some((key, results));
                    }
                    changed = true;
                }
                ContentIndexReply::Settled { scanning } => {
                    self.search_state.content_scanning = scanning;
                }
                ContentIndexReply::Polled {
                    changed: index_changed,
                    scanning,
                } => {
                    self.search_state.content_scanning = scanning;
                    if index_changed {
                        if scanning {
                            self.search_state.query_stale_during_indexing = true;
                            self.search_state.query_stale_since.get_or_insert(now);
                        } else {
                            self.search_state.query_generation =
                                self.search_state.query_generation.wrapping_add(1).max(1);
                            self.search_state.query_key = None;
                            self.search_state.query_results = None;
                            self.search_state.query_stale_during_indexing = false;
                            self.search_state.query_stale_since = None;
                        }
                        changed = true;
                    }
                }
            }
        }
        for (_, reply) in self.search_state.portable_search.drain() {
            match reply {
                PortableSearchReply::Configured {
                    root_key,
                    show_hidden,
                    show_system,
                    error,
                } => {
                    if !root_key.is_empty() {
                        let root = PathBuf::from(root_key);
                        if self.search_state.portable_search_configured.as_ref()
                            == Some(&(root.clone(), show_hidden, show_system))
                        {
                            self.search_state.portable_search_error =
                                error.map(|message| (root, message));
                        }
                    }
                    changed = true;
                }
                PortableSearchReply::Query {
                    generation,
                    key,
                    results,
                } => {
                    self.search_state.query_pending = false;
                    self.search_state.query_cancel = None;
                    if generation == self.search_state.query_generation
                        && self.search_state.query_key.as_ref() == Some(&key)
                    {
                        self.search_state.query_results = Some((key, results));
                    }
                    changed = true;
                }
            }
        }
        changed
    }

    fn goto_path_completions(&mut self, q: &str) -> Vec<GoToSuggestion> {
        let Some((parent, prefix)) = goto_completion_parent(q) else {
            return Vec::new();
        };
        let lower_prefix = prefix.to_lowercase();
        if let Some(mut rows) = self
            .backend
            .cached_directory(&parent, self.listing_options())
        {
            rows.sort_by(|a, b| {
                b.is_folder
                    .cmp(&a.is_folder)
                    .then_with(|| natural_name_cmp(&a.view.name, &b.view.name))
            });
            if self
                .goto_state
                .read_pending
                .as_ref()
                .is_some_and(|(pending_path, ..)| pending_path == &parent)
            {
                self.goto_state.read_generation =
                    self.goto_state.read_generation.wrapping_add(1).max(1);
                self.goto_state.read_pending = None;
            }
            return rows
                .into_iter()
                .filter(|entry| entry.view.name.to_lowercase().starts_with(&lower_prefix))
                .map(|entry| {
                    let path = parent.join(entry.view.name.to_string());
                    GoToSuggestion::path(
                        path.to_string_lossy().into_owned(),
                        entry.view.name.to_string(),
                        parent.to_string_lossy().into_owned(),
                        entry.is_folder,
                    )
                })
                .collect();
        }

        let show_hidden = self.settings.show_hidden;
        let show_system_files = self.settings.show_system_files;
        let pending_matches = self.goto_state.read_pending.as_ref().is_some_and(
            |(pending_path, _, pending_show_hidden, pending_show_system_files)| {
                pending_path == &parent
                    && *pending_show_hidden == show_hidden
                    && *pending_show_system_files == show_system_files
            },
        );
        if !pending_matches {
            self.goto_state.read_generation =
                self.goto_state.read_generation.wrapping_add(1).max(1);
            let generation = self.goto_state.read_generation;
            self.goto_state.read_pending =
                Some((parent.clone(), generation, show_hidden, show_system_files));
            self.spawn_goto_directory_read(parent, generation, show_hidden, show_system_files);
        }
        Vec::new()
    }

    fn goto_empty_suggestions(&self) -> Vec<GoToSuggestion> {
        let mut suggestions = Vec::new();
        let recent_limit = if self.settings.show_all_recents {
            50
        } else {
            10
        };
        let mut recents = self.recent_location_paths(recent_limit);
        if let Some(panel) = self.panels.get(&self.active) {
            for path in panel.history.entries.iter().rev() {
                if recents.len() >= recent_limit {
                    break;
                }
                if !recents.contains(path) {
                    recents.push(path.clone());
                }
            }
        }
        for path in recents {
            let is_folder = !self.is_recent_file(Path::new(&path));
            suggestions.push(GoToSuggestion::in_section(
                path.clone(),
                self.path_short_label(&path),
                location_detail(&path),
                is_folder,
                GoToSection::Recents,
            ));
        }

        for path in self.settings.bookmarks.iter().rev() {
            suggestions.push(GoToSuggestion::in_section(
                path.clone(),
                self.bookmark_custom_label(path)
                    .map_or_else(|| self.path_short_label(path), str::to_owned),
                location_detail(path),
                true,
                GoToSection::Bookmarks,
            ));
        }

        for entry in self.drive_entries() {
            let Some(path) = entry.path.as_ref() else {
                continue;
            };
            let path = path.to_string_lossy().into_owned();
            suggestions.push(GoToSuggestion::in_section(
                path.clone(),
                entry.view.name.to_string(),
                path,
                true,
                GoToSection::Storage,
            ));
        }

        suggestions.push(GoToSuggestion::in_section(
            "This PC".into(),
            "This PC".into(),
            String::new(),
            true,
            GoToSection::Places,
        ));
        if let Some(home) = panels::profile_home() {
            let path = home.to_string_lossy().into_owned();
            suggestions.push(GoToSuggestion::in_section(
                path.clone(),
                self.path_short_label(&path),
                path,
                true,
                GoToSection::Places,
            ));
        }
        for place in [
            "Desktop",
            "Downloads",
            "Documents",
            "Music",
            "Pictures",
            "Videos",
            "$Recycle.Bin",
            "Favorites",
        ] {
            let Some(path) = fs::resolve_place(place) else {
                continue;
            };
            let path = path.to_string_lossy().into_owned();
            let detail = if place == "$Recycle.Bin" {
                format!(
                    "{}\\$Recycle.Bin",
                    std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into())
                )
            } else {
                path.clone()
            };
            suggestions.push(GoToSuggestion::in_section(
                path,
                fs::place_label(place).into(),
                detail,
                true,
                GoToSection::Places,
            ));
        }
        deduplicate_goto_suggestions(suggestions)
    }

    fn goto_search_roots(&self) -> Vec<PathBuf> {
        // On a portable/server panel the active scope is the server folder;
        // indexing local drives as well would crowd out its matches and scan
        // unrelated disks.
        if self
            .panels
            .get(&self.active)
            .is_some_and(|panel| portable_devices::parse_location_key(&panel.current).is_some())
        {
            return Vec::new();
        }
        let active_root = self
            .panels
            .get(&self.active)
            .and_then(|panel| panel.current_path.as_deref())
            .and_then(goto_search_root);
        let mut roots = active_root.iter().cloned().collect::<Vec<_>>();
        for entry in &self.locations.drive_inventory.entries {
            let Some(path) = entry.path.as_ref() else {
                continue;
            };
            let path = path.to_path_buf();
            let letter = path
                .to_string_lossy()
                .as_bytes()
                .first()
                .copied()
                .map(|letter| (letter as char).to_ascii_uppercase());
            let is_network_drive = entry.view.name.to_string().starts_with("Network Drive")
                || letter.is_some_and(|letter| self.locations.network_drives.contains_key(&letter));
            if is_network_drive
                && !active_root.as_ref().is_some_and(|active| {
                    goto_paths_equal(&active.to_string_lossy(), &path.to_string_lossy())
                })
            {
                continue;
            }
            roots.push(path);
        }
        if roots.is_empty() {
            roots.push(fs::default_root());
        }
        roots
    }

    fn goto_portable_roots(&self) -> Vec<PortableItemRef> {
        self.panels
            .get(&self.active)
            .and_then(|panel| portable_devices::parse_location_key(&panel.current))
            .into_iter()
            .collect()
    }

    fn ensure_goto_search_indexed(&mut self) {
        let roots = self.goto_search_roots();
        let portable_roots = self.goto_portable_roots();
        if self.search_state.goto_scope_roots != roots
            || self.search_state.goto_scope_portable_roots != portable_roots
        {
            self.search_state.goto_scope_roots = roots.clone();
            self.search_state.goto_scope_portable_roots = portable_roots.clone();
            self.search_state.goto_revision = self.search_state.goto_revision.wrapping_add(1);
            self.search_state.goto_results = None;
            self.invalidate_goto_search_query();
        }
        let show_hidden = self.settings.show_hidden;
        let show_system = self.settings.show_system_files;
        let visibility = (show_hidden, show_system);
        let configured = self.search_state.goto_configured.as_ref().map(
            |(configured_roots, configured_portable_roots, hidden, system)| {
                (
                    configured_roots,
                    configured_portable_roots,
                    (*hidden, *system),
                )
            },
        );
        if configured != Some((&roots, &portable_roots, visibility)) {
            let visibility_changed =
                configured.map(|(_, _, previous)| previous) != Some(visibility);
            if visibility_changed {
                self.search_state.goto_revision = self.search_state.goto_revision.wrapping_add(1);
                self.search_state.goto_results = None;
                self.invalidate_goto_search_query();
            }
            self.search_state.goto_index.request(
                GoToIndexKey::Configure,
                GoToIndexOp::Configure {
                    roots: roots.clone(),
                    portable_roots: portable_roots.clone(),
                    show_hidden,
                    show_system,
                },
            );
            self.search_state.goto_configured =
                Some((roots, portable_roots, show_hidden, show_system));
        }
    }

    pub(super) fn invalidate_goto_search_query(&mut self) {
        self.search_state.goto_generation =
            self.search_state.goto_generation.wrapping_add(1).max(1);
        if let Some(cancel) = &self.search_state.goto_cancel {
            cancel.store(true, AtomicOrdering::Relaxed);
        }
        self.search_state.goto_results = None;
    }

    fn start_goto_search_query(&mut self, query: &str) {
        if self.search_state.goto_pending {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let sent = self.search_state.goto_index.request(
            GoToIndexKey::Query,
            GoToIndexOp::Query {
                generation: self.search_state.goto_generation,
                query: query.to_string(),
                index_revision: self.search_state.goto_revision,
                cancel: Arc::clone(&cancel),
            },
        );
        if sent {
            self.search_state.goto_cancel = Some(cancel);
            self.search_state.goto_pending = true;
        }
    }

    /// Asks the go-to index for a progress poll. `poll` is what collects a scan's
    /// progress, so it runs every frame. One poll is kept in flight at a time, so no
    /// progress reply is lost.
    pub(super) fn request_goto_index_poll(&mut self) {
        if !self.search_state.goto_index.is_pending(&GoToIndexKey::Poll) {
            self.search_state
                .goto_index
                .request(GoToIndexKey::Poll, GoToIndexOp::Poll);
        }
    }

    /// Applies the go-to index's replies. Returns true when the index changed the
    /// suggestions, so the caller redraws.
    pub(super) fn poll_goto_index_replies(&mut self) -> bool {
        let mut changed = false;
        for (_, reply) in self.search_state.goto_index.drain() {
            match reply {
                GoToIndexReply::Query {
                    generation,
                    query,
                    index_revision,
                    results,
                } => {
                    self.search_state.goto_pending = false;
                    self.search_state.goto_cancel = None;
                    if generation == self.search_state.goto_generation
                        && query == normalize_goto_input(self.goto_state.query.text())
                        && index_revision == self.search_state.goto_revision
                    {
                        self.search_state.goto_results = Some((query, index_revision, results));
                    }
                    changed = true;
                }
                GoToIndexReply::Configured { scanning } => {
                    self.search_state.goto_scanning = scanning;
                }
                GoToIndexReply::Polled {
                    changed: index_changed,
                    scanning,
                } => {
                    self.search_state.goto_scanning = scanning;
                    if index_changed {
                        self.search_state.goto_revision =
                            self.search_state.goto_revision.wrapping_add(1);
                        changed = true;
                    }
                }
            }
        }
        changed
    }

    fn goto_search_suggestions(&mut self, query: &str) -> Vec<GoToSuggestion> {
        let mut ranked = Vec::new();
        for mut suggestion in self.goto_empty_suggestions() {
            let Some(rank) = goto_match_rank(query, &suggestion.label, &suggestion.path) else {
                continue;
            };
            suggestion.section = None;
            ranked.push((rank, suggestion));
        }

        self.ensure_goto_search_indexed();
        let results_match =
            self.search_state
                .goto_results
                .as_ref()
                .is_some_and(|(cached_query, revision, _)| {
                    cached_query == query && *revision == self.search_state.goto_revision
                });
        if !results_match {
            self.start_goto_search_query(query);
        }
        if let Some(results) = goto_cached_search_results(&self.search_state.goto_results, query) {
            for row in &results.rows {
                let path = row.path.to_string_lossy().into_owned();
                if ranked
                    .iter()
                    .any(|(_, suggestion)| goto_paths_equal(&suggestion.path, &path))
                {
                    continue;
                }
                let portable_item = portable_devices::parse_location_key(&path);
                let match_path = portable_item
                    .as_ref()
                    .map(PortableItemRef::display_path)
                    .unwrap_or_else(|| path.clone());
                let Some(rank) = goto_match_rank(query, &row.name, &match_path) else {
                    continue;
                };
                let portable_detail =
                    portable_item.map(|item| item.parent().unwrap_or(item).display_path());
                let detail = portable_detail.unwrap_or_else(|| {
                    row.path
                        .parent()
                        .map(|parent| parent.to_string_lossy().into_owned())
                        .unwrap_or_default()
                });
                ranked.push((
                    rank,
                    GoToSuggestion::path(path, row.name.clone(), detail, row.is_folder),
                ));
            }
        }
        ranked.sort_by(|(left_rank, left), (right_rank, right)| {
            left_rank
                .cmp(right_rank)
                .then_with(|| left.label.len().cmp(&right.label.len()))
                .then_with(|| natural_name_cmp(&left.label, &right.label))
                .then_with(|| left.path.to_lowercase().cmp(&right.path.to_lowercase()))
        });
        ranked
            .into_iter()
            .take(60)
            .map(|(_, suggestion)| suggestion)
            .collect()
    }

    pub(super) fn goto_suggestions(&mut self) -> Vec<GoToSuggestion> {
        let query = normalize_goto_input(self.goto_state.query.text());
        if query.is_empty() {
            return self.goto_empty_suggestions();
        }
        if goto_input_is_path(&query) {
            return self.goto_path_completions(&query);
        }
        self.goto_search_suggestions(&query)
    }

    fn goto_visible_suggestions(&mut self) -> Vec<GoToSuggestion> {
        let collapsed = self.goto_state.collapsed_sections.clone();
        self.goto_suggestions()
            .into_iter()
            .filter(|suggestion| {
                suggestion
                    .section
                    .is_none_or(|section| !collapsed.contains(&section))
            })
            .collect()
    }

    pub(super) fn goto_completions(&mut self) -> Vec<String> {
        self.goto_visible_suggestions()
            .into_iter()
            .map(|suggestion| suggestion.path)
            .collect()
    }

    pub(super) fn goto_suggestions_loading(&self) -> bool {
        let q = normalize_goto_input(self.goto_state.query.text());
        if !q.is_empty() && !goto_input_is_path(&q) {
            return self.search_state.goto_pending || self.search_state.goto_scanning;
        }
        let Some((parent, _)) = goto_completion_parent(&q) else {
            return false;
        };
        self.goto_state.read_pending.as_ref().is_some_and(
            |(pending_path, _, pending_show_hidden, pending_show_system_files)| {
                pending_path == &parent
                    && *pending_show_hidden == self.settings.show_hidden
                    && *pending_show_system_files == self.settings.show_system_files
            },
        )
    }

    fn goto_confirm_target(
        &mut self,
        target: PathBuf,
        reveal_in_panel: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = fs::unc_server_path(&target).unwrap_or(target);
        let target_panel = self.active;
        let Some(source) = self.panels.get(&target_panel) else {
            return;
        };
        let source_tab = source.tabs.id(source.active_tab);
        let source_location = source.current.clone();
        self.goto_state.confirm_generation = self.goto_state.confirm_generation.wrapping_add(1);
        let generation = self.goto_state.confirm_generation;
        self.close_overlay_if(Overlay::GoTo);
        self.invalidate_goto_search_query();
        window.focus(&self.chrome.focus_handle, cx);
        let show_hidden = self.settings.show_hidden;
        let show_system_files = self.settings.show_system_files;
        cx.spawn(async move |this, cx| {
            let check_path = target.clone();
            let (result, listing) = if fs::is_recycle_bin_path(&check_path) {
                (Ok(GoToTargetKind::Folder), None)
            } else {
                cx.background_executor()
                    .spawn(async move {
                        if fs::unc_server_path(&check_path).is_some() {
                            let listing = fs::read_directory_snapshot(
                                &check_path,
                                show_hidden,
                                show_system_files,
                            );
                            return match &listing.error {
                                Some(error) => (Err(std::io::Error::other(error.clone())), None),
                                None => (Ok(GoToTargetKind::Folder), Some(listing)),
                            };
                        }
                        (
                            std::fs::metadata(check_path).map(|metadata| {
                                if metadata.is_dir() {
                                    GoToTargetKind::Folder
                                } else if metadata.is_file() {
                                    GoToTargetKind::File
                                } else {
                                    GoToTargetKind::Other
                                }
                            }),
                            None,
                        )
                    })
                    .await
            };
            let _ = this.update(cx, |this, cx| {
                if this.goto_state.confirm_generation == generation
                    && this.settings.show_hidden == show_hidden
                    && this.settings.show_system_files == show_system_files
                {
                    if let Some(listing) = listing {
                        this.backend.install_directory_read(&target, listing);
                    }
                }
                this.apply_goto_result(
                    target_panel,
                    source_tab,
                    &source_location,
                    generation,
                    &target,
                    reveal_in_panel,
                    result,
                    cx,
                );
            });
        })
        .detach();
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn apply_goto_result(
        &mut self,
        target_panel: PanelId,
        source_tab: Option<TabId>,
        source_location: &str,
        generation: u64,
        target: &Path,
        reveal_in_panel: bool,
        result: std::io::Result<GoToTargetKind>,
        cx: &mut Context<Self>,
    ) {
        if self.goto_state.confirm_generation != generation
            || self.active != target_panel
            || !self.panels.get(&target_panel).is_some_and(|panel| {
                panel.current == source_location && panel.tabs.id(panel.active_tab) == source_tab
            })
        {
            return;
        }
        if matches!(result, Ok(GoToTargetKind::Folder | GoToTargetKind::File)) {
            self.remember_network_share(target);
        }
        match result {
            Ok(GoToTargetKind::Folder | GoToTargetKind::File) if reveal_in_panel => {
                self.goto_reveal_path(target_panel, target, cx)
            }
            Ok(GoToTargetKind::Folder) => self.panel_navigate_path(target_panel, target, cx),
            Ok(GoToTargetKind::File) => self.open_path_with_default_app(target.to_path_buf(), cx),
            Ok(GoToTargetKind::Other) => {
                self.chrome.status_message =
                    Some(format!("'{}' is not a folder or file", target.display()));
            }
            Err(error) => {
                self.chrome.status_message =
                    Some(format!("Cannot open '{}': {error}", target.display()))
            }
        }
        cx.notify();
    }

    pub(super) fn goto_confirm(
        &mut self,
        reveal_in_panel: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.goto_state.selection_active {
            if let Some(suggestion) = self.goto_visible_suggestions().get(self.goto_state.sel) {
                self.goto_activate_suggestion(suggestion.clone(), reveal_in_panel, window, cx);
                return;
            }
        }
        let q = self.goto_state.query.text().trim().to_string();
        let expanded = normalize_goto_input(self.goto_state.query.text());
        if expanded.eq_ignore_ascii_case("This PC") {
            self.close_overlay_if(Overlay::GoTo);
            self.invalidate_goto_search_query();
            window.focus(&self.chrome.focus_handle, cx);
            self.panel_navigate(self.active, "This PC", cx);
            return;
        }
        if let Some(item) = portable_devices::parse_location_key(&expanded) {
            self.goto_activate_portable_item(item, true, reveal_in_panel, window, cx);
            return;
        }
        let typed = std::path::PathBuf::from(&expanded);
        let is_recycle_bin = is_recycle_bin_input(&expanded);
        let looks_like_path = is_recycle_bin
            || typed.is_absolute()
            || expanded.starts_with("\\\\")
            || expanded.as_bytes().get(1) == Some(&b':');
        if looks_like_path {
            let target = if is_recycle_bin {
                PathBuf::from(fs::RECYCLE_BIN_PATH)
            } else {
                typed.clone()
            };
            self.goto_confirm_target(target, reveal_in_panel, window, cx);
            return;
        }
        let suggestions = self.goto_visible_suggestions();
        let chosen = suggestions
            .get(self.goto_state.sel.min(suggestions.len().saturating_sub(1)))
            .cloned();
        let dest = if let Some(place) = fs::resolve_place(&expanded) {
            Some(place.to_string_lossy().into_owned())
        } else {
            chosen.as_ref().map(|suggestion| suggestion.path.clone())
        };
        if let Some(d) = dest {
            if let Some(item) = portable_devices::parse_location_key(&d) {
                let is_folder = chosen
                    .as_ref()
                    .is_some_and(|suggestion| suggestion.is_folder);
                self.goto_activate_portable_item(item, is_folder, reveal_in_panel, window, cx);
            } else {
                self.goto_confirm_target(PathBuf::from(d), reveal_in_panel, window, cx);
            }
        } else if self.goto_suggestions_loading() {
            self.chrome.status_message = Some("Folder suggestions are still loading".into());
        } else {
            self.chrome.status_message = Some(if q.is_empty() {
                "No recent locations to open".into()
            } else {
                format!("No folder matches '{q}'")
            });
        }
        cx.notify();
    }

    pub(super) fn goto_activate_suggestion(
        &mut self,
        suggestion: GoToSuggestion,
        reveal_in_panel: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if suggestion.path.eq_ignore_ascii_case("This PC") {
            self.close_overlay_if(Overlay::GoTo);
            self.invalidate_goto_search_query();
            window.focus(&self.chrome.focus_handle, cx);
            self.panel_navigate(self.active, "This PC", cx);
            return;
        }
        if let Some(item) = portable_devices::parse_location_key(&suggestion.path) {
            self.goto_activate_portable_item(
                item,
                suggestion.is_folder,
                reveal_in_panel,
                window,
                cx,
            );
            return;
        }
        self.goto_confirm_target(PathBuf::from(suggestion.path), reveal_in_panel, window, cx);
    }

    fn goto_activate_portable_item(
        &mut self,
        item: PortableItemRef,
        is_folder: bool,
        reveal_in_panel: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_overlay_if(Overlay::GoTo);
        self.invalidate_goto_search_query();
        window.focus(&self.chrome.focus_handle, cx);
        if is_folder && !reveal_in_panel {
            self.panel_navigate(self.active, &item.key(), cx);
        } else {
            self.panel_reveal_portable_item(self.active, &item, false, cx);
        }
    }

    pub(super) fn goto_complete_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let candidates = self.goto_visible_suggestions();
        let Some(mut candidate) = candidates
            .get(self.goto_state.sel.min(candidates.len().saturating_sub(1)))
            .cloned()
        else {
            return;
        };
        if candidate.is_folder
            && !candidate.path.eq_ignore_ascii_case("This PC")
            && portable_devices::parse_location_key(&candidate.path).is_none()
            && !candidate.path.ends_with(['\\', '/'])
        {
            candidate.path.push(std::path::MAIN_SEPARATOR);
        }
        self.goto_state.query.set_text(candidate.path.clone());
        self.goto_state.selection_active = !candidate.is_folder;
        self.goto_state
            .query
            .input
            .update(cx, |state, cx| state.set_value(&candidate.path, window, cx));
        self.goto_state.sel = 0;
        self.goto_state.scroll.scroll_to_item(0);
        cx.notify();
    }
}

impl Drift {
    pub(super) fn ensure_search_indexed(&mut self) {
        let show_hidden = self.settings.show_hidden;
        let show_system = self.settings.show_system_files;
        let portable = self
            .panels
            .get(&self.active)
            .filter(|panel| portable_devices::parse_location_key(&panel.current).is_some());
        if let Some(panel) = portable {
            let root = PathBuf::from(&panel.current);
            let configured = (root.clone(), show_hidden, show_system);
            if self.search_state.portable_search_configured.as_ref() == Some(&configured) {
                return;
            }
            if let Some(item) = portable_devices::parse_location_key(&panel.current) {
                if let Some(previous) = self.search_state.portable_search_cancel.take() {
                    previous.store(true, AtomicOrdering::Relaxed);
                }
                let cancel = Arc::new(AtomicBool::new(false));
                self.search_state.portable_search.request(
                    PortableSearchKey::Configure,
                    PortableSearchOp::Configure {
                        root: item,
                        show_hidden,
                        show_system,
                        cancel: Some(Arc::clone(&cancel)),
                    },
                );
                self.search_state.portable_search_cancel = Some(cancel);
                self.search_state.portable_search_error = None;
                self.search_state.portable_search_configured = Some(configured);
            }
            return;
        }
        let root = self
            .panels
            .get(&self.active)
            .and_then(|p| p.current_path.clone())
            .unwrap_or_else(fs::default_root);
        if self.search_state.content_configured.as_ref()
            == Some(&(root.clone(), show_hidden, show_system))
        {
            return;
        }
        self.search_state.content_index.request(
            ContentIndexKey::Configure,
            ContentIndexOp::Configure {
                root: root.clone(),
                show_hidden,
                show_system,
            },
        );
        self.search_state.content_configured = Some((root, show_hidden, show_system));
    }
}

/// The second line of a Go To suggestion: the path for a PC folder, or the
/// readable place for a phone or server folder rather than its internal key.
pub(super) fn location_detail(path: &str) -> String {
    crate::portable_devices::parse_location_key(path)
        .map(|item| item.display_path())
        .unwrap_or_else(|| path.to_string())
}

#[cfg(test)]
mod location_detail_tests {
    #[test]
    fn device_locations_show_their_place_not_their_key() {
        let item = crate::portable_devices::PortableItemRef::device_root("dav:abc", "drift on zoe")
            .child("files", "Files")
            .child("/Small/", "Small");
        assert_eq!(
            super::location_detail(&item.key()),
            "drift on zoe/Files/Small"
        );
        assert_eq!(super::location_detail(r"C:\Users"), r"C:\Users");
    }
}

//! Native application of a coordinator-approved continuation selection.
use super::*;

impl Drift {
    pub(super) fn resume_inline_rename(
        &mut self,
        source: Source,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let panel = self.active;
        let mut states = self.capture_listing_refresh_state();
        if let Some(state) = states.get_mut(&panel) {
            state.selected_paths = std::collections::HashSet::from([source.path.clone()]);
            state.selection_anchor_path = Some(source.path.clone());
            state.preview_path = None;
        }
        self.restore_listing_refresh_state(states);
        if let Some(panel) = self.panels.get_mut(&panel) {
            panel.column_selection_parent = source.path.parent().map(|parent| parent.to_path_buf());
            if panel.view_options.view == ViewMode::Tree
                || panel.view_options.view == ViewMode::Columns
            {
                panel
                    .selection
                    .select_only(crate::model::Location::Native(source.path.clone()));
            }
            if panel.listing.include_subfolders {
                panel.listing.pending_scope_selection = Some(crate::panels::ScopedSelection {
                    names: vec![source.path.to_string_lossy().into_owned()],
                    anchor: Some(source.path.to_string_lossy().into_owned()),
                    preview: None,
                });
            }
        }
        self.start_inline_sources(
            vec![(source.path.clone(), source.folder)],
            HashMap::from([(source.path, source.dates)]),
            window,
            cx,
        );
    }
}

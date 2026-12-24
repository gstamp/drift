//! The filter over a panel's listing: which kinds of item it shows, the file
//! filter typed into its input, and the scope of a search of subfolders.

use super::ScopedSelection;
use crate::FilterMode;
use gpui_kit::component::input::InputState;
use gpui_kit::Entity;

pub struct Listing {
    pub filter: FilterMode,
    pub show_files: bool,
    pub show_folders: bool,
    pub show_filter: bool,
    pub file_filter: Entity<InputState>,
    pub file_query: String,
    /// Type-to-filter was the last thing editing this query, rather than
    /// navigating its results; Space extends the query instead of previewing.
    pub filter_typing: bool,
    pub filter_pinned: bool,
    pub filter_reset_pending: bool,
    pub include_subfolders: bool,
    pub descendants: Option<crate::listing_scope::Scan>,
    pub pending_scope_selection: Option<ScopedSelection>,
}

impl Listing {
    /// A listing that shows everything, with an empty file filter.
    pub fn new(file_filter: Entity<InputState>) -> Self {
        Self {
            filter: FilterMode::All,
            show_files: true,
            show_folders: true,
            show_filter: false,
            file_filter,
            file_query: String::new(),
            filter_typing: false,
            filter_pinned: false,
            filter_reset_pending: false,
            include_subfolders: false,
            descendants: None,
            pending_scope_selection: None,
        }
    }
}

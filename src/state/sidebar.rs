//! Sidebar state: the width and collapse state of the Quick Access sidebar,
//! an in-progress resize, and which of its groups are hidden.

use crate::layout_chrome::SidebarResize;
use gpui_kit::component::input::InputState;
use gpui_kit::{Entity, Pixels, Point};

pub(crate) struct Sidebar {
    pub(crate) resize: Option<SidebarResize>,
    /// Window width at the last frame, for the sidebar's width limit.
    pub(crate) window_width: f32,
    pub(crate) collapsed: bool,
    /// Width actually painted this frame. It trails the settings-derived
    /// target so hiding/restoring Quick Access slides instead of jumping.
    pub(crate) display_width: f32,
    /// Group whose right-click menu is open, with the anchor point.
    pub(crate) group_menu: Option<(String, Point<Pixels>)>,
    /// Bookmark whose right-click menu is open (its stored path), with the
    /// anchor point.
    pub(crate) bookmark_menu: Option<(String, Point<Pixels>)>,
    /// Bookmark (its stored path) whose label is being edited in its row.
    pub(crate) bookmark_rename: Option<String>,
    pub(crate) bookmark_rename_input: Entity<InputState>,
    /// Index of the bookmark being dragged to reorder, for the drop indicator.
    pub(crate) bookmark_drag_from: Option<usize>,
    /// Whether the file drag in flight carries a folder, so a drop on
    /// Bookmarks could add something. Cleared when the drag ends.
    pub(crate) file_drag_has_folder: bool,
    pub(crate) hide_bookmarks: bool,
    pub(crate) hide_recents: bool,
    pub(crate) hide_storage: bool,
    pub(crate) hide_cloud_storage: bool,
    pub(crate) hide_places: bool,
}

impl Sidebar {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        bookmark_rename_input: Entity<InputState>,
        collapsed: bool,
        display_width: f32,
        hide_bookmarks: bool,
        hide_recents: bool,
        hide_storage: bool,
        hide_cloud_storage: bool,
        hide_places: bool,
    ) -> Self {
        Self {
            resize: None,
            window_width: 0.0,
            collapsed,
            display_width,
            group_menu: None,
            bookmark_menu: None,
            bookmark_rename: None,
            bookmark_rename_input,
            bookmark_drag_from: None,
            file_drag_has_folder: false,
            hide_bookmarks,
            hide_recents,
            hide_storage,
            hide_cloud_storage,
            hide_places,
        }
    }
}

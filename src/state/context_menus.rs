//! Context menu state: the open right-click menu, its selection and its scroll.

use crate::context_menu::SearchableContextMenu;
use gpui_kit::ScrollHandle;

pub(crate) struct ContextMenus {
    pub(crate) menu: Option<SearchableContextMenu>,
    pub(crate) sel: usize,
    pub(crate) scroll: ScrollHandle,
}

impl ContextMenus {
    pub(crate) fn new(scroll: ScrollHandle) -> Self {
        Self {
            menu: None,
            sel: 0,
            scroll,
        }
    }
}

//! Layout cache: the window bounds each panel painted last frame, and the
//! anchor of its folder dropdown. These are measurements of the last frame, not
//! panel state, so they are kept per `PanelId` on the window.

use crate::panels::PanelId;
use gpui_kit::{Bounds, Pixels};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

/// What one panel painted last frame. The cells are shared with the render
/// closures that write them, so reading a clone reads the latest frame.
#[derive(Clone, Default)]
pub(crate) struct PanelMeasures {
    /// Window bounds of the address field, painted each frame.
    pub(crate) address_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// Window bounds of the address field's path area.
    pub(crate) address_path_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// Window bounds of each breadcrumb segment, keyed by its folder.
    pub(crate) breadcrumb_bounds: Rc<RefCell<HashMap<String, Bounds<Pixels>>>>,
    /// Where the folder dropdown opens, as (x, y).
    pub(crate) breadcrumb_dropdown_anchor: Rc<Cell<(f32, f32)>>,
    /// Window bounds of the address field's bookmark button.
    pub(crate) bookmark_button_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
}

#[derive(Default)]
pub(crate) struct LayoutCache {
    panels: RefCell<HashMap<PanelId, PanelMeasures>>,
    /// Window bounds of the sidebar's Bookmarks header.
    pub(crate) sidebar_bookmarks_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// Window bounds of the sidebar row of the bookmark just added.
    pub(crate) sidebar_new_bookmark_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
}

impl LayoutCache {
    /// The measurements for a panel, created empty the first time it is asked for.
    pub(crate) fn measures(&self, id: PanelId) -> PanelMeasures {
        self.panels.borrow_mut().entry(id).or_default().clone()
    }

    /// Forget a panel that has closed.
    pub(crate) fn remove(&self, id: PanelId) {
        self.panels.borrow_mut().remove(&id);
    }
}

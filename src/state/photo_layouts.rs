//! Cached Photos-view layout per panel. Thumbnail completions redraw the panel
//! without changing the layout, so the cache keeps those frames from rebuilding
//! the whole timeline.

use crate::photo_layout::PhotoLayout;
use std::collections::HashMap;
use std::rc::Rc;

struct Slot {
    signature: u64,
    layout: Rc<PhotoLayout>,
}

#[derive(Default)]
pub(crate) struct PhotoLayouts {
    slots: HashMap<crate::model::PanelId, Slot>,
}

impl PhotoLayouts {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn get(
        &self,
        panel: crate::model::PanelId,
        signature: u64,
    ) -> Option<Rc<PhotoLayout>> {
        let slot = self.slots.get(&panel)?;
        (slot.signature == signature).then(|| Rc::clone(&slot.layout))
    }

    pub(crate) fn insert(
        &mut self,
        panel: crate::model::PanelId,
        signature: u64,
        layout: Rc<PhotoLayout>,
    ) {
        self.slots.insert(panel, Slot { signature, layout });
    }

    pub(crate) fn remove(&mut self, panel: crate::model::PanelId) {
        self.slots.remove(&panel);
    }
}

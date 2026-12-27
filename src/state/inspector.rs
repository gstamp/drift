//! Inspector state: the per-panel filters of the inspector, its minimap and
//! details toggles, and the image minimap's drag and bounds.

use crate::panels::PanelId;
use crate::ImageMinimapBounds;
use gpui_kit::base::text::TextViewState;
use gpui_kit::component::input::InputState;
use gpui_kit::{Entity, ScrollHandle, SharedString};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;

pub(crate) struct MarkdownPreviewState {
    pub(crate) source: SharedString,
    pub(crate) state: Entity<TextViewState>,
}

pub(crate) struct Inspector {
    pub(crate) filter_inputs: HashMap<PanelId, Entity<InputState>>,
    pub(crate) filters: HashMap<PanelId, String>,
    pub(crate) filter_paths: HashMap<PanelId, PathBuf>,
    pub(crate) filter_open: HashSet<PanelId>,
    /// Find rows that were just opened and take the keyboard once their box
    /// is on screen (a box that is not rendered yet cannot hold focus).
    pub(crate) filter_focus_pending: HashSet<PanelId>,
    pub(crate) minimap: bool,
    pub(crate) details: bool,
    pub(crate) image_scrolls: HashMap<PanelId, ScrollHandle>,
    pub(crate) image_minimap_drag: Option<PanelId>,
    pub(crate) image_minimap_bounds: Rc<RefCell<HashMap<PanelId, ImageMinimapBounds>>>,
    pub(crate) markdown_views: HashMap<PanelId, MarkdownPreviewState>,
}

impl Inspector {
    pub(crate) fn new() -> Self {
        Self {
            filter_inputs: HashMap::new(),
            filters: HashMap::new(),
            filter_paths: HashMap::new(),
            filter_open: HashSet::new(),
            filter_focus_pending: HashSet::new(),
            minimap: false,
            details: true,
            image_scrolls: HashMap::new(),
            image_minimap_drag: None,
            image_minimap_bounds: Rc::new(RefCell::new(HashMap::new())),
            markdown_views: HashMap::new(),
        }
    }
}

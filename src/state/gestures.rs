//! Gesture state: the drags, sweeps and rectangle selection in progress, the
//! last pointer position, the drag cue and its sources, spring-open folders,
//! and the right-button drag and its drop menu.

use crate::drag_cue::DragCue;
use crate::panels::PanelId;
use crate::portable_devices::PortableItemRef;
use crate::right_drag::{DropMenu, RightDrag};
use crate::spring_folders::SpringTarget;
use crate::{
    ColumnResizeDrag, PanelSelectionBounds, RectangleSelection, SelectionSweep, SplitDrag,
    TreeSelectionSweep,
};
use gpui_kit::{Pixels, Point};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

pub(crate) struct Gestures {
    pub(crate) split_drag: Option<SplitDrag>,
    pub(crate) column_resize_drag: Option<ColumnResizeDrag>,
    pub(crate) selection_sweep: Option<SelectionSweep>,
    pub(crate) tree_selection_sweep: Option<TreeSelectionSweep>,
    pub(crate) rectangle_selection: Option<RectangleSelection>,
    pub(crate) selection_row_pressed: Option<PanelId>,
    pub(crate) selection_bounds: PanelSelectionBounds,
    pub(crate) pointer_position: Point<Pixels>,
    pub(crate) drag_cue: Option<DragCue>,
    pub(crate) drag_sources: Vec<PathBuf>,
    pub(crate) drag_portable_sources: Vec<PortableItemRef>,
    pub(crate) spring: Option<SpringTarget>,
    pub(crate) right_drag: Option<RightDrag>,
    pub(crate) drop_menu: Option<DropMenu>,
}

impl Gestures {
    pub(crate) fn new() -> Self {
        Self {
            split_drag: None,
            column_resize_drag: None,
            selection_sweep: None,
            tree_selection_sweep: None,
            rectangle_selection: None,
            selection_row_pressed: None,
            selection_bounds: Rc::new(RefCell::new(HashMap::new())),
            pointer_position: Point::default(),
            drag_cue: None,
            drag_sources: Vec::new(),
            drag_portable_sources: Vec::new(),
            spring: None,
            right_drag: None,
            drop_menu: None,
        }
    }
}

//! Session state: the saved layouts that the save and load dialogs edit, the
//! active layout, closed tabs awaiting restore, and the startup recovery targets.

use crate::layout_save::LayoutSaveState;
use crate::panels::PanelId;
use crate::tab_ui::PendingTabRestore;
use crate::{config, ListingRefreshState};
use gpui_kit::component::input::InputState;
use gpui_kit::{Entity, ScrollHandle};
use std::collections::HashMap;
use std::path::PathBuf;

pub(crate) struct Session {
    pub(crate) layout_save: LayoutSaveState,
    pub(crate) layout_save_input: Entity<InputState>,
    pub(crate) layout_load_input: Entity<InputState>,
    pub(crate) layout_save_scroll: ScrollHandle,
    pub(crate) active_saved_layout: Option<String>,
    pub(crate) persist_session_layout: bool,
    pub(crate) closed_tabs: Vec<config::ClosedTab>,
    pub(crate) pending_tab_restores: HashMap<PanelId, PendingTabRestore>,
    pub(crate) pending_listing_refresh_states: HashMap<PanelId, ListingRefreshState>,
    pub(crate) startup_recovery_targets: HashMap<PanelId, PathBuf>,
}

impl Session {
    pub(crate) fn new(
        active_saved_layout: Option<String>,
        closed_tabs: Vec<config::ClosedTab>,
        layout_save_input: Entity<InputState>,
        layout_load_input: Entity<InputState>,
    ) -> Self {
        Self {
            layout_save: LayoutSaveState::default(),
            layout_save_input,
            layout_load_input,
            layout_save_scroll: ScrollHandle::new(),
            active_saved_layout,
            persist_session_layout: true,
            closed_tabs,
            pending_tab_restores: HashMap::new(),
            pending_listing_refresh_states: HashMap::new(),
            startup_recovery_targets: HashMap::new(),
        }
    }
}

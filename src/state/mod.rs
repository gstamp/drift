//! Sub-states of `Drift`. Each one groups a cluster of fields that the window
//! reads and writes together (architecture.md section 6, P2.1).

pub(crate) mod bookmark_motion;
pub(crate) mod chrome;
pub(crate) mod context_menus;
pub(crate) mod gestures;
pub(crate) mod git;
pub(crate) mod goto;
pub(crate) mod inspector;
pub(crate) mod keys;
pub(crate) mod layout_cache;
pub(crate) mod locations;
pub(crate) mod operations_hub;
pub(crate) mod photo_dimensions;
pub(crate) mod photo_layouts;
pub(crate) mod pickers;
pub(crate) mod previews;
pub(crate) mod rename;
pub(crate) mod search;
pub(crate) mod servers;
pub(crate) mod session;
pub(crate) mod settings_ui;
pub(crate) mod shell_assets;
pub(crate) mod sidebar;
pub(crate) mod thumbnails;
pub(crate) mod watch;

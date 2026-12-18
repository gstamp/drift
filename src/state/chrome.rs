//! Window chrome state: the native window handle and the title last set on it,
//! the tooltip layer, the root focus handle, the status line, and the taskbar
//! progress.

use crate::taskbar_progress::TaskbarProgress;
use crate::tooltip::TooltipLayer;
use gpui_kit::{Entity, FocusHandle};

pub(crate) struct Chrome {
    pub(crate) window_handle: usize,
    pub(crate) last_window_title: String,
    pub(crate) tooltip_layer: Entity<TooltipLayer>,
    pub(crate) focus_handle: FocusHandle,
    pub(crate) status_message: Option<String>,
    pub(crate) taskbar: TaskbarProgress,
    /// The Drift Setup dialog's state while it is open.
    pub(crate) setup: Option<crate::setup::SetupDraft>,
    /// True while Drift Setup applies changes in the background, so a second
    /// Apply cannot start another run.
    pub(crate) setup_running: bool,
    /// The bookmark add or remove animation in flight, if any.
    pub(crate) bookmark_motion: Option<super::bookmark_motion::BookmarkMotion>,
    /// How many bookmark toggles have been recorded, identifying each animation.
    pub(crate) bookmark_toggles: u64,
    /// The last bookmark removal, while Undo is on offer.
    pub(crate) bookmark_undo: Option<BookmarkUndo>,
}

/// A removed bookmark that can be put back. It lasts until the status message
/// changes, or until a single one-shot timer clears both after `LIFETIME`.
pub(crate) struct BookmarkUndo {
    pub(crate) path: String,
    /// The custom label it had, restored with it.
    pub(crate) custom_label: Option<String>,
    /// Where the bookmark sat, so Undo restores the same order.
    pub(crate) index: usize,
    pub(crate) label: String,
    /// The status message this Undo belongs to; once the status shows anything
    /// else the offer is stale.
    pub(crate) message: String,
    /// Dropping the undo cancels its timer.
    pub(crate) _expiry: gpui_kit::Task<()>,
}

impl BookmarkUndo {
    pub(crate) const LIFETIME: std::time::Duration = std::time::Duration::from_secs(8);
}

impl Chrome {
    pub(crate) fn new(
        tooltip_layer: Entity<TooltipLayer>,
        focus_handle: FocusHandle,
        status_message: Option<String>,
    ) -> Self {
        Self {
            window_handle: 0,
            last_window_title: String::new(),
            tooltip_layer,
            focus_handle,
            status_message,
            taskbar: TaskbarProgress::default(),
            setup: None,
            setup_running: false,
            bookmark_motion: None,
            bookmark_toggles: 0,
            bookmark_undo: None,
        }
    }
}

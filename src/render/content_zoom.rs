//! What the footer's content zoom stepper shows for one panel, decided without
//! the window. The stepper element reads this model; the window only supplies
//! the zoom percentage and the shortcut labels.

use super::panel_content::{CONTENT_ZOOM_MAX, CONTENT_ZOOM_MIN};
use crate::panels::PanelId;

/// A tooltip label and the keys that trigger the same command.
pub(crate) type TipKeys = (String, Vec<String>);

pub(crate) struct ZoomStepperModel {
    pub(crate) id: PanelId,
    pub(crate) percent: i32,
    /// Zoom In with its Ctrl-wheel gesture listed first.
    pub(crate) zoom_in_tip: TipKeys,
    /// Zoom Out with its Ctrl-wheel gesture listed first.
    pub(crate) zoom_out_tip: TipKeys,
}

impl ZoomStepperModel {
    pub(crate) fn new(id: PanelId, percent: i32, zoom_in: TipKeys, zoom_out: TipKeys) -> Self {
        Self {
            id,
            percent,
            zoom_in_tip: with_wheel(zoom_in, "ctrl-MouseWheelUp"),
            zoom_out_tip: with_wheel(zoom_out, "ctrl-MouseWheelDown"),
        }
    }

    pub(crate) fn can_zoom_in(&self) -> bool {
        self.percent < CONTENT_ZOOM_MAX
    }

    pub(crate) fn can_zoom_out(&self) -> bool {
        self.percent > CONTENT_ZOOM_MIN
    }

    /// The value differs from the 100% default, so the stepper is accented.
    pub(crate) fn is_changed(&self) -> bool {
        self.percent != 100
    }
}

fn with_wheel((label, mut keys): TipKeys, wheel: &str) -> TipKeys {
    keys.insert(0, wheel.to_string());
    (label, keys)
}

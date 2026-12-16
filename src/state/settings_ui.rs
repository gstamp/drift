//! Settings UI state: the options panel's advanced section, its choice
//! controls and font list, and the spacing slider. The persisted `Settings`
//! value stays on `Drift`; this struct holds only what the panel needs to draw.

use crate::option_controls::ChoiceControl;
use gpui_kit::component::slider::SliderState;
use gpui_kit::Entity;
use std::collections::HashMap;

pub(crate) struct SettingsUi {
    pub(crate) advanced_open: bool,
    pub(crate) selects: HashMap<&'static str, ChoiceControl>,
    pub(crate) font_names: Option<Vec<String>>,
    pub(crate) spacing_slider: Entity<SliderState>,
    pub(crate) spacing_setting_value: f32,
}

impl SettingsUi {
    pub(crate) fn new(spacing_slider: Entity<SliderState>, spacing_setting_value: f32) -> Self {
        Self {
            advanced_open: false,
            selects: HashMap::new(),
            font_names: None,
            spacing_slider,
            spacing_setting_value,
        }
    }
}

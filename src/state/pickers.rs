//! Picker state: the palette and the tab switcher, each with its filter input,
//! selection and scroll, and the quick commands list's selection, scroll and
//! anchor.

use crate::text_field::TextField;
use gpui_kit::component::input::InputState;
use gpui_kit::{Entity, ScrollHandle};

pub(crate) struct Pickers {
    pub(crate) palette: TextField,
    pub(crate) palette_sel: usize,
    pub(crate) palette_scroll: ScrollHandle,
    pub(crate) tab_switcher: TextField,
    pub(crate) tab_switcher_sel: usize,
    pub(crate) tab_switcher_scroll: ScrollHandle,
    pub(crate) quick_commands_sel: usize,
    pub(crate) quick_commands_scroll: ScrollHandle,
    pub(crate) quick_commands_anchor: Option<(f32, f32)>,
}

impl Pickers {
    pub(crate) fn new(
        palette_input: Entity<InputState>,
        tab_switcher_input: Entity<InputState>,
        palette_scroll: ScrollHandle,
        tab_switcher_scroll: ScrollHandle,
        quick_commands_scroll: ScrollHandle,
    ) -> Self {
        Self {
            palette: TextField::new(palette_input),
            palette_sel: 0,
            palette_scroll,
            tab_switcher: TextField::new(tab_switcher_input),
            tab_switcher_sel: 0,
            tab_switcher_scroll,
            quick_commands_sel: 0,
            quick_commands_scroll,
            quick_commands_anchor: None,
        }
    }
}

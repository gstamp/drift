//! Title-bar pointer contract: blank caption space must leave mouse presses
//! unconsumed so Windows can run its native move loop. Only controls consume
//! presses. Never put a consuming listener on a container around both kinds.
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

pub(crate) trait TitlebarControl: InteractiveElement + Sized {
    fn titlebar_control(self) -> Self {
        self.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
    }
}
impl<E: InteractiveElement> TitlebarControl for E {}

pub(crate) fn drag_region(id: impl Into<ElementId>) -> Stateful<Div> {
    div()
        .id(id)
        .flex_1()
        .flex_shrink_0()
        .min_w(px(12.0))
        .h_full()
        .window_control_area(WindowControlArea::Drag)
        // Windows moves native caption regions after event dispatch. Other
        // backends implement start_window_move and own the move request here.
        .when(!cfg!(target_os = "windows"), |el| {
            el.on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move())
        })
}

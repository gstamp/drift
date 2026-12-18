use super::*;

impl Drift {
    pub(super) fn clear_confirmation(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let category = self.confirm_clear?;
        let title = match category {
            "bookmarks" => "Clear all bookmarks?",
            "recents" => "Clear all recent locations?",
            _ => "Clear all saved folder views?",
        };
        Some(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgb(0x000000).alpha(0.38))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .w(px(360.0))
                        .p_4()
                        .rounded_lg()
                        .bg(bg_main(self.palette))
                        .border_1()
                        .border_color(border_c(self.palette))
                        .shadow_lg()
                        .child(
                            div()
                                .text_base()
                                .text_color(text_main(self.palette))
                                .child(title),
                        )
                        .child(
                            div()
                                .mt_2()
                                .text_sm()
                                .text_color(text_dim(self.palette))
                                .child(
                                    "This only removes the selected saved navigation or view data.",
                                ),
                        )
                        .child(
                            div()
                                .mt_4()
                                .flex()
                                .flex_row()
                                .justify_end()
                                .gap_2()
                                .child(
                                    div()
                                        .id("clear-cancel")
                                        .px_3()
                                        .py_2()
                                        .rounded_md()
                                        .cursor_pointer()
                                        .hover(|s| s.bg(bg_hover(self.palette)))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.confirm_clear = None;
                                            window.focus(&this.chrome.focus_handle, cx);
                                            cx.notify();
                                        }))
                                        .child("Cancel"),
                                )
                                .child(
                                    div()
                                        .id("clear-confirm")
                                        .px_3()
                                        .py_2()
                                        .rounded_md()
                                        .bg(accent(self.palette))
                                        .text_color(rgb(0xffffff))
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.apply_clear(category, cx);
                                            window.focus(&this.chrome.focus_handle, cx);
                                        }))
                                        .child("Clear"),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }
}

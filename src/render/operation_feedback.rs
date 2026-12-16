use super::*;

impl Drift {
    pub(super) fn operation_result_popup(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let presence = motion::popup_motion(
            "operation-result",
            self.overlays.is(Overlay::OperationDetails),
            window,
            cx,
        );
        if !presence.should_render {
            return None;
        }
        let details = self.operations_hub.details.as_ref()?;
        // Retries queue behind running work, so the button stays available.
        let can_retry = details.retry.is_some();
        let shown = details.lines.len().min(200);
        let rows = details
            .lines
            .iter()
            .take(shown)
            .map(|line| {
                div()
                    .py_1()
                    .text_sm()
                    .text_color(text_dim(self.palette))
                    .child(line.clone())
                    .into_any_element()
            })
            .collect::<Vec<_>>();
        let width = (f32::from(window.bounds().size.width) - 48.0).clamp(280.0, 760.0);
        let height = (f32::from(window.bounds().size.height) - 180.0).clamp(100.0, 500.0);
        // The scroll wrapper needs a definite viewport height; its contents
        // cannot provide an intrinsic height through an overflow container.
        let list_height = (shown as f32 * self.settings.rem_size_px() * 3.0).min(height);
        let surface = overlay::popup_surface("operation-result")
            .test_support()
            .relative()
            .w(px(width))
            .min_w(px(0.0))
            .p_4()
            .rounded_lg()
            .bg(bg_main(self.palette))
            .border_1()
            .border_color(border_c(self.palette))
            .shadow_lg()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .text_base()
                    .text_color(text_main(self.palette))
                    .child("File operation results"),
            )
            .child(div().text_sm().child(details.summary.clone()))
            .child(
                div()
                    .id("operation-result-lines")
                    .test_support()
                    .h(px(list_height))
                    .flex_shrink_0()
                    .child(
                        div()
                            .size_full()
                            .flex()
                            .flex_col()
                            .children(rows)
                            .drift_overflow_y_scrollbar(self.settings.reverse_scroll_direction)
                            .id("operation-result-scroll"),
                    ),
            )
            .when(details.lines.len() > shown, |element| {
                element.child(
                    div()
                        .text_xs()
                        .text_color(text_dim(self.palette))
                        .child(format!(
                            "{} more lines. Copy report includes every result.",
                            details.lines.len() - shown
                        )),
                )
            })
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        motion::animated_hover(
                            div().id("operation-copy-report").test_support(),
                            "operation-copy-report",
                            motion::transparent(),
                            bg_hover(self.palette),
                            window,
                            cx,
                        )
                        .px_3()
                        .py_1()
                        .rounded_md()
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(details) = &this.operations_hub.details {
                                cx.write_to_clipboard(ClipboardItem::new_string(details.text()));
                            }
                        }))
                        .child("Copy report"),
                    )
                    .when(can_retry, |element| {
                        element.child(
                            motion::animated_hover(
                                div().id("operation-retry").test_support(),
                                "operation-retry",
                                motion::transparent(),
                                bg_hover(self.palette),
                                window,
                                cx,
                            )
                            .px_3()
                            .py_1()
                            .rounded_md()
                            .text_color(accent(self.palette))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.retry_file_operation(cx);
                                window.focus(&this.chrome.focus_handle, cx);
                            }))
                            .child("Retry remaining"),
                        )
                    })
                    .child(
                        motion::animated_hover(
                            div().id("operation-result-close").test_support(),
                            "operation-result-close",
                            motion::transparent(),
                            bg_hover(self.palette),
                            window,
                            cx,
                        )
                        .px_3()
                        .py_1()
                        .rounded_md()
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.close_overlay_if(Overlay::OperationDetails);
                            window.focus(&this.chrome.focus_handle, cx);
                            cx.notify();
                        }))
                        .child("Close"),
                    ),
            )
            .opacity(presence.opacity)
            .top(px(presence.offset));

        // Only the live dialog is interactive. During its exit fade the
        // backdrop is visual only, so dismissing never blocks the next click.
        let backdrop = if self.overlays.is(Overlay::OperationDetails) {
            overlay::dismiss_layer("operation-result-dismiss")
                .test_support()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgb(0x000000).alpha(0.38))
                .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|this, _, window, cx| {
                    this.close_overlay_if(Overlay::OperationDetails);
                    window.focus(&this.chrome.focus_handle, cx);
                    cx.notify();
                }))
                .child(surface)
                .into_any_element()
        } else {
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgb(0x000000).alpha(0.38))
                .child(surface)
                .into_any_element()
        };
        Some(backdrop)
    }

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

//! The confirmation before a permanent delete: what will go, how much, and a
//! plain warning, in Drift's own dialog instead of a Windows message box.
use super::*;

impl Drift {
    pub(super) fn delete_confirm_popup(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let open = self.overlays.is(Overlay::DeleteConfirm);
        let presence = motion::popup_motion("delete-confirm", open, window, cx);
        if !presence.should_render {
            return None;
        }
        let view = &self.operations_hub.confirm.as_ref()?.view;
        let palette = self.palette;
        let width = (f32::from(window.bounds().size.width) - 48.0).clamp(280.0, 460.0);

        let heading = div()
            .flex()
            .flex_row()
            .items_start()
            .gap_3()
            .child(
                div()
                    .flex_shrink_0()
                    .size(px(36.0))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(danger().alpha(0.12))
                    .text_color(danger())
                    .child(Icon::new(IconName::Trash)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .child(
                        div()
                            .id("delete-confirm-title")
                            .test_support()
                            .text_base()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(text_main(palette))
                            .child(view.title.clone()),
                    )
                    .when_some(view.location.clone(), |element, location| {
                        element.child(
                            div()
                                .text_xs()
                                .text_color(text_dim(palette))
                                .truncate()
                                .child(location),
                        )
                    }),
            );

        let figures = (!view.figures.is_empty()).then(|| {
            div().flex().flex_row().gap_2().children(
                view.figures
                    .iter()
                    .enumerate()
                    .map(|(index, figure)| {
                        div()
                            .id(("delete-confirm-figure", index))
                            .test_support()
                            .flex_1()
                            .min_w(px(0.0))
                            .px_3()
                            .py_2()
                            .rounded_md()
                            .bg(bg_hover(palette))
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_lg()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(text_main(palette))
                                    .truncate()
                                    .child(figure.value.clone()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(text_dim(palette))
                                    .child(figure.label),
                            )
                    })
                    .collect::<Vec<_>>(),
            )
        });

        let warning = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .rounded_md()
            .bg(danger().alpha(0.08))
            .text_sm()
            .text_color(danger())
            .child(Icon::new(IconName::TriangleAlert).small())
            .child(div().flex_1().child(view.warning.clone()));

        let key_hint = |key: &'static str, color: Hsla| {
            div()
                .px_1()
                .rounded_sm()
                .border_1()
                .border_color(color.opacity(0.4))
                .text_xs()
                .text_color(color.opacity(0.8))
                .child(key)
        };
        let cancel = motion::animated_hover(
            div().id("delete-confirm-cancel").test_support(),
            "delete-confirm-cancel",
            motion::transparent(),
            bg_hover(palette),
            window,
            cx,
        )
        .px_3()
        .py_1()
        .rounded_md()
        .cursor_pointer()
        .flex()
        .flex_row()
        .items_center()
        .gap_2()
        .text_sm()
        .text_color(text_main(palette))
        .on_click(cx.listener(|this, _, window, cx| this.cancel_delete_confirm(window, cx)))
        .child("Cancel")
        .child(key_hint("Esc", text_dim(palette).into()));
        let confirm = div()
            .id("delete-confirm-accept")
            .test_support()
            .px_3()
            .py_1()
            .rounded_md()
            .cursor_pointer()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .text_sm()
            .bg(danger())
            .text_color(rgb(0xffffff))
            .hover(|style| style.opacity(0.88))
            .on_click(cx.listener(|this, _, window, cx| this.accept_delete_confirm(window, cx)))
            .child(view.confirm_label)
            .child(key_hint("Enter", rgb(0xffffff).into()));

        let surface = overlay::popup_surface("delete-confirm")
            .test_support()
            .relative()
            .w(px(width))
            .min_w(px(0.0))
            .p_4()
            .rounded_lg()
            .bg(bg_main(palette))
            .border_1()
            .border_color(border_c(palette))
            .shadow_lg()
            .flex()
            .flex_col()
            .gap_3()
            .child(heading)
            .when_some(figures, |element, figures| element.child(figures))
            .child(warning)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap_2()
                    .child(cancel)
                    .child(confirm),
            )
            .opacity(presence.opacity)
            .top(px(presence.offset));

        // Only the live dialog takes input; during the exit fade the backdrop
        // is visual only, so it never swallows the next click.
        let backdrop = if open {
            overlay::dismiss_layer("delete-confirm-dismiss")
                .test_support()
                .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|this, _, window, cx| this.cancel_delete_confirm(window, cx)))
        } else {
            div()
                .id("delete-confirm-fading")
                .test_support()
                .absolute()
                .inset_0()
        };
        Some(
            backdrop
                .flex()
                .items_center()
                .justify_center()
                .bg(rgb(0x000000).alpha(0.38 * presence.opacity))
                .child(surface)
                .into_any_element(),
        )
    }
}

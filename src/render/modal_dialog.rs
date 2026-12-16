//! A centred modal dialog over the workspace: a dimmed backdrop, a card with
//! a title bar, a body and a button footer. Options, the name prompt, batch
//! rename and search all use it, so prompts never dock at the bottom.
//! Callers add `.test_support()`, which changes the element type in tests.
use super::*;

/// The dimmed layer behind a dialog. Clicking it runs `on_dismiss`.
pub(super) fn backdrop(
    id: &'static str,
    on_dismiss: impl Fn(&mut Drift, &mut Window, &mut Context<Drift>) + 'static,
    cx: &mut Context<Drift>,
) -> Stateful<Div> {
    overlay::dismiss_layer(id)
        .flex()
        .items_center()
        .justify_center()
        .bg(rgb(0x000000).alpha(0.16))
        .on_click(cx.listener(move |this, _, window, cx| {
            cx.stop_propagation();
            on_dismiss(this, window, cx);
        }))
}

/// The dialog card. Pointer input inside it never reaches the backdrop.
pub(super) fn card(
    id: &'static str,
    width: f32,
    cx: &mut Context<Drift>,
    palette: config::Resolved,
) -> Stateful<Div> {
    overlay::popup_surface(id)
        .w(px(width))
        .max_w(relative(0.92))
        .max_h(relative(0.9))
        .flex()
        .flex_col()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|_, _, _, cx| cx.stop_propagation()),
        )
        .on_click(cx.listener(|_, _, _, cx| cx.stop_propagation()))
        .rounded_lg()
        .bg(bg_main(palette))
        .border_1()
        .border_color(border_c(palette))
        .shadow_lg()
}

/// Title (and optional one-line description) at the top of a dialog.
pub(super) fn header(
    title: impl Into<SharedString>,
    description: Option<&str>,
    palette: config::Resolved,
) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .px_4()
        .pt_3()
        .pb_2()
        .child(
            div()
                .text_base()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(text_main(palette))
                .child(title.into()),
        )
        .when_some(description, |element, description| {
            element.child(
                div()
                    .text_xs()
                    .text_color(text_dim(palette))
                    .child(description.to_string()),
            )
        })
}

/// Right-aligned buttons along the bottom of a dialog.
pub(super) fn footer(palette: config::Resolved) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_end()
        .gap_2()
        .px_4()
        .py_3()
        .border_t_1()
        .border_color(border_c(palette))
}

/// A dialog button. The primary one uses Drift's accent colour; a disabled
/// button ignores clicks.
pub(super) fn button(
    id: &'static str,
    label: impl Into<SharedString>,
    primary: bool,
    enabled: bool,
    on_click: impl Fn(&mut Drift, &mut Window, &mut Context<Drift>) + 'static,
    cx: &mut Context<Drift>,
    palette: config::Resolved,
) -> Stateful<Div> {
    div()
        .id(id)
        .px_3()
        .py_1()
        .rounded_md()
        .text_sm()
        .border_1()
        .map(|element| {
            if primary {
                element
                    .bg(accent(palette))
                    .border_color(accent(palette))
                    .text_color(rgb(0xffffff))
            } else {
                element
                    .bg(bg_main(palette))
                    .border_color(border_c(palette))
                    .text_color(text_main(palette))
            }
        })
        .map(|element| {
            if enabled {
                element
                    .cursor_pointer()
                    .hover(move |style| {
                        if primary {
                            style.opacity(0.9)
                        } else {
                            style.bg(bg_hover(palette))
                        }
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        on_click(this, window, cx);
                    }))
            } else {
                element.opacity(0.5)
            }
        })
        .child(label.into())
}

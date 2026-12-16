use super::*;
use crate::layout_save::{LayoutConfirm, LayoutPopupMode, LayoutSaveItem};

const LAYOUT_SAVE_WIDTH: f32 = 460.0;
const LAYOUT_SAVE_ROW_HEIGHT: f32 = 32.0;
const LAYOUT_SAVE_MAX_LIST: f32 = 320.0;

impl Drift {
    pub(super) fn layout_save_popup(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let presence = motion::popup_motion(
            "layout-save",
            self.overlays.is(Overlay::LayoutSave),
            window,
            cx,
        );
        if !presence.should_render {
            return None;
        }
        let window_width = f32::from(window.bounds().size.width);
        let width = (window_width - 16.0).clamp(1.0, LAYOUT_SAVE_WIDTH);
        let left = ((window_width - width) / 2.0).max(0.0);
        let top = f32::from(TITLE_BAR_HEIGHT) + 46.0;
        let content = self.layout_save_content(cx);
        Some(
            div()
                .absolute()
                .inset_0()
                .when(self.overlays.is(Overlay::LayoutSave), |element| {
                    element.child(
                        overlay::dismiss_layer("layout-save-dismiss")
                            .test_support()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, window, cx| {
                                    this.close_layout_save(window, cx);
                                }),
                            )
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(|this, _, window, cx| {
                                    this.close_layout_save(window, cx);
                                }),
                            ),
                    )
                })
                .child(
                    overlay::popup_surface("layout-save-popup")
                        .test_support()
                        .absolute()
                        .left(px(left))
                        .w(px(width))
                        .top(px(top + presence.offset))
                        .opacity(presence.opacity)
                        .rounded_lg()
                        .bg(bg_main(self.palette))
                        .border_1()
                        .border_color(border_c(self.palette))
                        .shadow_lg()
                        .child(content),
                )
                .into_any_element(),
        )
    }

    fn layout_save_content(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let view = self.layout_save_view();
        let loading = self.session.layout_save.mode == LayoutPopupMode::Load;
        let confirm = self.session.layout_save.confirm.clone();
        let active_layout = self.session.active_saved_layout.clone();
        let mut rows: Vec<AnyElement> = Vec::with_capacity(view.items.len());
        for (position, item) in view.items.iter().enumerate() {
            let on = view.highlighted == Some(position) && confirm.is_none();
            let row = div()
                .id(SharedString::from(format!("layout-save-row-{position}")))
                .h(px(LAYOUT_SAVE_ROW_HEIGHT))
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .px_2()
                .mx_1()
                .rounded_md()
                .text_sm()
                .cursor_pointer()
                .bg(if on {
                    accent(self.palette)
                } else {
                    bg_main(self.palette)
                })
                .text_color(if on {
                    rgb(0xffffff)
                } else {
                    text_main(self.palette)
                })
                .when(!on, |element| {
                    element.hover(|style| style.bg(bg_hover(self.palette)))
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.layout_save_activate(position, window, cx);
                }));
            let hint_color = if on {
                rgb(0xe6f3fb)
            } else {
                text_faint(self.palette)
            };
            let row = match item {
                LayoutSaveItem::Create(name) => row
                    .child(Icon::new(IconName::Plus).small().text_color(if on {
                        rgb(0xffffff)
                    } else {
                        text_dim(self.palette)
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .truncate()
                            .child(format!("Save new layout \u{201c}{name}\u{201d}")),
                    ),
                LayoutSaveItem::Existing(index) => {
                    let name = self
                        .settings
                        .saved_layouts
                        .get(*index)
                        .map(|layout| layout.name.clone())
                        .unwrap_or_default();
                    let is_active = active_layout
                        .as_deref()
                        .is_some_and(|active| active.eq_ignore_ascii_case(&name));
                    let delete_name = name.clone();
                    row.child(Icon::new(IconName::LayoutGrid).small().text_color(if on {
                        rgb(0xffffff)
                    } else {
                        text_dim(self.palette)
                    }))
                    .child(div().flex_1().min_w(px(0.0)).truncate().child(name))
                    .when(is_active, |element| {
                        element.child(div().text_xs().text_color(hint_color).child("Current"))
                    })
                    .when(on, |element| {
                        element.child(div().text_xs().text_color(hint_color).child(if loading {
                            "Load"
                        } else {
                            "Update"
                        }))
                    })
                    .child(
                        div()
                            .id(SharedString::from(format!("layout-save-delete-{position}")))
                            .test_support()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(22.0))
                            .rounded_md()
                            .cursor_pointer()
                            .text_color(hint_color)
                            .hover(|style| {
                                style.bg(bg_hover(self.palette)).text_color(rgb(0xc65353))
                            })
                            .tooltip(|window, cx| Tooltip::new("Delete layout").build(window, cx))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.layout_save_request_delete(delete_name.clone(), cx);
                            }))
                            .child(Icon::new(IconName::Trash).small()),
                    )
                }
            };
            rows.push(row.into_any_element());
        }
        let list_height = (rows.len() as f32 * LAYOUT_SAVE_ROW_HEIGHT).min(LAYOUT_SAVE_MAX_LIST);
        let has_layouts = !self.settings.saved_layouts.is_empty();
        let no_rows = rows.is_empty();
        let footer = match confirm {
            Some(confirm) => self.layout_save_confirm_bar(confirm, cx),
            None => div()
                .px_3()
                .py(px(6.0))
                .border_t_1()
                .border_color(border_c(self.palette))
                .text_xs()
                .text_color(text_faint(self.palette))
                .child(if loading {
                    "\u{2191}\u{2193} to navigate \u{b7} Enter to load \u{b7} Esc to dismiss"
                } else {
                    "\u{2191}\u{2193} to navigate \u{b7} Enter to save \u{b7} Esc to dismiss"
                })
                .into_any_element(),
        };
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .px_3()
                    .pt_2()
                    .text_xs()
                    .text_color(text_dim(self.palette))
                    .child(if loading {
                        "Load layout"
                    } else {
                        "Save layout"
                    }),
            )
            .child(
                div().px_1().pt_1().pb_1().child(
                    Input::new(self.layout_popup_input())
                        .small()
                        .appearance(false)
                        .bordered(false)
                        .prefix(
                            Icon::new(IconName::LayoutGrid).text_color(text_faint(self.palette)),
                        ),
                ),
            )
            .when_some(self.session.layout_save.error.clone(), |element, error| {
                element.child(
                    div()
                        .id("layout-save-error")
                        .px_3()
                        .pb_1()
                        .text_xs()
                        .text_color(danger())
                        .child(error),
                )
            })
            .when(!rows.is_empty(), |element| {
                element.child(
                    div()
                        .id("layout-save-list")
                        .border_t_1()
                        .border_color(border_c(self.palette))
                        .py_1()
                        .h(px(list_height + 8.0))
                        .drift_overflow_y_scrollbar(self.settings.reverse_scroll_direction)
                        .with_scroll_handle(self.session.layout_save_scroll.clone())
                        .id("layout-save-list-scroll")
                        .children(rows),
                )
            })
            .when_some(
                empty_hint(
                    loading,
                    has_layouts,
                    no_rows,
                    &self.session.layout_save.text,
                ),
                |element, hint| {
                    element.child(
                        div()
                            .id("layout-popup-empty")
                            .border_t_1()
                            .border_color(border_c(self.palette))
                            .px_3()
                            .py_2()
                            .text_sm()
                            .text_color(text_faint(self.palette))
                            .child(hint),
                    )
                },
            )
            .child(footer)
            .into_any_element()
    }

    fn layout_save_confirm_bar(
        &mut self,
        confirm: LayoutConfirm,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (question, action, danger) = match &confirm {
            LayoutConfirm::Overwrite(name) => (
                format!("Overwrite existing layout \u{201c}{name}\u{201d}?"),
                "Overwrite",
                false,
            ),
            LayoutConfirm::Delete(name) => (
                format!("Delete layout \u{201c}{name}\u{201d}?"),
                "Delete",
                true,
            ),
        };
        div()
            .id("layout-save-confirm")
            .test_support()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .border_t_1()
            .border_color(border_c(self.palette))
            .bg(bg_hover(self.palette))
            .rounded_b_lg()
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .text_sm()
                    .text_color(text_main(self.palette))
                    .truncate()
                    .child(question),
            )
            .child(
                div()
                    .id("layout-save-confirm-cancel")
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .text_sm()
                    .cursor_pointer()
                    .text_color(text_dim(self.palette))
                    .hover(|style| style.bg(bg_main(self.palette)))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.layout_save_escape(window, cx);
                    }))
                    .child("Cancel"),
            )
            .child(
                div()
                    .id("layout-save-confirm-ok")
                    .test_support()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .text_sm()
                    .cursor_pointer()
                    .bg(if danger {
                        crate::danger()
                    } else {
                        accent(self.palette)
                    })
                    .text_color(rgb(0xffffff))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.layout_save_apply_confirm(window, cx);
                    }))
                    .child(action),
            )
            .into_any_element()
    }
}

/// Message under the field when the list has nothing to show.
fn empty_hint(loading: bool, has_layouts: bool, no_rows: bool, text: &str) -> Option<&'static str> {
    if !has_layouts && (loading || text.trim().is_empty()) {
        Some(if loading {
            "No saved layouts yet. Use Save Layout to create one."
        } else {
            "No saved layouts yet. Type a name to save this one."
        })
    } else if loading && no_rows {
        Some("No layouts match.")
    } else {
        None
    }
}

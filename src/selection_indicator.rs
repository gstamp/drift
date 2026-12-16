//! Selection affordances own their geometry so flex compression cannot move
//! a checkbox away from the icon it replaces.
use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

pub(crate) fn should_show_checkbox(show_selection_boxes: bool, selected_count: usize) -> bool {
    show_selection_boxes && selected_count > 1
}

pub(crate) fn checkbox(
    id: impl Into<ElementId>,
    selected: bool,
    palette: crate::config::Resolved,
) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(14.0))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(3.0))
        .border_1()
        .border_color(if selected {
            crate::accent(palette)
        } else {
            crate::border_c(palette)
        })
        .bg(if selected {
            crate::accent(palette)
        } else {
            crate::bg_main(palette)
        })
        .text_color(rgb(0xffffff))
        .cursor_pointer()
        .when(selected, |el| el.child(Icon::new(IconName::Check).small()))
}

/// List and Details replace the icon without moving the filename. Grid keeps
/// its thumbnail visible and places the checkbox in its top-left corner.
pub(crate) enum Placement {
    ReplaceIcon(f32),
    ThumbnailCorner(f32),
}

pub(crate) fn icon_slot(
    id: impl Into<ElementId>,
    placement: Placement,
    icon: AnyElement,
    checkbox: AnyElement,
    hover_group: SharedString,
    selected: bool,
    enabled: bool,
) -> Stateful<Div> {
    let (size, corner) = match placement {
        Placement::ReplaceIcon(size) => (size, false),
        Placement::ThumbnailCorner(size) => (size, true),
    };
    div()
        .id(id)
        .relative()
        .size(px(size))
        .flex_shrink_0()
        .group(hover_group.clone())
        .child(
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .when(enabled && !corner, |el| {
                    el.when(selected, |el| el.invisible())
                        .group_hover(hover_group, |style| style.invisible())
                })
                .child(icon),
        )
        .child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .when(!corner, |el| el.items_center().justify_center())
                .child(checkbox),
        )
}

#[cfg(test)]
mod tests {
    use super::should_show_checkbox;

    #[test]
    fn checkboxes_require_multiple_selected_items_and_the_user_setting() {
        assert!(!should_show_checkbox(true, 0));
        assert!(!should_show_checkbox(true, 1));
        assert!(should_show_checkbox(true, 2));
        assert!(!should_show_checkbox(false, 2));
    }
}

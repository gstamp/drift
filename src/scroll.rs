//! Scrollable containers with an optional per-app wheel direction override.

use gpui::{
    canvas, div, point, prelude::FluentBuilder, App, DispatchPhase, Element, ElementId,
    InteractiveElement, IntoElement, Overflow, ParentElement, Pixels, PointRefinement,
    ScrollHandle, ScrollWheelEvent, StatefulInteractiveElement, StyleRefinement, Styled, Window,
};
use gpui_kit as gpui;
use gpui_kit::component::scroll::{Scrollbar, ScrollbarAxis};
use gpui_kit::component::{InteractiveElementExt as _, StyledExt as _};
use std::{cell::RefCell, panic::Location, rc::Rc};

/// App scroll areas that can reverse wheel direction while retaining GPUI's
/// normal offset, focus, scrollbar, and axis-lock behavior.
pub trait DriftScrollableElement: InteractiveElement + Styled + ParentElement + Element {
    #[track_caller]
    fn drift_overflow_y_scrollbar(self, reverse_direction: bool) -> DriftScrollable<Self> {
        DriftScrollable::new(
            self,
            ScrollbarAxis::Vertical,
            Some(ScrollbarAxis::Vertical),
            reverse_direction,
        )
    }

    #[track_caller]
    fn drift_overflow_x_scrollbar(self, reverse_direction: bool) -> DriftScrollable<Self> {
        DriftScrollable::new(
            self,
            ScrollbarAxis::Horizontal,
            Some(ScrollbarAxis::Horizontal),
            reverse_direction,
        )
    }

    #[track_caller]
    fn drift_overflow_x(self, reverse_direction: bool) -> DriftScrollable<Self> {
        DriftScrollable::new(self, ScrollbarAxis::Horizontal, None, reverse_direction)
    }

    #[track_caller]
    fn drift_overflow_xy_scrollbar(self, reverse_direction: bool) -> DriftScrollable<Self> {
        DriftScrollable::new(
            self,
            ScrollbarAxis::Both,
            Some(ScrollbarAxis::Both),
            reverse_direction,
        )
    }
}

impl<E> DriftScrollableElement for E where E: InteractiveElement + Styled + ParentElement + Element {}

#[derive(IntoElement)]
pub struct DriftScrollable<E: InteractiveElement + Styled + ParentElement + Element> {
    id: ElementId,
    element: E,
    axis: ScrollbarAxis,
    scrollbar_axis: Option<ScrollbarAxis>,
    scroll_handle: Option<ScrollHandle>,
    horizontal_mirror: Option<ScrollHandle>,
    reverse_direction: bool,
}

impl<E> DriftScrollable<E>
where
    E: InteractiveElement + Styled + ParentElement + Element,
{
    #[track_caller]
    fn new(
        element: E,
        axis: ScrollbarAxis,
        scrollbar_axis: Option<ScrollbarAxis>,
        reverse_direction: bool,
    ) -> Self {
        Self {
            id: caller_id(),
            element,
            axis,
            scrollbar_axis,
            scroll_handle: None,
            horizontal_mirror: None,
            reverse_direction,
        }
    }

    /// Set a stable, unique scroll identity when one call site renders several
    /// independent scroll areas.
    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = id.into();
        self
    }

    /// Reuse a scroll handle owned by the view for keyboard-driven scrolling
    /// and synchronized columns.
    pub fn with_scroll_handle(mut self, scroll_handle: ScrollHandle) -> Self {
        self.scroll_handle = Some(scroll_handle);
        self
    }

    /// Share horizontal position with a body while keeping this viewport's
    /// bounds and vertical offset independent, for example in a table header.
    pub fn mirror_horizontal_scroll(mut self, body: ScrollHandle) -> Self {
        debug_assert_eq!(self.axis, ScrollbarAxis::Horizontal);
        self.horizontal_mirror = Some(body);
        self
    }

    /// Choose the scrollbar independently from the scrolling axes.
    pub fn scrollbar_axis(mut self, axis: ScrollbarAxis) -> Self {
        self.scrollbar_axis = Some(axis);
        self
    }

    /// Keep the scrollable behavior without drawing a scrollbar.
    pub fn without_scrollbar(mut self) -> Self {
        self.scrollbar_axis = None;
        self
    }
}

impl<E> Styled for DriftScrollable<E>
where
    E: InteractiveElement + Styled + ParentElement + Element,
{
    fn style(&mut self) -> &mut StyleRefinement {
        self.element.style()
    }
}

impl<E> ParentElement for DriftScrollable<E>
where
    E: InteractiveElement + Styled + ParentElement + Element,
{
    fn extend(&mut self, elements: impl IntoIterator<Item = gpui::AnyElement>) {
        self.element.extend(elements)
    }
}

impl<E> InteractiveElement for DriftScrollable<E>
where
    E: InteractiveElement + Styled + ParentElement + Element,
{
    fn interactivity(&mut self) -> &mut gpui::Interactivity {
        self.element.interactivity()
    }

    fn track_focus(mut self, focus: &gpui::FocusHandle) -> Self {
        self.element = self.element.track_focus(focus);
        self
    }
}

impl<E> gpui::RenderOnce for DriftScrollable<E>
where
    E: InteractiveElement + Styled + ParentElement + Element + 'static,
{
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scroll_handle = self.scroll_handle.clone().unwrap_or_else(|| {
            window
                .use_keyed_state(self.id.clone(), cx, |_, _| ScrollHandle::default())
                .read(cx)
                .clone()
        });
        if let Some(body) = &self.horizontal_mirror {
            scroll_handle.set_offset(point(body.offset().x, gpui::px(0.0)));
        }

        let root_style = root_style_from(&mut self.element, self.axis);
        // Bounds constrain the viewport, not the content extent. Keeping a
        // maximum on the content hides later rows without creating scroll range.
        match self.axis {
            ScrollbarAxis::Vertical => self.element.style().max_size.height = None,
            ScrollbarAxis::Horizontal => self.element.style().max_size.width = None,
            ScrollbarAxis::Both => {
                self.element.style().max_size.height = None;
                self.element.style().max_size.width = None;
            }
        }

        let root_id = self.id.clone();
        let area_id = (self.id.clone(), "area");
        let content_id = (self.id.clone(), "content");
        let scrollbar_id = (self.id.clone(), "scrollbar");

        let content = self
            .element
            .id(content_id)
            .flex_none()
            .map(|element| match self.axis {
                ScrollbarAxis::Vertical => element.h_auto().min_h_full(),
                ScrollbarAxis::Horizontal => element.w_auto().min_w_full(),
                ScrollbarAxis::Both => element.size_auto().min_size_full(),
            });

        let mut reverse_bounds_canvas = None;
        if self.reverse_direction {
            let handle = scroll_handle.clone();
            let mirror_body = self.horizontal_mirror.clone();
            let scroll_start: Rc<RefCell<Option<gpui::Point<Pixels>>>> =
                Rc::new(RefCell::new(None));
            let scroll_start_for_paint = scroll_start.clone();
            reverse_bounds_canvas = Some(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        let handle = handle.clone();
                        let scroll_start = scroll_start_for_paint.clone();
                        let current_view = window.current_view();
                        window.on_mouse_event(
                            move |event: &ScrollWheelEvent, phase, _window, cx| {
                                let inside = event.position.x >= bounds.left()
                                    && event.position.x <= bounds.right()
                                    && event.position.y >= bounds.top()
                                    && event.position.y <= bounds.bottom();
                                if !inside {
                                    return;
                                }

                                match phase {
                                    DispatchPhase::Capture => {
                                        *scroll_start.borrow_mut() = Some(handle.offset());
                                    }
                                    DispatchPhase::Bubble => {
                                        let Some(before) = scroll_start.borrow_mut().take() else {
                                            return;
                                        };
                                        let after = handle.offset();
                                        let max = handle.max_offset();
                                        let clamp_axis = |offset: Pixels, max_offset: Pixels| {
                                            offset.clamp(-max_offset, gpui::px(0.0))
                                        };
                                        let before = point(
                                            clamp_axis(before.x, max.x),
                                            clamp_axis(before.y, max.y),
                                        );
                                        // Keep the raw post-wheel offset here. At a boundary
                                        // the normal direction may try to move outside the
                                        // range; reversing that attempted delta can move back
                                        // into the scrollable content.
                                        let reversed = point(
                                            clamp_axis(before.x - (after.x - before.x), max.x),
                                            clamp_axis(before.y - (after.y - before.y), max.y),
                                        );

                                        if let Some(body) = &mirror_body {
                                            let mut offset = body.offset();
                                            offset.x = reversed.x;
                                            body.set_offset(offset);
                                            cx.notify(current_view);
                                        }

                                        if reversed != before {
                                            handle.set_offset(reversed);
                                            cx.stop_propagation();
                                            cx.notify(current_view);
                                        }
                                    }
                                }
                            },
                        );
                    },
                )
                .absolute()
                .inset_0()
                .into_any_element(),
            );
        }

        let mirror_canvas = self
            .horizontal_mirror
            .filter(|_| !self.reverse_direction)
            .map(|body| {
                let header = scroll_handle.clone();
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        let current_view = window.current_view();
                        window.on_mouse_event(
                            move |event: &ScrollWheelEvent, phase, _window, cx| {
                                if phase != DispatchPhase::Bubble
                                    || !bounds.contains(&event.position)
                                {
                                    return;
                                }
                                let mut offset = body.offset();
                                if offset.x != header.offset().x {
                                    offset.x = header.offset().x;
                                    body.set_offset(offset);
                                    cx.notify(current_view);
                                }
                            },
                        );
                    },
                )
                .absolute()
                .inset_0()
                .into_any_element()
            });

        let scroll_area = div()
            .id(area_id)
            .size_full()
            .flex()
            .track_scroll(&scroll_handle)
            .map(|element| match self.axis {
                ScrollbarAxis::Vertical => element.flex_col().overflow_y_scroll(),
                ScrollbarAxis::Horizontal => element.flex_row().overflow_x_scroll(),
                ScrollbarAxis::Both => element.items_start().overflow_scroll(),
            })
            .lock_scroll_axis()
            .relative()
            .child(content);

        let root = div()
            .id(root_id)
            .size_full()
            .refine_style(&root_style)
            .relative()
            // Register wheel observers before the scroll area's native listener,
            // so their bubble handlers run after it has updated the offset.
            .when_some(mirror_canvas, |element, canvas| element.child(canvas))
            .when_some(reverse_bounds_canvas, |element, canvas| {
                element.child(canvas)
            })
            .child(scroll_area);
        if let Some(axis) = self.scrollbar_axis {
            root.child(
                Scrollbar::new(&scroll_handle)
                    .id(scrollbar_id)
                    .axis(axis)
                    .viewport_from_layout(),
            )
        } else {
            root
        }
    }
}

fn caller_id() -> ElementId {
    ElementId::CodeLocation(*Location::caller())
}

fn root_style_from<E: Styled>(element: &mut E, axis: ScrollbarAxis) -> StyleRefinement {
    let style = element.style();
    let (horizontal, vertical) = match axis {
        ScrollbarAxis::Vertical => (false, true),
        ScrollbarAxis::Horizontal => (true, false),
        ScrollbarAxis::Both => (true, true),
    };
    StyleRefinement {
        size: style.size.clone(),
        min_size: gpui::SizeRefinement {
            width: if horizontal {
                Some(gpui::px(0.0).into())
            } else {
                style.min_size.width
            },
            height: if vertical {
                Some(gpui::px(0.0).into())
            } else {
                style.min_size.height
            },
        },
        max_size: style.max_size.clone(),
        flex_grow: style.flex_grow,
        flex_shrink: style.flex_shrink,
        flex_basis: style.flex_basis,
        align_self: style.align_self,
        overflow: PointRefinement {
            x: horizontal.then_some(Overflow::Hidden),
            y: vertical.then_some(Overflow::Hidden),
        },
        ..Default::default()
    }
}

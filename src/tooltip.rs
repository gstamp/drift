use gpui_kit::base::StyledExt;
use gpui_kit::base::TooltipPositioner;
use gpui_kit::component::{kbd::Kbd, tooltip::Tooltip, ElementExt};
use gpui_kit::{
    deferred, div, AnyView, App, Bounds, Context, Entity, IntoElement, ParentElement, Pixels,
    Render, SharedString, StatefulInteractiveElement, Styled, Task, Window,
};
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

const SHOW_DELAY: Duration = Duration::from_millis(120);
pub const INFO_DELAY: Duration = Duration::from_millis(900);
const HIDE_DELAY: Duration = Duration::from_millis(80);
const TOOLTIP_PRIORITY: usize = 200;

type TooltipBuilder = Rc<dyn Fn(&mut Window, &mut App) -> AnyView>;

#[derive(Clone)]
struct TooltipRequest {
    trigger_bounds: Bounds<Pixels>,
    build: TooltipBuilder,
    delay: Duration,
}

/// Window-level tooltip state shared by all Drift controls.
pub struct TooltipLayer {
    content: Option<TooltipRequest>,
    view: Option<AnyView>,
    active_trigger: Option<Bounds<Pixels>>,
    epoch: usize,
    show_task: Option<Task<()>>,
    hide_task: Option<Task<()>>,
}

impl TooltipLayer {
    pub fn new() -> Self {
        Self {
            content: None,
            view: None,
            active_trigger: None,
            epoch: 0,
            show_task: None,
            hide_task: None,
        }
    }

    /// Whether a control currently holds a hover request (shown or pending).
    #[cfg(test)]
    pub(crate) fn has_active_trigger(&self) -> bool {
        self.active_trigger.is_some()
    }

    fn next_epoch(&mut self) -> usize {
        self.epoch += 1;
        self.epoch
    }

    fn request_show(
        &mut self,
        request: TooltipRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(active) = self.active_trigger {
            let next = request.trigger_bounds;
            if active != next
                && next.origin.x <= active.origin.x
                && next.origin.y <= active.origin.y
                && next.origin.x + next.size.width >= active.origin.x + active.size.width
                && next.origin.y + next.size.height >= active.origin.y + active.size.height
            {
                // Prefer a close button's hint over its containing tab's card.
                return;
            }
        }
        self.active_trigger = Some(request.trigger_bounds);
        self.hide_task = None;
        self.show_task = None;
        if self.content.is_some() && request.delay == SHOW_DELAY {
            self.view = Some((request.build)(window, cx));
            self.content = Some(request);
            self.next_epoch();
            cx.notify();
            return;
        }
        self.view = None;
        if self.content.take().is_some() {
            cx.notify();
        }

        let epoch = self.next_epoch();
        self.show_task = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(request.delay).await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.epoch == epoch {
                    this.view = Some((request.build)(window, cx));
                    this.content = Some(request);
                    this.show_task = None;
                    cx.notify();
                }
            });
        }));
    }

    fn request_hide(
        &mut self,
        trigger: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Enter and leave callbacks from adjacent or nested controls can arrive
        // in either order. A previous trigger must not cancel its successor.
        if self.active_trigger != Some(trigger) {
            return;
        }
        self.active_trigger = None;
        self.show_task = None;
        if self.content.is_none() {
            self.next_epoch();
            return;
        }

        let epoch = self.next_epoch();
        self.hide_task = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(HIDE_DELAY).await;
            let _ = this.update_in(cx, |this, _, cx| {
                if this.epoch == epoch {
                    this.content = None;
                    this.view = None;
                    this.hide_task = None;
                    cx.notify();
                }
            });
        }));
    }
}

impl Default for TooltipLayer {
    fn default() -> Self {
        Self::new()
    }
}

impl Render for TooltipLayer {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let Some(content) = self.content.as_ref() else {
            return div().into_any_element();
        };
        let Some(tooltip) = self.view.clone() else {
            return div().into_any_element();
        };
        deferred(TooltipPositioner::new(content.trigger_bounds).child(div().child(tooltip)))
            .with_priority(TOOLTIP_PRIORITY)
            .into_any_element()
    }
}

/// Attach an anchored tooltip to an interactive element.
pub fn attach<E>(
    element: E,
    layer: Entity<TooltipLayer>,
    build: impl Fn(&mut Window, &mut App) -> AnyView + 'static,
) -> E
where
    E: StatefulInteractiveElement + ElementExt + Sized,
{
    attach_with_delay(element, layer, SHOW_DELAY, build)
}

pub fn attach_with_delay<E>(
    element: E,
    layer: Entity<TooltipLayer>,
    delay: Duration,
    build: impl Fn(&mut Window, &mut App) -> AnyView + 'static,
) -> E
where
    E: StatefulInteractiveElement + ElementExt + Sized,
{
    let build = Rc::new(build);
    let trigger_bounds = Rc::new(Cell::new(Bounds::default()));
    let bounds_writer = trigger_bounds.clone();

    element
        .on_prepaint(move |bounds, _, _| {
            bounds_writer.set(bounds);
        })
        .on_hover(move |hovered, window, cx| {
            let request = TooltipRequest {
                trigger_bounds: trigger_bounds.get(),
                build: build.clone(),
                delay,
            };
            layer.update(cx, |layer, cx| {
                if *hovered {
                    layer.request_show(request, window, cx);
                } else {
                    layer.request_hide(request.trigger_bounds, window, cx);
                }
            });
        })
}

/// Build a command label with one badge per keyboard alias.
pub fn command_tooltip(
    label: impl Into<SharedString>,
    bindings: impl IntoIterator<Item = String>,
) -> Tooltip {
    information_tooltip(
        Vec::new(),
        vec![(label.into().to_string(), bindings.into_iter().collect())],
    )
}

/// A contextual card can contain metadata followed by several command rows.
pub fn information_tooltip(lines: Vec<String>, commands: Vec<(String, Vec<String>)>) -> Tooltip {
    Tooltip::element(move |_, _| {
        div()
            .flex()
            .flex_col()
            .gap_1()
            .children(lines.iter().cloned().map(|line| div().child(line)))
            .children(
                commands
                    .iter()
                    .map(|(label, bindings)| command_row(label, bindings)),
            )
    })
}

fn command_row(label: &str, bindings: &[String]) -> impl IntoElement {
    let title = format!("Cmd: {label}");
    let bindings: Vec<_> = bindings
        .iter()
        .filter_map(|binding| {
            let first_stroke = binding.split(", ").next().unwrap_or(binding);
            let mut stroke = gpui_kit::Keystroke::parse(first_stroke).ok()?;
            if let Some(mouse_key) = first_stroke
                .split('-')
                .next_back()
                .filter(|key| key.starts_with("Mouse"))
            {
                stroke.key = mouse_key.to_string();
            }
            Some(stroke)
        })
        .collect();

    div()
        .h_flex()
        .items_center()
        .gap_1()
        .child(title.clone())
        .children(bindings.into_iter().map(Kbd::new))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{point, px, size, AppContext, TestAppContext, WindowOptions};

    #[gpui_kit::test]
    fn rerender_keeps_the_same_information_card(cx: &mut TestAppContext) {
        cx.update(crate::init);
        cx.update(|cx| {
            cx.open_window(WindowOptions::default(), |window, cx| {
                cx.new(|cx| {
                    let mut layer = TooltipLayer::new();
                    let builds = Rc::new(Cell::new(0));
                    let count = builds.clone();
                    let build: TooltipBuilder = Rc::new(move |window, cx| {
                        count.set(count.get() + 1);
                        Tooltip::new("Metadata").build(window, cx)
                    });
                    layer.view = Some(build(window, cx));
                    layer.content = Some(TooltipRequest {
                        trigger_bounds: Bounds::new(
                            point(px(0.0), px(0.0)),
                            size(px(20.0), px(20.0)),
                        ),
                        build,
                        delay: INFO_DELAY,
                    });
                    let _ = layer.render(window, cx);
                    let _ = layer.render(window, cx);
                    assert_eq!(builds.get(), 1);
                    layer
                })
            })
            .unwrap();
        });
    }

    #[gpui_kit::test]
    fn leaving_previous_control_does_not_cancel_next_delayed_card(cx: &mut TestAppContext) {
        cx.update(crate::init);
        cx.update(|cx| {
            cx.open_window(WindowOptions::default(), |window, cx| {
                cx.new(|cx| {
                    let mut layer = TooltipLayer::new();
                    let first = Bounds::new(point(px(0.0), px(0.0)), size(px(20.0), px(20.0)));
                    let second = Bounds::new(point(px(20.0), px(0.0)), size(px(20.0), px(20.0)));
                    let build: TooltipBuilder =
                        Rc::new(|window, cx| Tooltip::new("Info").build(window, cx));
                    for trigger_bounds in [first, second] {
                        layer.request_show(
                            TooltipRequest {
                                trigger_bounds,
                                build: build.clone(),
                                delay: INFO_DELAY,
                            },
                            window,
                            cx,
                        );
                    }
                    layer.request_hide(first, window, cx);
                    assert_eq!(layer.active_trigger, Some(second));
                    assert!(layer.show_task.is_some());
                    let parent = Bounds::new(point(px(0.0), px(0.0)), size(px(40.0), px(20.0)));
                    layer.request_show(
                        TooltipRequest {
                            trigger_bounds: parent,
                            build,
                            delay: INFO_DELAY,
                        },
                        window,
                        cx,
                    );
                    assert_eq!(layer.active_trigger, Some(second));
                    layer.request_hide(second, window, cx);
                    assert_eq!(layer.active_trigger, None);
                    assert!(layer.show_task.is_none());
                    layer
                })
            })
            .unwrap();
        });
    }
}

//! Motion policy and reusable animation helpers.
//!
//! Drift keeps motion deliberately restrained: short durations, ease-out curves,
//! and no animation on the file list or other high-frequency interactions. The
//! same named tiers drive both Drift's own animations and the component theme,
//! so tuning motion is a single-place change and disabling it removes all of it.

use std::sync::Arc;
use std::time::Duration;

use gpui_kit::base::motion::{transition, Transition};
use gpui_kit::{
    canvas, Animation, App, DispatchPhase, ElementId, HitboxBehavior, Hsla, MouseExitEvent,
    MouseMoveEvent, ParentElement, Rgba, StatefulInteractiveElement, Styled, Window,
};

/// Fast tier: hover and other immediate feedback.
pub(crate) const DURATION_FAST: Duration = Duration::from_millis(120);
/// Normal tier: small state changes such as a tab becoming active.
pub(crate) const DURATION_NORMAL: Duration = Duration::from_millis(180);
/// Slow tier: larger, infrequent transitions.
pub(crate) const DURATION_SLOW: Duration = Duration::from_millis(280);
/// Asynchronous content, such as a decoded listing thumbnail, appearing in place.
pub(crate) const DURATION_REVEAL: Duration = Duration::from_millis(150);

/// Overlay entrance sits between the fast and normal tiers. It is long enough
/// to read as a deliberate appearance but short enough not to delay a command.
const ENTRANCE_DURATION: Duration = Duration::from_millis(170);
const ENTRANCE_DISTANCE: f32 = 6.0;

fn child_key(id: &ElementId, label: &str) -> ElementId {
    ElementId::NamedChild(Arc::new(id.clone()), label.into())
}

/// Cubic ease-out, shared by entrance and hover so the interface has one feel.
pub(crate) fn ease_out_cubic(progress: f32) -> f32 {
    let progress = progress.clamp(0.0, 1.0);
    1.0 - (1.0 - progress).powi(3)
}

pub(crate) fn entrance_animation() -> Animation {
    entrance_animation_at(ENTRANCE_DURATION)
}

/// The shared ease-out entrance curve with a caller-chosen duration.
pub(crate) fn entrance_animation_at(duration: Duration) -> Animation {
    Animation::new(duration).with_easing(ease_out_cubic)
}

pub(crate) fn entrance_offset(progress: f32) -> f32 {
    (1.0 - progress.clamp(0.0, 1.0)) * ENTRANCE_DISTANCE
}

/// Timing policy for colour transitions such as hover feedback.
pub(crate) fn color_transition() -> Transition {
    Transition::new(DURATION_FAST).ease(ease_out_cubic)
}

/// Animated width for the Quick Access sidebar. Keeping this as a sampled
/// value (rather than a one-shot element animation) means layout and hit-test
/// geometry see the same width that is painted while the panel slides.
/// `instant` follows the target exactly, for dragging the sidebar's edge.
pub(crate) fn sidebar_width(target: f32, instant: bool, window: &mut Window, cx: &mut App) -> f32 {
    transition(
        "sidebar-width",
        target,
        Transition::new(if instant {
            Duration::ZERO
        } else {
            DURATION_NORMAL
        })
        .ease(ease_out_cubic),
        window,
        cx,
    )
}

/// Transparent base for controls that have no resting background.
pub(crate) fn transparent() -> Rgba {
    Hsla::transparent_black().into()
}

/// Presentation state for a popup that animates in and out.
pub(crate) struct PopupMotion {
    /// Whether the element should stay mounted, including during its exit.
    pub should_render: bool,
    /// Whether the popup is logically open (false during the exit fade).
    pub active: bool,
    pub opacity: f32,
    pub offset: f32,
}

#[derive(Clone, Copy)]
struct PopupPresenceState {
    from: f32,
    target: f32,
    started_at: std::time::Instant,
    duration: Duration,
}

/// Samples a popup's presence. Callers keep rendering while `should_render` is
/// true and apply `opacity`/`offset` directly, so dismissal is as smooth as
/// entrance without changing the popup's final state.
///
/// Unlike the framework's `Presence`, a settled state schedules no frames.
/// That matters here: popups are sampled every frame, including while closed,
/// so an always-running sample would keep the whole view rerendering.
pub(crate) fn popup_motion(
    id: impl Into<ElementId>,
    open: bool,
    window: &mut Window,
    cx: &mut App,
) -> PopupMotion {
    let key = child_key(&id.into(), "drift-presence");
    let target = if open { 1.0 } else { 0.0 };
    let now = cx.background_executor().now();
    let state = window.use_keyed_state(key, cx, |_, _| PopupPresenceState {
        from: target,
        target,
        started_at: now,
        duration: ENTRANCE_DURATION,
    });
    let snapshot = *state.read(cx);

    if cx.reduce_motion() || snapshot.duration.is_zero() {
        if snapshot.from != target || snapshot.target != target {
            state.update(cx, |state, _| {
                state.from = target;
                state.target = target;
                state.started_at = now;
            });
        }
        return settled(target);
    }

    if snapshot.target != target {
        // Reverse from where the current animation is, so a reopened popup
        // does not jump back to the start of its entrance.
        let elapsed = now.saturating_duration_since(snapshot.started_at);
        let linear = (elapsed.as_secs_f32() / snapshot.duration.as_secs_f32()).clamp(0.0, 1.0);
        let current = snapshot.from + (snapshot.target - snapshot.from) * ease_out_cubic(linear);
        state.update(cx, |state, _| {
            state.from = current;
            state.target = target;
            state.started_at = now;
        });
    }

    let snapshot = *state.read(cx);
    if snapshot.from == snapshot.target {
        return settled(target);
    }

    let elapsed = now.saturating_duration_since(snapshot.started_at);
    let linear = (elapsed.as_secs_f32() / snapshot.duration.as_secs_f32()).clamp(0.0, 1.0);
    let value = snapshot.from + (snapshot.target - snapshot.from) * ease_out_cubic(linear);
    if linear >= 1.0 {
        state.update(cx, |state, _| {
            state.from = target;
            state.target = target;
        });
        settled(target)
    } else {
        window.request_animation_frame();
        PopupMotion {
            should_render: true,
            active: open,
            opacity: value,
            offset: (1.0 - value) * ENTRANCE_DISTANCE,
        }
    }
}

fn settled(value: f32) -> PopupMotion {
    PopupMotion {
        should_render: value > 0.0,
        active: value > 0.0,
        opacity: value,
        offset: (1.0 - value) * ENTRANCE_DISTANCE,
    }
}

/// Interpolate two colours on the shared ease-out curve. Used by animations
/// that cannot use keyed state (for example, a tab whose active flag changes
/// while the element keeps its identity).
pub(crate) fn lerp_color(a: Rgba, b: Rgba, progress: f32) -> Rgba {
    let a: Hsla = a.into();
    let b: Hsla = b.into();
    let t = ease_out_cubic(progress);
    Hsla {
        h: a.h + (b.h - a.h) * t,
        s: a.s + (b.s - a.s) * t,
        l: a.l + (b.l - a.l) * t,
        a: a.a + (b.a - a.a) * t,
    }
    .into()
}

/// The starting colour for a hover fade. A transparent resting colour is
/// replaced by the hover colour at zero alpha. Interpolating from
/// `transparent_black` would also move hue and lightness toward black, so the
/// fade passed through a visible grey smudge. With this base only alpha changes.
fn hover_fade_base(base: Rgba, hovered: Rgba) -> Rgba {
    if base.a > 0.0 {
        return base;
    }
    let hovered: Hsla = hovered.into();
    Hsla { a: 0.0, ..hovered }.into()
}

/// Applies an animated background to an interactive element in place of an
/// instant `.hover(|s| s.bg(...))` swap.
///
/// Hover state is kept in keyed element state so no application state is
/// needed. `on_hover` is single-attachment and tooltips already own it on many
/// of the controls that want animated feedback, and `on_mouse_exit` only fires
/// when the pointer leaves the window. So an invisible full-size canvas child
/// inserts a non-blocking hitbox and watches every mouse move: hover clears as
/// soon as the pointer leaves the element, including onto empty space or an
/// element that is occluding it. The listener kickstarts a frame; `transition`
/// then drives the interpolation and respects reduce-motion.
pub(crate) fn animated_hover<E>(
    element: E,
    id: impl Into<ElementId>,
    base: Rgba,
    hovered: Rgba,
    window: &mut Window,
    cx: &mut App,
) -> E
where
    E: Styled + StatefulInteractiveElement + ParentElement,
{
    let id = id.into();
    let base = hover_fade_base(base, hovered);
    let hover_state = window.use_keyed_state(child_key(&id, "drift-hover"), cx, |_, _| false);
    let hovered_now = *hover_state.read(cx);
    let target: Hsla = if hovered_now {
        hovered.into()
    } else {
        base.into()
    };
    let sampled: Hsla = transition(
        child_key(&id, "drift-color"),
        target,
        color_transition(),
        window,
        cx,
    );
    let bg: Rgba = sampled.into();

    // Keyed window state and frame requests are paint-phase operations, so the
    // listeners update the captured entity and notify the captured view. The
    // transition samples itself during the resulting render.
    let view_id = window.current_view();
    let set_hovered = move |value: bool, cx: &mut App| {
        let mut changed = false;
        hover_state.update(cx, |state, _| {
            if *state != value {
                *state = value;
                changed = true;
            }
        });
        if changed {
            cx.notify(view_id);
        }
    };
    let tracker = canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |_, hitbox, window, _| {
            let move_hover = set_hovered.clone();
            window.on_mouse_event(move |_: &MouseMoveEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture {
                    move_hover(hitbox.is_hovered(window), cx);
                }
            });
            window.on_mouse_event(move |_: &MouseExitEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture {
                    set_hovered(false, cx);
                }
            });
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full();

    element.bg(bg).child(tracker)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::rgb;

    #[test]
    fn colour_lerp_hits_both_endpoints_and_stays_bounded() {
        fn close(a: Rgba, b: Rgba) -> bool {
            (a.r - b.r).abs() < 0.01
                && (a.g - b.g).abs() < 0.01
                && (a.b - b.b).abs() < 0.01
                && (a.a - b.a).abs() < 0.01
        }

        let a = rgb(0x202020);
        let b = rgb(0x404040);
        assert!(close(lerp_color(a, b, 0.0), a));
        assert!(close(lerp_color(a, b, 1.0), b));
        assert!(close(lerp_color(a, b, -1.0), a));
        assert!(close(lerp_color(a, b, 2.0), b));
    }

    #[test]
    fn hover_fade_from_transparent_keeps_hover_hue_while_fading() {
        let hovered = rgb(0x404040);
        let base = hover_fade_base(transparent(), hovered);

        assert_eq!(base.a, 0.0);
        for step in 0..=10 {
            let mid = lerp_color(base, hovered, step as f32 / 10.0);
            assert!(
                (mid.r - hovered.r).abs() < 0.01,
                "red drifted at step {step}"
            );
            assert!(
                (mid.g - hovered.g).abs() < 0.01,
                "green drifted at step {step}"
            );
            assert!(
                (mid.b - hovered.b).abs() < 0.01,
                "blue drifted at step {step}"
            );
        }
    }

    struct HoverRows {
        hovered: Vec<bool>,
    }

    impl gpui_kit::Render for HoverRows {
        fn render(
            &mut self,
            window: &mut Window,
            cx: &mut gpui_kit::Context<Self>,
        ) -> impl gpui_kit::IntoElement {
            use gpui_kit::{div, px, InteractiveElement as _};
            let ids = ["row-a", "row-b"];
            self.hovered = ids
                .iter()
                .map(|id| {
                    let key = child_key(&ElementId::from(*id), "drift-hover");
                    *window.use_keyed_state(key, cx, |_, _| false).read(cx)
                })
                .collect();
            let mut column = div().size_full().flex().flex_col();
            for id in ids {
                column = column.child(
                    animated_hover(div().id(id), id, transparent(), rgb(0x404040), window, cx)
                        .w(px(100.0))
                        .h(px(20.0)),
                );
            }
            column
        }
    }

    #[gpui_kit::test]
    fn hover_clears_when_pointer_moves_to_a_sibling_or_empty_space(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use gpui_kit::{point, px, Modifiers};
        let (view, cx) = cx.add_window_view(|_, _| HoverRows { hovered: vec![] });
        cx.run_until_parked();
        let hovered = |cx: &mut gpui_kit::VisualTestContext| {
            cx.run_until_parked();
            view.read_with(cx, |view, _| view.hovered.clone())
        };

        cx.simulate_mouse_move(point(px(10.0), px(10.0)), None, Modifiers::default());
        assert_eq!(hovered(cx), vec![true, false]);

        cx.simulate_mouse_move(point(px(10.0), px(30.0)), None, Modifiers::default());
        assert_eq!(hovered(cx), vec![false, true]);

        cx.simulate_mouse_move(point(px(10.0), px(200.0)), None, Modifiers::default());
        assert_eq!(hovered(cx), vec![false, false]);
    }
}

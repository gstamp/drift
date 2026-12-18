//! Animation state for adding or removing a bookmark.
//!
//! `toggle_bookmark` records one of these whatever triggered the toggle. Each
//! frame the window samples how far it has run, requests another frame only
//! while it is live, and drops it once it has finished, so an idle window holds
//! no animation. The curves here are pure functions of elapsed time.

use crate::motion::{ease_out_cubic, DURATION_REVEAL, DURATION_SLOW};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// The bookmark button's pop when a folder is bookmarked.
pub(crate) const POP_ADD: Duration = DURATION_SLOW;
/// The button's quick shrink-and-fade when a bookmark is removed.
pub(crate) const POP_REMOVE: Duration = DURATION_REVEAL;
/// The icon's flight from the button to the sidebar, and the whole animation.
pub(crate) const TRAVEL: Duration = Duration::from_millis(450);
/// The new sidebar row begins to appear this far into the flight.
const ROW_START: Duration = Duration::from_millis(250);
const ROW_ENTRANCE: Duration = Duration::from_millis(200);
const ROW_SLIDE: f32 = 14.0;
const ARC_HEIGHT: f32 = 28.0;

pub(crate) struct BookmarkMotion {
    /// The folder that was bookmarked or unbookmarked.
    pub(crate) path: PathBuf,
    pub(crate) added: bool,
    /// Counts every toggle, so each one is a distinct animation.
    pub(crate) toggle: u64,
    pub(crate) started: Instant,
    /// Time since `started` at the last frame, set by `sample`.
    pub(crate) elapsed: Duration,
}

/// Where the flying icon is, as fractions of the way from start to end plus its
/// look. `lift` is the arc's upward offset in pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Flight {
    pub(crate) along: f32,
    pub(crate) lift: f32,
    pub(crate) scale: f32,
    pub(crate) opacity: f32,
}

impl BookmarkMotion {
    pub(crate) fn new(path: PathBuf, added: bool, toggle: u64, started: Instant) -> Self {
        Self {
            path,
            added,
            toggle,
            started,
            elapsed: Duration::ZERO,
        }
    }

    pub(crate) fn duration(&self) -> Duration {
        if self.added {
            TRAVEL
        } else {
            POP_REMOVE
        }
    }

    /// Updates `elapsed` and reports whether the animation is still running.
    pub(crate) fn sample(&mut self, now: Instant) -> bool {
        self.elapsed = now.saturating_duration_since(self.started);
        self.elapsed < self.duration()
    }

    /// Button icon `(scale, opacity)`.
    pub(crate) fn pop(&self) -> (f32, f32) {
        if self.added {
            let p = fraction(self.elapsed, POP_ADD);
            let scale = if p < 0.4 {
                1.0 + 0.3 * ease_out_cubic(p / 0.4)
            } else {
                1.3 - 0.3 * ease_out_cubic((p - 0.4) / 0.6)
            };
            (scale, 1.0)
        } else {
            let eased = ease_out_cubic(fraction(self.elapsed, POP_REMOVE));
            (0.75 + 0.25 * eased, 0.35 + 0.65 * eased)
        }
    }

    /// The icon travelling to the sidebar. Only a bookmark being added flies.
    pub(crate) fn flight(&self) -> Option<Flight> {
        if !self.added {
            return None;
        }
        let linear = fraction(self.elapsed, TRAVEL);
        let along = ease_out_cubic(linear);
        Some(Flight {
            along,
            lift: (linear * std::f32::consts::PI).sin() * ARC_HEIGHT,
            scale: 1.0 - 0.45 * along,
            opacity: if linear < 0.75 {
                1.0
            } else {
                1.0 - (linear - 0.75) / 0.25
            },
        })
    }

    /// The new sidebar row `(opacity, horizontal offset)`.
    pub(crate) fn row_entrance(&self) -> (f32, f32) {
        let p = ease_out_cubic(fraction(
            self.elapsed.saturating_sub(ROW_START),
            ROW_ENTRANCE,
        ));
        (p, -(1.0 - p) * ROW_SLIDE)
    }
}

fn fraction(elapsed: Duration, total: Duration) -> f32 {
    (elapsed.as_secs_f32() / total.as_secs_f32()).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn motion(added: bool) -> BookmarkMotion {
        BookmarkMotion::new(PathBuf::from(r"C:\x"), added, 1, Instant::now())
    }

    fn at(m: &mut BookmarkMotion, ms: u64) -> bool {
        let now = m.started + Duration::from_millis(ms);
        m.sample(now)
    }

    #[test]
    fn add_runs_for_the_travel_duration_then_expires() {
        let mut m = motion(true);
        assert!(at(&mut m, 0));
        assert!(at(&mut m, 449));
        assert!(!at(&mut m, 450));
    }

    #[test]
    fn remove_is_short() {
        let mut m = motion(false);
        assert!(at(&mut m, 149));
        assert!(!at(&mut m, 150));
        assert!(m.flight().is_none());
    }

    #[test]
    fn pop_overshoots_and_settles() {
        let mut m = motion(true);
        at(&mut m, 0);
        assert!((m.pop().0 - 1.0).abs() < 1e-3);
        at(&mut m, 112);
        assert!((m.pop().0 - 1.3).abs() < 1e-2);
        at(&mut m, 280);
        assert!((m.pop().0 - 1.0).abs() < 1e-3);
    }

    #[test]
    fn flight_goes_from_start_to_a_faded_end() {
        let mut m = motion(true);
        at(&mut m, 0);
        let start = m.flight().unwrap();
        assert_eq!((start.along, start.opacity, start.scale), (0.0, 1.0, 1.0));
        at(&mut m, 450);
        let end = m.flight().unwrap();
        assert!((end.along - 1.0).abs() < 1e-5 && end.opacity < 1e-5 && end.scale < 0.6);
        assert!(end.lift.abs() < 1e-3);
    }

    #[test]
    fn row_waits_then_enters() {
        let mut m = motion(true);
        at(&mut m, 100);
        assert_eq!(m.row_entrance().0, 0.0);
        at(&mut m, 450);
        assert_eq!(m.row_entrance(), (1.0, 0.0));
    }
}

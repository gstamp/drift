//! The time source for interaction timers, and the timer rules themselves.
//!
//! The app reads time through [`Clock`]. The rules below take `now` as an
//! argument, so a test can advance a [`FakeClock`] past a timeout and check
//! the transition without sleeping.

#[cfg(test)]
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Source of monotonic time for timed behaviour.
pub trait Clock: Send + Sync {
    fn now(&self) -> Instant;
}

/// The real clock. The app uses this.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }
}

/// A clock that moves only when a test advances it.
#[cfg(test)]
pub struct FakeClock {
    base: Instant,
    offset: Mutex<Duration>,
}

#[cfg(test)]
impl FakeClock {
    pub fn new() -> Self {
        Self {
            base: Instant::now(),
            offset: Mutex::new(Duration::ZERO),
        }
    }

    pub fn advance(&self, by: Duration) {
        *self.offset.lock().unwrap() += by;
    }
}

#[cfg(test)]
impl Clock for FakeClock {
    fn now(&self) -> Instant {
        self.base + *self.offset.lock().unwrap()
    }
}

/// The type-to-select buffer restarts after this much idle time.
pub const TYPE_SELECT_TIMEOUT: Duration = Duration::from_secs(1);
/// A search result that is still scanning is treated as stale after this long.
pub const SEARCH_STALE_AFTER: Duration = Duration::from_millis(500);
/// How often the system theme is checked while the scheme follows the system.
pub const SYSTEM_THEME_POLL_INTERVAL: Duration = Duration::from_secs(1);
/// How often watched folders are checked for changes made outside Drift.
pub const DIRECTORY_POLL_INTERVAL: Duration = Duration::from_secs(1);

/// Whether the type-to-select buffer should restart before the next key.
pub fn type_select_expired(started: Option<Instant>, now: Instant) -> bool {
    started.is_none_or(|started| now.duration_since(started) > TYPE_SELECT_TIMEOUT)
}

/// Whether a scanning search result has waited long enough to be dropped.
pub fn search_results_stale(since: Option<Instant>, now: Instant) -> bool {
    since.is_some_and(|since| now.duration_since(since) >= SEARCH_STALE_AFTER)
}

/// Whether the system theme is due for a check.
pub fn theme_check_due(next: Instant, now: Instant) -> bool {
    now >= next
}

/// Whether watched folders are due for a poll.
pub fn directory_poll_due(next: Instant, now: Instant) -> bool {
    now >= next
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn type_select_buffer_restarts_only_after_the_timeout() {
        let clock = FakeClock::new();
        let started = clock.now();
        clock.advance(Duration::from_millis(999));
        assert!(!type_select_expired(Some(started), clock.now()));
        clock.advance(Duration::from_millis(2));
        assert!(type_select_expired(Some(started), clock.now()));
        assert!(type_select_expired(None, clock.now()));
    }

    #[test]
    fn stale_search_results_drop_after_half_a_second() {
        let clock = FakeClock::new();
        let since = clock.now();
        assert!(!search_results_stale(None, clock.now()));
        clock.advance(Duration::from_millis(499));
        assert!(!search_results_stale(Some(since), clock.now()));
        clock.advance(Duration::from_millis(1));
        assert!(search_results_stale(Some(since), clock.now()));
    }

    #[test]
    fn key_sequence_prefix_expires_with_the_clock() {
        use crate::commands::{shortcut_sequence_candidates, KEY_SEQUENCE_TIMEOUT};
        let clock = FakeClock::new();
        let started = clock.now();
        clock.advance(KEY_SEQUENCE_TIMEOUT - Duration::from_millis(1));
        let live = shortcut_sequence_candidates(Some(("g", started)), "d", clock.now());
        assert!(live.iter().any(|candidate| candidate == "g, d"));
        clock.advance(Duration::from_millis(2));
        let expired = shortcut_sequence_candidates(Some(("g", started)), "d", clock.now());
        assert!(!expired.iter().any(|candidate| candidate == "g, d"));
    }
}

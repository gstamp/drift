//! Raise the window a file drag rests on, as macOS does.
//!
//! Windows gives a background window no event while a drag rests on it: OLE
//! sends DragOver only when the pointer moves. A background watcher therefore
//! samples the cursor while any OLE drag is in progress — whether it started in
//! Drift, reached a Drift window, or belongs to two other applications — and
//! brings the top-level window under the pointer forward once the pointer has
//! rested on it for `RAISE_HOVER_DELAY`. Raising changes only the z-order: the
//! window comes forward without taking focus or activation.
//!
//! The capture window OLE uses while dragging is shared with non-file OLE
//! drags such as text or links, so those raise windows too. File drags from
//! any application use the same capture window, which is why the watcher does
//! not depend on hooks in Drift's own drag paths.

use std::time::{Duration, Instant};

/// How long a drag pointer must rest on a window before it comes forward.
/// Short enough to feel immediate, long enough that sweeping across windows
/// to reach one behind them does not raise the ones passed over.
#[cfg_attr(
    not(windows),
    allow(dead_code, reason = "used by the Windows watcher and tests")
)]
pub(crate) const RAISE_HOVER_DELAY: Duration = Duration::from_millis(600);

/// How often the watcher samples the cursor while a drag is active.
#[cfg(windows)]
const POLL_INTERVAL: Duration = Duration::from_millis(40);

/// How often the idle watcher checks whether an OLE drag has started.
#[cfg(windows)]
const IDLE_POLL_INTERVAL: Duration = Duration::from_millis(80);

/// Tracks which window the drag pointer rests on and for how long.
#[derive(Default)]
#[cfg_attr(
    not(windows),
    allow(dead_code, reason = "used by the Windows watcher and tests")
)]
pub(crate) struct HoverTracker {
    candidate: Option<usize>,
    since: Option<Instant>,
    raised: bool,
}

#[cfg_attr(
    not(windows),
    allow(dead_code, reason = "used by the Windows watcher and tests")
)]
impl HoverTracker {
    /// Record the window under the cursor at `now`. Returns the window once it
    /// has rested there for `delay`, once per rest; moving to another window,
    /// or leaving all windows, starts over.
    pub(crate) fn observe(
        &mut self,
        window: Option<usize>,
        now: Instant,
        delay: Duration,
    ) -> Option<usize> {
        match (window, self.candidate) {
            (Some(window), Some(current)) if window == current => {
                if self.raised {
                    return None;
                }
                let rested = self
                    .since
                    .is_some_and(|since| now.saturating_duration_since(since) >= delay);
                if rested {
                    self.raised = true;
                    Some(window)
                } else {
                    None
                }
            }
            (Some(window), _) => {
                self.candidate = Some(window);
                self.since = Some(now);
                self.raised = false;
                None
            }
            (None, _) => {
                self.reset();
                None
            }
        }
    }

    fn reset(&mut self) {
        self.candidate = None;
        self.since = None;
        self.raised = false;
    }
}

#[cfg(windows)]
mod watcher {
    use super::*;
    use crate::platform::win32::window_raise;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::{self, SyncSender};

    static INSTALLED: AtomicBool = AtomicBool::new(false);
    static INSTALL_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// Start the background watcher that raises the window under a resting
    /// drag. Runs for the life of the process; safe to call more than once.
    pub(crate) fn install() {
        let _guard = INSTALL_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if INSTALLED.swap(true, Ordering::AcqRel) {
            return;
        }
        // One bounded request slot feeds a dedicated raiser thread. A target
        // that is slow to answer blocks only that thread, and further rests
        // are dropped instead of piling up blocked threads behind it.
        let (raiser, requests) = mpsc::sync_channel::<usize>(1);
        let worker = std::thread::Builder::new()
            .name("drift-raise-target".into())
            .spawn(move || {
                for window in requests {
                    let _ = window_raise::raise_without_activating(window);
                }
            });
        if let Err(error) = worker {
            INSTALLED.store(false, Ordering::Release);
            report_start_failure(&error);
            return;
        }
        let spawned = std::thread::Builder::new()
            .name("drift-raise-window".into())
            .spawn(move || watch(raiser));
        if let Err(error) = spawned {
            // The failed spawn drops the sender, so the raiser exits too.
            INSTALLED.store(false, Ordering::Release);
            report_start_failure(&error);
        }
    }

    fn report_start_failure(error: &std::io::Error) {
        let _ = crate::crash_log::record_failure(&format!(
            "Could not start the drag window raiser: {error}"
        ));
    }

    fn watch(raiser: SyncSender<usize>) {
        let mut tracker = HoverTracker::default();
        loop {
            if window_raise::ole_drag_in_progress() {
                let now = Instant::now();
                let target = window_raise::cursor_position()
                    .and_then(|(x, y)| window_raise::raise_target_at(x, y));
                if let Some(window) = tracker.observe(target, now, RAISE_HOVER_DELAY) {
                    // A full channel means a previous raise is still waiting
                    // on a busy target; drop this rest rather than piling up
                    // behind it.
                    let _ = raiser.try_send(window);
                }
                std::thread::sleep(POLL_INTERVAL);
            } else {
                tracker.reset();
                std::thread::sleep(IDLE_POLL_INTERVAL);
            }
        }
    }
}

#[cfg(windows)]
pub(crate) use self::watcher::install;

/// Start the background watcher on Windows; a no-op elsewhere.
#[cfg(not(windows))]
pub(crate) fn install() {}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOW_A: usize = 11;
    const WINDOW_B: usize = 22;

    fn at(base: Instant, ms: u64) -> Instant {
        base + Duration::from_millis(ms)
    }

    #[test]
    fn a_window_raises_once_after_resting_for_the_delay() {
        let base = Instant::now();
        let delay = RAISE_HOVER_DELAY;
        let mut tracker = HoverTracker::default();
        assert_eq!(tracker.observe(Some(WINDOW_A), at(base, 0), delay), None);
        assert_eq!(tracker.observe(Some(WINDOW_A), at(base, 599), delay), None);
        assert_eq!(
            tracker.observe(Some(WINDOW_A), at(base, 600), delay),
            Some(WINDOW_A)
        );
        assert_eq!(
            tracker.observe(Some(WINDOW_A), at(base, 5_000), delay),
            None,
            "staying on the raised window must not raise it again"
        );
    }

    #[test]
    fn moving_between_windows_restarts_the_hover_clock() {
        let base = Instant::now();
        let delay = RAISE_HOVER_DELAY;
        let mut tracker = HoverTracker::default();
        assert_eq!(tracker.observe(Some(WINDOW_A), at(base, 0), delay), None);
        assert_eq!(tracker.observe(Some(WINDOW_B), at(base, 300), delay), None);
        assert_eq!(
            tracker.observe(Some(WINDOW_B), at(base, 800), delay),
            None,
            "only 500 ms on the second window"
        );
        assert_eq!(
            tracker.observe(Some(WINDOW_B), at(base, 900), delay),
            Some(WINDOW_B)
        );
    }

    #[test]
    fn leaving_every_window_clears_the_hover_progress() {
        let base = Instant::now();
        let delay = RAISE_HOVER_DELAY;
        let mut tracker = HoverTracker::default();
        assert_eq!(tracker.observe(Some(WINDOW_A), at(base, 0), delay), None);
        assert_eq!(tracker.observe(None, at(base, 500), delay), None);
        assert_eq!(tracker.observe(Some(WINDOW_A), at(base, 600), delay), None);
        assert_eq!(
            tracker.observe(Some(WINDOW_A), at(base, 1_199), delay),
            None
        );
        assert_eq!(
            tracker.observe(Some(WINDOW_A), at(base, 1_200), delay),
            Some(WINDOW_A)
        );
    }
}

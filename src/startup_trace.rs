//! Opt-in startup timing for measuring the path to the first listing.
//!
//! Set `DRIFT_TRACE_STARTUP=1` and each run writes its marks to
//! `%TEMP%\drift-startup-trace.log`, replacing the previous run's file. The
//! file is used instead of stderr because release builds use the Windows
//! subsystem, where stderr is not visible. With the variable unset, every
//! call is a single cached check and writes nothing.

use std::fs::File;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use std::time::Instant;

struct Trace {
    start: Instant,
    path: PathBuf,
}

static TRACE: OnceLock<Option<Trace>> = OnceLock::new();
static FIRST_LISTING_MARKED: AtomicBool = AtomicBool::new(false);

fn trace() -> Option<&'static Trace> {
    TRACE
        .get_or_init(|| {
            (std::env::var_os("DRIFT_TRACE_STARTUP").is_some_and(|value| value == "1")).then(|| {
                Trace {
                    start: Instant::now(),
                    path: std::env::temp_dir().join("drift-startup-trace.log"),
                }
            })
        })
        .as_ref()
}

/// Whether startup tracing is on for this process.
pub fn enabled() -> bool {
    trace().is_some()
}

/// Records `label` with the milliseconds elapsed since process start. The
/// first mark of a run starts a new trace file.
pub fn mark(label: &str) {
    let Some(trace) = trace() else {
        return;
    };
    let elapsed_ms = trace.start.elapsed().as_secs_f64() * 1000.0;
    let line = format!("{elapsed_ms:>10.2} ms  {label}\n");
    let file = if label == "process_start" {
        File::create(&trace.path)
    } else {
        std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(&trace.path)
    };
    if let Ok(mut file) = file {
        let _ = file.write_all(line.as_bytes());
    }
}

/// Marks `first_listing` the first time `ready` returns true. `ready` is only
/// called while tracing is on and the mark has not been recorded yet.
pub fn first_listing(ready: impl FnOnce() -> bool) {
    if !enabled() || FIRST_LISTING_MARKED.load(Ordering::Relaxed) {
        return;
    }
    if ready() {
        FIRST_LISTING_MARKED.store(true, Ordering::Relaxed);
        mark("first_listing");
    }
}

static FRAME_TRACE: OnceLock<Option<PathBuf>> = OnceLock::new();

fn frame_trace() -> Option<&'static PathBuf> {
    FRAME_TRACE
        .get_or_init(|| {
            (std::env::var_os("DRIFT_TRACE_FRAMES").is_some_and(|value| value == "1"))
                .then(|| std::env::temp_dir().join("drift-frame-trace.log"))
        })
        .as_ref()
}

/// Times one frame from creation to drop, for `DRIFT_TRACE_FRAMES=1`. Each frame
/// appends `start_ms duration_ms` to `%TEMP%\drift-frame-trace.log`, and the
/// first frame of a run replaces the previous file. With the variable unset the
/// guard holds nothing and records nothing.
pub struct FrameGuard {
    frame: Option<(PathBuf, Instant, f64, bool)>,
}

static FRAME_FILE_STARTED: AtomicBool = AtomicBool::new(false);

impl Drop for FrameGuard {
    fn drop(&mut self) {
        let Some((path, started, since_start_ms, first)) = self.frame.take() else {
            return;
        };
        let duration_ms = started.elapsed().as_secs_f64() * 1000.0;
        let line = format!("{since_start_ms:.3} {duration_ms:.3}\n");
        let file = if first {
            File::create(&path)
        } else {
            std::fs::OpenOptions::new().append(true).open(&path)
        };
        if let Ok(mut file) = file {
            let _ = file.write_all(line.as_bytes());
        }
    }
}

/// Starts timing a frame. Hold the guard for the length of the frame.
pub fn frame() -> FrameGuard {
    let Some(path) = frame_trace() else {
        return FrameGuard { frame: None };
    };
    let since_start_ms = trace()
        .map(|trace| trace.start.elapsed().as_secs_f64() * 1000.0)
        .unwrap_or(0.0);
    let first = !FRAME_FILE_STARTED.swap(true, Ordering::Relaxed);
    FrameGuard {
        frame: Some((path.clone(), Instant::now(), since_start_ms, first)),
    }
}

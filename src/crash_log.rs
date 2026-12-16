//! Crash reports for the Windows-subsystem build, where a panic otherwise
//! leaves no trace because stderr is not attached to anything.
//!
//! Every panic writes one text file to `%LOCALAPPDATA%\Drift\crash-logs`,
//! falling back to `%TEMP%` when that variable is missing. The folder is
//! created only when a panic happens, so normal startup does no extra work.
//! The newest `KEEP_REPORTS` reports are kept.

use std::fs;
use std::io::{self, Write};
use std::panic::{self, PanicHookInfo};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const KEEP_REPORTS: usize = 20;
const FILE_PREFIX: &str = "crash-";
const FILE_EXTENSION: &str = "txt";

/// Installs the panic hook. Call once, first thing in `main`. The previous
/// hook still runs afterwards.
pub fn install() {
    let previous = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        let report = render_report(info);
        let _ = write_report(&crash_dir(), unix_seconds(), &report);
        previous(info);
    }));
}

/// `%LOCALAPPDATA%\Drift\crash-logs`. Local rather than roaming, because the
/// reports describe this machine and can be large.
pub fn crash_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("Drift")
        .join("crash-logs")
}

/// Writes a report for a failure that is not a panic, such as a window that
/// cannot open. Returns the path when the report was written.
pub fn record_failure(message: &str) -> Option<PathBuf> {
    let text = format!(
        "Drift {version} on {os}\nunix time: {seconds}\nmessage: {message}\n",
        version = env!("CARGO_PKG_VERSION"),
        os = std::env::consts::OS,
        seconds = unix_seconds(),
    );
    write_report(&crash_dir(), unix_seconds(), &text).ok()
}

fn render_report(info: &PanicHookInfo<'_>) -> String {
    let payload = info.payload();
    let message = if let Some(text) = payload.downcast_ref::<&str>() {
        (*text).to_string()
    } else if let Some(text) = payload.downcast_ref::<String>() {
        text.clone()
    } else {
        "non-text panic payload".to_string()
    };
    let location = info.location().map_or_else(
        || "unknown location".to_string(),
        |location| {
            format!(
                "{}:{}:{}",
                location.file(),
                location.line(),
                location.column()
            )
        },
    );
    let thread = std::thread::current()
        .name()
        .unwrap_or("unnamed thread")
        .to_string();
    let backtrace = std::backtrace::Backtrace::force_capture();
    format!(
        "Drift {version} on {os}\n\
         unix time: {seconds}\n\
         thread: {thread}\n\
         location: {location}\n\
         message: {message}\n\n\
         backtrace:\n{backtrace}\n",
        version = env!("CARGO_PKG_VERSION"),
        os = std::env::consts::OS,
        seconds = unix_seconds(),
    )
}

/// Writes one report into `dir` and keeps only the newest reports there.
fn write_report(dir: &Path, seconds: u64, text: &str) -> io::Result<PathBuf> {
    fs::create_dir_all(dir)?;
    let path = dir.join(format!(
        "{FILE_PREFIX}{seconds}-{}.{FILE_EXTENSION}",
        std::process::id()
    ));
    let mut file = fs::File::create(&path)?;
    file.write_all(text.as_bytes())?;
    prune(dir);
    Ok(path)
}

fn prune(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut reports: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| is_report(path))
        .collect();
    // File names start with the Unix time, so name order is age order.
    reports.sort();
    let excess = reports.len().saturating_sub(KEEP_REPORTS);
    for old in reports.into_iter().take(excess) {
        let _ = fs::remove_file(old);
    }
}

fn is_report(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with(FILE_PREFIX) && name.ends_with(".txt"))
}

fn unix_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHILD_ENV: &str = "DRIFT_CRASH_LOG_TEST_CHILD";
    const BASE_SECONDS: u64 = 1_700_000_000;

    fn scratch_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "drift-crash-log-tests-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    fn file_names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn report_file_holds_the_text_it_was_given() {
        let dir = scratch_dir("written");
        let path = write_report(&dir, BASE_SECONDS, "message: boom\n").unwrap();
        assert!(path.starts_with(&dir));
        assert_eq!(fs::read_to_string(&path).unwrap(), "message: boom\n");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn only_the_newest_reports_are_kept_and_other_files_are_left_alone() {
        let dir = scratch_dir("pruned");
        let total = KEEP_REPORTS as u64 + 5;
        for offset in 0..total {
            write_report(&dir, BASE_SECONDS + offset, "report").unwrap();
        }
        fs::write(dir.join("notes.txt"), "keep me").unwrap();

        let names = file_names(&dir);
        let reports: Vec<&String> = names
            .iter()
            .filter(|name| name.starts_with(FILE_PREFIX))
            .collect();
        assert_eq!(reports.len(), KEEP_REPORTS);
        assert!(names.contains(&"notes.txt".to_string()));
        let oldest_removed = format!("{FILE_PREFIX}{BASE_SECONDS}-");
        assert!(reports
            .iter()
            .all(|name| !name.starts_with(&oldest_removed)));
        let newest_kept = format!("{FILE_PREFIX}{}-", BASE_SECONDS + total - 1);
        assert!(reports.iter().any(|name| name.starts_with(&newest_kept)));
        fs::remove_dir_all(&dir).unwrap();
    }

    /// Runs the test binary again as a child that panics after `install`, then
    /// checks that the child wrote a report. A panic in this process would
    /// fail the test instead, so the child keeps the hook out of the test run.
    #[test]
    fn panic_writes_a_report() {
        if std::env::var_os(CHILD_ENV).is_some() {
            install();
            panic!("crash log test panic");
        }

        let base = scratch_dir("panic");
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "crash_log::tests::panic_writes_a_report",
                "--exact",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(CHILD_ENV, "1")
            .env("LOCALAPPDATA", &base)
            // Keep the child's panic message and harness output out of this run.
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(!status.success(), "the child was meant to panic");

        let dir = base.join("Drift").join("crash-logs");
        let names = file_names(&dir);
        assert_eq!(names.len(), 1, "expected one report, found {names:?}");
        let text = fs::read_to_string(dir.join(&names[0])).unwrap();
        assert!(text.contains("message: crash log test panic"), "{text}");
        assert!(text.contains("location: "), "{text}");
        assert!(
            text.contains("thread: crash_log::tests::panic_writes_a_report"),
            "{text}"
        );
        fs::remove_dir_all(&base).unwrap();
    }
}

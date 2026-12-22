//! Completed-operation evidence and explicit, bounded transfer retries.
use crate::fs::{OperationReport, TransferMode};
use crate::rename::RenameCommitReport;
use std::path::PathBuf;

#[derive(Clone, Hash)]
pub(crate) enum TransferDestination {
    Folder(PathBuf),
    SourceParents,
    /// A folder on a phone or camera.
    Portable(crate::portable_devices::PortableItemRef),
}

#[derive(Clone)]
pub(crate) struct TransferRetry {
    pub paths: Vec<PathBuf>,
    /// Device items still to copy off a phone or camera.
    pub portable_sources: Vec<crate::portable_transfer::PortableSource>,
    pub destination: TransferDestination,
    pub mode: TransferMode,
    /// Conflict answers from the original within-device run, reused by Retry.
    pub conflict_resolution: Option<crate::fs::ConflictResolution>,
    pub pending_generation: Option<u64>,
}

#[derive(Clone)]
pub(crate) struct OperationDetails {
    pub summary: String,
    pub lines: Vec<String>,
    pub retry: Option<TransferRetry>,
}

impl OperationDetails {
    pub fn from_report(
        report: &OperationReport,
        verb: &str,
        retry: Option<TransferRetry>,
    ) -> Option<Self> {
        if report.failures.is_empty()
            && report.operation_error.is_none()
            && report.skipped == 0
            && report.cancelled_items == 0
            && !report.cancelled
            && report.retry_paths.is_empty()
        {
            return None;
        }
        let mut lines = report.failures.clone();
        lines.extend(report.failure_details.iter().cloned());
        if let Some(error) = &report.operation_error {
            lines.push(error.clone());
        }
        let portable_retry = retry
            .as_ref()
            .map_or(&[][..], |retry| retry.portable_sources.as_slice());
        if !report.retry_paths.is_empty() || !portable_retry.is_empty() {
            lines.push("Not completed:".into());
            lines.extend(portable_retry.iter().map(|item| item.item.display_path()));
            lines.extend(
                report
                    .retry_paths
                    .iter()
                    .map(|path| path.display().to_string()),
            );
        }
        Some(Self {
            summary: report.message(verb),
            lines,
            retry: retry.filter(|request| {
                !request.paths.is_empty() || !request.portable_sources.is_empty()
            }),
        })
    }

    pub fn from_rename(report: &RenameCommitReport) -> Option<Self> {
        if report.failures.is_empty() {
            return None;
        }
        let mut lines = report.failures.clone();
        lines.push(format!("Restored original names: {}", report.rolled_back));
        lines.extend(
            report
                .restored_paths
                .iter()
                .map(|path| path.display().to_string()),
        );
        if !report.not_attempted_paths.is_empty() {
            lines.push("Not attempted:".into());
            lines.extend(
                report
                    .not_attempted_paths
                    .iter()
                    .map(|path| path.display().to_string()),
            );
        }
        if !report.completed_paths.is_empty() {
            lines.push("Still renamed (rollback could not restore these items):".into());
            lines.extend(
                report
                    .completed_paths
                    .iter()
                    .map(|path| path.display().to_string()),
            );
        }
        Some(Self {
            summary: format!(
                "Batch rename: {} restored, {} still renamed, {} not attempted, {} error(s)",
                report.rolled_back,
                report.completed,
                report.not_attempted_paths.len(),
                report.failures.len()
            ),
            lines,
            retry: None,
        })
    }

    pub fn text(&self) -> String {
        std::iter::once(self.summary.as_str())
            .chain(self.lines.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// The lines as the results dialog shows them: one problem per failure
    /// line, then each titled list ("Not completed:" and the like).
    pub(crate) fn sections(&self) -> (Vec<Problem>, Vec<(String, Vec<String>)>) {
        let mut problems = Vec::new();
        let mut lists: Vec<(String, Vec<String>)> = Vec::new();
        for line in &self.lines {
            if let Some(title) = line.strip_suffix(':').filter(|title| !title.contains(": ")) {
                lists.push((title.to_string(), Vec::new()));
            } else if let Some((_, entries)) = lists.last_mut() {
                entries.push(line.clone());
            } else {
                problems.push(Problem::parse(line));
            }
        }
        (problems, lists)
    }
}

/// One failure, split into the item it is about and a plain reason.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Problem {
    /// The item the failure names, when the line starts with a path.
    pub path: Option<PathBuf>,
    pub name: String,
    pub folder: Option<String>,
    pub reason: String,
}

impl Problem {
    /// Reads "C:\dir\item: reason" and the forms that put words before the
    /// path, such as "Could not open C:\dir\item: reason". When a line names
    /// several paths, the last one before a reason wins, so a delete that
    /// failed inside a folder ("C:\dir: could not delete C:\dir\locked.log:
    /// reason") names the file that stopped it, not the folder asked for.
    pub(crate) fn parse(line: &str) -> Self {
        let found = line
            .match_indices(": ")
            .filter_map(|(at, _)| {
                let head = &line[..at];
                let item = &head[last_path_start(head)?..];
                (!item.contains(": ")).then(|| (item, &line[at + 2..]))
            })
            .last();
        let Some((item, reason)) = found else {
            return Self {
                path: None,
                name: String::new(),
                folder: None,
                reason: plain_reason(line),
            };
        };
        let path = PathBuf::from(item);
        Self {
            name: path.file_name().map_or_else(
                || item.to_string(),
                |name| name.to_string_lossy().into_owned(),
            ),
            folder: path
                .parent()
                .filter(|parent| parent.file_name().is_some() || parent.parent().is_none())
                .map(|parent| parent.display().to_string()),
            reason: plain_reason(reason),
            path: Some(path),
        }
    }
}

/// Where the last absolute path in `text` starts: a drive ("C:\") or a
/// share ("\\server"), at the start or after a space.
fn last_path_start(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    (0..bytes.len()).rev().find(|&at| {
        let starts_word = at == 0 || bytes[at - 1] == b' ';
        let drive = bytes[at].is_ascii_alphabetic()
            && bytes.get(at + 1) == Some(&b':')
            && bytes.get(at + 2) == Some(&b'\\');
        let share = bytes[at] == b'\\' && bytes.get(at + 1) == Some(&b'\\');
        starts_word && (drive || share)
    })
}

/// "The process cannot access the file because it is being used by another
/// process. (os error 32)" -> "Another app is using this file". Other errors
/// lose only the error number, which the copied report keeps. The Shell
/// reports the same codes as HRESULTs, "(0x80070020)".
fn plain_reason(reason: &str) -> String {
    let (text, code) = if let Some((text, code)) = reason.rsplit_once(" (os error ") {
        (text, code.trim_end_matches(')').parse::<u32>().ok())
    } else if let Some((text, code)) = reason.rsplit_once(" (0x") {
        let hresult = u32::from_str_radix(code.trim_end_matches(')'), 16).ok();
        // FACILITY_WIN32 carries a Windows error code in its low word.
        (
            text,
            hresult
                .filter(|hresult| hresult >> 16 == 0x8007)
                .map(|hresult| hresult & 0xffff),
        )
    } else {
        (reason, None)
    };
    let text = match code {
        Some(32) => "Another app is using this file",
        Some(33) => "Another app has locked part of this file",
        _ => text.trim().trim_end_matches('.'),
    };
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

#[cfg(windows)]
pub(crate) fn confirmation_flags() -> u32 {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        MB_DEFBUTTON2, MB_ICONWARNING, MB_YESNOCANCEL,
    };
    MB_YESNOCANCEL | MB_ICONWARNING | MB_DEFBUTTON2
}

#[cfg(test)]
mod tests {
    use super::{OperationDetails, Problem};
    use std::path::PathBuf;

    #[test]
    fn a_locked_file_inside_a_deleted_folder_is_the_problem_shown() {
        let problem = Problem::parse(
            r"C:\work\small: could not delete C:\work\small\held.log: The process cannot access the file because it is being used by another process. (os error 32)",
        );
        assert_eq!(problem.path, Some(PathBuf::from(r"C:\work\small\held.log")));
        assert_eq!(problem.name, "held.log");
        assert_eq!(problem.folder.as_deref(), Some(r"C:\work\small"));
        assert_eq!(problem.reason, "Another app is using this file");
    }

    #[test]
    fn other_reasons_read_as_sentences_without_the_error_number() {
        let problem = Problem::parse(r"C:\work\a.txt: Access is denied. (os error 5)");
        assert_eq!(problem.name, "a.txt");
        assert_eq!(problem.reason, "Access is denied");
        let unavailable =
            Problem::parse(r"\\server\share\b.txt: item was unavailable before deletion");
        assert_eq!(unavailable.name, "b.txt");
        assert_eq!(unavailable.reason, "Item was unavailable before deletion");
        let shell = Problem::parse(
            r"Could not open C:\work\Glen Files\c.txt: The system cannot find the file specified. (0x80070002)",
        );
        assert_eq!(shell.path, Some(PathBuf::from(r"C:\work\Glen Files\c.txt")));
        assert_eq!(shell.reason, "The system cannot find the file specified");
        let shell_locked = Problem::parse(r"C:\work\d.txt: Windows shell copy failed (0x80070020)");
        assert_eq!(shell_locked.reason, "Another app is using this file");
        let general = Problem::parse("Windows reported an error");
        assert_eq!(general.path, None);
        assert_eq!(general.reason, "Windows reported an error");
    }

    #[test]
    fn titled_lists_follow_the_problems() {
        let details = OperationDetails {
            summary: String::new(),
            lines: vec![
                r"C:\a: Access is denied. (os error 5)".into(),
                "Not completed:".into(),
                r"C:\a".into(),
                r"C:\b".into(),
            ],
            retry: None,
        };
        let (problems, lists) = details.sections();
        assert_eq!(problems.len(), 1);
        assert_eq!(
            lists,
            vec![(
                "Not completed".to_string(),
                vec![r"C:\a".into(), r"C:\b".into()]
            )]
        );
    }
}

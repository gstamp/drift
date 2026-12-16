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
}

pub(crate) fn permanent_delete_title(paths: &[PathBuf]) -> String {
    if paths.len() == 1 {
        let is_dir = std::fs::symlink_metadata(&paths[0]).is_ok_and(|metadata| metadata.is_dir());
        if is_dir {
            "Delete Folder".into()
        } else {
            "Delete File".into()
        }
    } else {
        "Delete Multiple Items".into()
    }
}

pub(crate) fn permanent_delete_detail(paths: &[PathBuf]) -> String {
    if paths.len() == 1 {
        single_item_delete_detail(&paths[0])
    } else {
        format!(
            "Are you sure you want to permanently delete these {} items?",
            paths.len()
        )
    }
}

fn single_item_delete_detail(path: &PathBuf) -> String {
    let name = path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    );
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() => {
            let created = metadata.created().ok().map_or_else(
                || "unknown".into(),
                |time| crate::fs::format_modified(time).0,
            );
            format!(
                "Are you sure you want to permanently delete this folder?\n\n{name}\nDate created: {created}"
            )
        }
        Ok(metadata) => {
            let modified = metadata.modified().ok().map_or_else(
                || "unknown".into(),
                |time| crate::fs::format_modified(time).0,
            );
            format!(
                "Are you sure you want to permanently delete this file?\n\n{name}\nSize: {} bytes\nDate modified: {modified}",
                metadata.len()
            )
        }
        Err(_) => format!("Are you sure you want to permanently delete this file?\n\n{name}"),
    }
}

#[cfg(windows)]
pub(crate) fn permanent_delete_confirmation_flags() -> u32 {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONWARNING, MB_YESNO};
    MB_YESNO | MB_ICONWARNING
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
    use super::*;
    #[test]
    fn permanent_confirmation_uses_expected_title_wording_and_yes_default() {
        let dir = crate::test_support::TestPath::new(
            std::env::temp_dir().join("drift-permanent-dialog-test"),
        );
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("dialog-fixture.txt");
        std::fs::write(&file, "fixture").unwrap();
        let folder = dir.join("fixture folder");
        std::fs::create_dir_all(&folder).unwrap();

        assert_eq!(
            permanent_delete_title(std::slice::from_ref(&file)),
            "Delete File"
        );
        let file_detail = permanent_delete_detail(std::slice::from_ref(&file));
        assert!(file_detail.contains("Are you sure you want to permanently delete this file?"));
        assert!(file_detail.contains("dialog-fixture.txt"));
        assert!(file_detail.contains("Size:"));
        assert!(file_detail.contains("Date modified:"));

        assert_eq!(
            permanent_delete_title(std::slice::from_ref(&folder)),
            "Delete Folder"
        );
        let folder_detail = permanent_delete_detail(std::slice::from_ref(&folder));
        assert!(folder_detail.contains("Are you sure you want to permanently delete this folder?"));
        assert!(folder_detail.contains("fixture folder"));
        assert!(folder_detail.contains("Date created:"));

        let both = vec![file.clone(), folder.clone()];
        assert_eq!(permanent_delete_title(&both), "Delete Multiple Items");
        let multi_detail = permanent_delete_detail(&both);
        assert!(multi_detail.contains("Are you sure you want to permanently delete these 2 items?"));

        #[cfg(windows)]
        {
            use windows_sys::Win32::UI::WindowsAndMessaging::{MB_DEFBUTTON1, MB_YESNO};
            assert_eq!(permanent_delete_confirmation_flags() & 0xf, MB_YESNO);
            assert_eq!(permanent_delete_confirmation_flags() & 0xf00, MB_DEFBUTTON1);
        }
    }
}

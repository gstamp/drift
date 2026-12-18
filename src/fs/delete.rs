//! Delete paths: shell preflight, recycle-bin deletes, and permanent deletes with
//! verification. Ordinary permanent deletes run on Drift's own engine in
//! `fast_delete`; Recycle Bin items and Shell paths keep the Shell.

use super::*;

#[cfg(windows)]
pub(super) enum DeletePreflight {
    Present,
    Missing,
    Error(String),
}

#[cfg(windows)]
pub(super) fn delete_preflight(path: &Path) -> DeletePreflight {
    match std::fs::symlink_metadata(path) {
        Ok(_) => DeletePreflight::Present,
        Err(error) if error.kind() == io::ErrorKind::NotFound => DeletePreflight::Missing,
        Err(error) => DeletePreflight::Error(error.to_string()),
    }
}

#[cfg(windows)]
pub(super) fn report_delete_not_started(
    report: &mut OperationReport,
    paths: &[PathBuf],
    preflight: &[DeletePreflight],
) {
    for (path, status) in paths.iter().zip(preflight) {
        match status {
            DeletePreflight::Present => {
                report
                    .failures
                    .push(format!("{}: deletion was not started", path.display()));
                report.retry_paths.push(path.clone());
            }
            DeletePreflight::Missing => report.failures.push(format!(
                "{}: item was unavailable before deletion",
                path.display()
            )),
            DeletePreflight::Error(error) => {
                report.failures.push(format!(
                    "{}: could not inspect item before deletion: {error}",
                    path.display()
                ));
                report.retry_paths.push(path.clone());
            }
        }
    }
}

#[cfg(windows)]
pub(super) fn delete_paths_with_shell(paths: &[PathBuf], allow_undo: bool) -> OperationReport {
    use windows::core::{GUID, PCWSTR};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::UI::Shell::{
        IFileOperation, IShellItem, SHCreateItemFromParsingName, FILEOPERATION_FLAGS,
        FOFX_ADDUNDORECORD, FOF_ALLOWUNDO, FOF_NOCONFIRMATION,
    };

    const CLSID_FILE_OPERATION: GUID = GUID::from_u128(0x3ad05575_8857_4850_9277_11b85bdb8e09);
    const HRESULT_CANCELLED: i32 = 0x8007_04c7u32 as i32;
    fn shell_item(path: &Path) -> windows::core::Result<IShellItem> {
        let wide = windows_shell_path(path).map_err(path_error_to_windows)?;
        // SAFETY: wide is NUL-terminated and lives for the call. SHCreateItemFromParsingName returns an owned COM pointer.
        unsafe { SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None) }
    }
    let mut report = OperationReport::default();
    if paths.is_empty() {
        return report;
    }
    let preflight = paths
        .iter()
        .map(|path| delete_preflight(path))
        .collect::<Vec<_>>();

    // SAFETY: CoInitializeEx takes no pointers. Its HRESULT is checked with .ok(), and ComGuard balances the success case.
    let com_initialized = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok();
    if let Err(error) = com_initialized {
        report.operation_error = Some(format!("Could not initialize Windows Shell: {error}"));
        report_delete_not_started(&mut report, paths, &preflight);
        return report;
    }
    struct ComGuard;
    impl Drop for ComGuard {
        fn drop(&mut self) {
            // SAFETY: This CoUninitialize balances the successful CoInitializeEx above, on the same thread.
            unsafe { CoUninitialize() };
        }
    }
    let _com = ComGuard;

    let operation: IFileOperation =
        // SAFETY: CLSID_FILE_OPERATION is a constant and CLSCTX_ALL takes no pointers. The result is matched, and ComGuard balances the successful CoInitializeEx.
        match unsafe { CoCreateInstance(&CLSID_FILE_OPERATION, None, CLSCTX_ALL) } {
            Ok(operation) => operation,
            Err(error) => {
                report.operation_error =
                    Some(format!("Could not start Windows file operation: {error}"));
                report_delete_not_started(&mut report, paths, &preflight);
                return report;
            }
        };
    // A permanent delete was already confirmed by Drift, so the Shell must
    // not ask a second time.
    let undo_flags = if allow_undo {
        FOF_ALLOWUNDO.0 | FOFX_ADDUNDORECORD.0
    } else {
        FOF_NOCONFIRMATION.0
    };
    let silent_flag = if shell_progress::in_drift_job() {
        windows::Win32::UI::Shell::FOF_SILENT.0
    } else {
        0
    };
    let flags = undo_flags | silent_flag;
    // SAFETY: operation is a live IFileOperation, and the flag value is plain data.
    if let Err(error) = unsafe { operation.SetOperationFlags(FILEOPERATION_FLAGS(flags)) } {
        report.operation_error = Some(format!("Could not configure Windows deletion: {error}"));
        report_delete_not_started(&mut report, paths, &preflight);
        return report;
    }

    let mut queued = vec![false; paths.len()];
    let mut queue_failures = HashMap::new();
    for (index, path) in paths.iter().enumerate() {
        if !matches!(&preflight[index], DeletePreflight::Present) {
            continue;
        }
        let item = match shell_item(path) {
            Ok(item) => item,
            Err(error) => {
                queue_failures.insert(index, format!("Could not open shell item: {error}"));
                continue;
            }
        };
        // SAFETY: operation is live, and item is the shell item created above for this path. DeleteItem only queues it.
        match unsafe { operation.DeleteItem(&item, None) } {
            Ok(()) => queued[index] = true,
            Err(error) => {
                queue_failures.insert(index, format!("Could not queue deletion: {error}"));
            }
        }
    }

    let recycled = allow_undo.then(shell_progress::Recycled::default);
    // The Shell reports long paths; the request may use another spelling of
    // the same folder (an 8.3 name, a different case). Each parent still
    // exists afterwards, so compare through its canonical form.
    let canonical = |path: &Path| {
        let parent = std::fs::canonicalize(path.parent()?).ok()?;
        Some(parent.join(path.file_name()?))
    };
    let request_keys = if allow_undo {
        paths.iter().map(|path| canonical(path)).collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    let performed = if queued.iter().any(|queued| *queued) {
        shell_progress::perform(&operation, recycled.as_ref())
    } else {
        Ok(())
    };
    let aborted =
        // SAFETY: operation is live. GetAnyOperationsAborted takes no pointers and writes a plain result.
        unsafe { operation.GetAnyOperationsAborted() }.is_ok_and(|aborted| aborted.0 != 0);
    let canceled_hresult = performed
        .as_ref()
        .err()
        .is_some_and(|error| error.code().0 == HRESULT_CANCELLED);
    report.cancelled = aborted || canceled_hresult;

    for (index, path) in paths.iter().enumerate() {
        match &preflight[index] {
            DeletePreflight::Missing => {
                report.failures.push(format!(
                    "{}: item was unavailable before deletion",
                    path.display()
                ));
                continue;
            }
            DeletePreflight::Error(error) => {
                report.failures.push(format!(
                    "{}: could not inspect item before deletion: {error}",
                    path.display()
                ));
                report.retry_paths.push(path.clone());
                continue;
            }
            DeletePreflight::Present => {}
        }
        if let Some(error) = queue_failures.remove(&index) {
            report.failures.push(format!("{}: {error}", path.display()));
            report.retry_paths.push(path.clone());
            continue;
        }
        if !queued[index] {
            report
                .failures
                .push(format!("{}: deletion was not queued", path.display()));
            report.retry_paths.push(path.clone());
            continue;
        }
        let aborted = report.cancelled;
        record_delete_verification(
            &mut report,
            path,
            std::fs::symlink_metadata(path).map(|_| ()),
            aborted,
            "Windows deletion",
        );
    }
    if let Err(error) = performed {
        if error.code().0 != HRESULT_CANCELLED {
            report.operation_error = Some(format!("Windows deletion failed: {error}"));
        }
    }
    if let Some(recycled) = recycled {
        let recycled = std::mem::take(&mut *recycled.lock().unwrap_or_else(|e| e.into_inner()));
        report.recycle_ids = recycled
            .into_iter()
            .filter_map(|(from, id)| {
                let from = canonical(&from)?;
                let index = request_keys.iter().position(|key| {
                    key.as_deref()
                        .is_some_and(|key| rename_paths_equal(key, &from))
                })?;
                let requested = &paths[index];
                report
                    .completed_paths
                    .contains(requested)
                    .then(|| (requested.clone(), id))
            })
            .collect();
    }
    report
}

/// Move selected paths to the Windows Recycle Bin using the shell's normal
/// undoable delete operation. Like the Recycle Bin, this is reversible and
/// intentionally shows no Drift confirmation before invoking.
#[cfg(windows)]
pub fn delete_to_recycle_bin(paths: &[PathBuf]) -> OperationReport {
    if paths.iter().any(|path| crate::archives::is_member(path)) {
        return archive_refusal(paths);
    }
    delete_paths_with_shell(paths, true)
}

#[cfg(not(windows))]
pub fn delete_to_recycle_bin(_paths: &[PathBuf]) -> OperationReport {
    let mut report = OperationReport::default();
    report.operation_error =
        Some("Recycle Bin deletion is currently available on Windows only".to_string());
    report
}

#[cfg(test)]
pub(super) fn recycle_delete_report(
    paths: &[PathBuf],
    existed_before: &[bool],
    code: i32,
    aborted: bool,
) -> OperationReport {
    let mut report = OperationReport::default();
    for (index, path) in paths.iter().enumerate() {
        if !existed_before.get(index).copied().unwrap_or(false) {
            report.failures.push(format!(
                "{}: item was unavailable before deletion",
                path.display()
            ));
            continue;
        }
        record_delete_verification(
            &mut report,
            path,
            std::fs::symlink_metadata(path).map(|_| ()),
            aborted,
            "Recycle Bin operation",
        );
    }
    report.cancelled = aborted;
    if code != 0 {
        report.operation_error = Some(format!("Windows Recycle Bin operation failed ({code})"));
    }
    report
}

/// Permanently remove selected paths through the Windows shell. The caller
/// must obtain explicit confirmation before invoking this operation. After
/// the shell call, inspect every requested path so partial results are not
/// reported as an all-or-nothing success.
#[cfg(test)]
pub(super) fn permanent_delete_report(
    paths: &[PathBuf],
    existed_before: &[bool],
    code: i32,
    aborted: bool,
) -> OperationReport {
    let mut report = OperationReport::default();
    for (index, path) in paths.iter().enumerate() {
        if existed_before.get(index).copied().unwrap_or(false) {
            record_delete_verification(
                &mut report,
                path,
                std::fs::symlink_metadata(path).map(|_| ()),
                aborted,
                "deletion",
            );
        } else {
            report.failures.push(format!(
                "{}: item was unavailable before deletion",
                path.display()
            ));
        }
    }
    report.cancelled = aborted;
    if code != 0 {
        report.operation_error = Some(format!("Windows permanent delete failed ({code})"));
    }
    report
}

pub(super) fn record_delete_verification(
    report: &mut OperationReport,
    path: &Path,
    result: io::Result<()>,
    aborted: bool,
    operation: &str,
) {
    match result {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            report.completed += 1;
            report.completed_paths.push(path.to_path_buf());
        }
        Err(error) => {
            report.failures.push(format!(
                "{}: could not verify {operation}: {error}",
                path.display()
            ));
            report.retry_paths.push(path.to_path_buf());
            report.uncertain_paths.push(path.to_path_buf());
        }
        Ok(()) if aborted => {
            report.cancelled_items += 1;
            report.retry_paths.push(path.to_path_buf());
        }
        Ok(()) => {
            report.failures.push(format!(
                "{}: item remains after {operation}",
                path.display()
            ));
            report.retry_paths.push(path.to_path_buf());
        }
    }
}

/// Permanently delete `paths`. `known_items` is how many items they hold in
/// all, counting each path itself, when the listing already knows exactly.
#[cfg(windows)]
pub fn permanently_delete_counted(paths: &[PathBuf], known_items: Option<u64>) -> OperationReport {
    if paths.iter().any(|path| crate::archives::is_member(path)) {
        return archive_refusal(paths);
    }
    if fast_delete::supports_native_delete(paths) {
        return fast_delete::delete_natively(paths, known_items);
    }
    delete_paths_with_shell(paths, false)
}

#[cfg(not(windows))]
pub fn permanently_delete_counted(
    _paths: &[PathBuf],
    _known_items: Option<u64>,
) -> OperationReport {
    let mut report = OperationReport::default();
    report.operation_error =
        Some("Permanent deletion is currently available on Windows only".to_string());
    report
}

#[cfg(test)]
pub(super) mod permanent_delete_report_tests {
    use super::permanent_delete_report;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn permanent_delete_report_counts_completed_and_remaining_items_separately() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = crate::test_support::TestPath::new(
            std::env::temp_dir().join(format!("drift-delete-report-{stamp}")),
        );
        std::fs::create_dir_all(&root).unwrap();
        let removed = root.join("removed.txt");
        let remains = root.join("remains.txt");
        let unavailable = root.join("unavailable.txt");
        std::fs::write(&removed, "fixture").unwrap();
        std::fs::write(&remains, "fixture").unwrap();
        std::fs::remove_file(&removed).unwrap();

        let paths = vec![removed, remains.clone(), unavailable];
        let report = permanent_delete_report(&paths, &[true, true, false], 5, true);
        assert_eq!(report.completed, 1);
        assert_eq!(report.cancelled_items, 1);
        assert_eq!(report.failures.len(), 1);
        assert!(report.failures[0].contains("unavailable.txt"));
        assert!(report.failures[0].contains("unavailable before deletion"));
        assert_eq!(report.retry_paths, vec![remains.clone()]);
        assert!(report.cancelled);
        assert!(report.operation_error.is_some());
    }
}

#[cfg(test)]
pub(super) mod recycle_delete_report_tests {
    use super::{record_delete_verification, recycle_delete_report, OperationReport};
    use std::io;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn recycle_delete_report_separates_completed_canceled_and_unavailable_items() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = crate::test_support::TestPath::new(
            std::env::temp_dir().join(format!("drift-recycle-report-{stamp}")),
        );
        std::fs::create_dir_all(&root).unwrap();
        let moved = root.join("moved.txt");
        let remaining = root.join("remaining.txt");
        let unavailable = root.join("unavailable.txt");
        std::fs::write(&moved, "fixture").unwrap();
        std::fs::write(&remaining, "fixture").unwrap();
        std::fs::remove_file(&moved).unwrap();

        let paths = vec![moved, remaining.clone(), unavailable];
        let report = recycle_delete_report(&paths, &[true, true, false], 5, true);

        assert_eq!(report.completed, 1);
        assert_eq!(report.cancelled_items, 1);
        assert_eq!(report.retry_paths, vec![remaining]);
        assert_eq!(report.failures.len(), 1);
        assert!(report.cancelled);
        assert!(report.operation_error.is_some());
    }

    #[test]
    fn unknown_post_delete_stat_is_a_retryable_failure_not_success() {
        let path = PathBuf::from(r"C:\fixture\offline.txt");
        let mut report = OperationReport::default();
        record_delete_verification(
            &mut report,
            &path,
            Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "access denied",
            )),
            false,
            "Windows deletion",
        );
        assert_eq!(report.completed, 0);
        assert_eq!(report.retry_paths, vec![path]);
        assert!(report.failures[0].contains("could not verify Windows deletion"));
        assert!(report.failures[0].contains("access denied"));
    }
}

#[cfg(all(test, windows))]
mod recycle_id_tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    /// The Shell-reported ID must be the one restore (undo) looks for.
    #[test]
    #[ignore = "uses the real Recycle Bin; run with --ignored recycle_ids_restore --test-threads=1"]
    fn recycle_ids_restore_through_undo() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = crate::test_support::TestPath::new(
            std::env::temp_dir().join(format!("drift-recycle-id-{stamp}")),
        );
        std::fs::create_dir_all(root.join("folder")).unwrap();
        std::fs::write(root.join("folder").join("inner.txt"), b"x").unwrap();
        let file = root.join("file.txt");
        std::fs::write(&file, b"x").unwrap();
        let paths = vec![file.clone(), root.join("folder")];

        let report = delete_to_recycle_bin(&paths);

        assert_eq!(report.completed, 2, "{:?}", report.failures);
        assert_eq!(report.recycle_ids.len(), 2, "{:?}", report.recycle_ids);
        let listed: Vec<_> = read_recycle_bin()
            .unwrap()
            .into_iter()
            .map(|item| item.id)
            .collect();
        for (path, id) in &report.recycle_ids {
            assert!(paths.contains(path));
            assert!(listed.contains(id), "{id:?} is not a listed Recycle Bin ID");
        }
        let ids: Vec<_> = report
            .recycle_ids
            .iter()
            .map(|(_, id)| id.clone())
            .collect();
        let restored = restore_recycle_bin_items(&ids);
        assert_eq!(restored.completed, 2, "{:?}", restored.failures);
        assert!(file.exists());
        assert!(root.join("folder").join("inner.txt").exists());
    }
}

//! Transfers that run through the Windows shell copy engine and its progress sink.

use super::*;

/// The filesystem path of a Shell item, such as a Recycle Bin item's `$R` file.
#[cfg(windows)]
pub(super) fn shell_item_path(
    item: Option<&windows::Win32::UI::Shell::IShellItem>,
) -> Option<PathBuf> {
    let item = item?;
    let display_name =
        // SAFETY: GetDisplayName returns a NUL-terminated string allocated by the shell, read here as the call returns.
        unsafe { item.GetDisplayName(windows::Win32::UI::Shell::SIGDN_FILESYSPATH) }.ok()?;
    // SAFETY: display_name is the NUL-terminated PWSTR from GetDisplayName above, read while it is still valid.
    let path = unsafe { display_name.to_string() }.ok()?;
    Some(PathBuf::from(path))
}

/// Connects a Shell `IFileOperation` to the Drift job running on this thread:
/// progress flows to the job, a cancel request stops the Shell at its next
/// callback, and any prompt the Shell raises is owned by the Drift window.
#[cfg(windows)]
pub(super) mod shell_progress {
    use crate::operation_jobs::{self, ProgressHandle};
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};
    use windows::core::{implement, HRESULT, PCWSTR};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::Shell::{
        IFileOperation, IFileOperationProgressSink, IFileOperationProgressSink_Impl, IShellItem,
    };

    /// `HRESULT_FROM_WIN32(ERROR_CANCELLED)`: the Shell stops, removes the
    /// partly written item, and reports `COPYENGINE_E_USER_CANCELLED`.
    const CANCELLED: HRESULT = HRESULT(0x8007_04c7u32 as i32);

    /// Work running as a Drift job shows its progress in Drift, so the
    /// Shell's own progress window is hidden. Shell confirmations still appear.
    pub(in crate::fs) fn in_drift_job() -> bool {
        operation_jobs::current().is_some()
    }

    /// Run `operation`, reporting progress to this thread's Drift job and
    /// stopping it when the job is cancelled. The Drift window owns any
    /// prompt the Shell raises (conflicts, permissions, a file too large for
    /// the Recycle Bin), so it appears in front of Drift, not behind it.
    /// Each item a delete moved to the Recycle Bin: its old path and the
    /// path of its new Recycle Bin item.
    pub(in crate::fs) type Recycled = Arc<Mutex<Vec<(PathBuf, PathBuf)>>>;

    /// `recycled`, when given, collects where each recycled item went, so the
    /// caller need not list the whole Recycle Bin to find them.
    pub(in crate::fs) fn perform(
        operation: &IFileOperation,
        recycled: Option<&Recycled>,
    ) -> windows::core::Result<()> {
        let progress = operation_jobs::current();
        if progress.is_none() && recycled.is_none() {
            // SAFETY: operation is a live COM reference borrowed from the caller, and PerformOperations takes no pointer arguments.
            return unsafe { operation.PerformOperations() };
        }
        let owner = progress.as_ref().map_or(0, ProgressHandle::owner);
        if owner != 0 {
            // SAFETY: operation is live. The owner is a window handle value, and the call fails cleanly if it is not a valid window, so the result is ignored.
            let _ = unsafe { operation.SetOwnerWindow(HWND(owner as *mut _)) };
        }
        if let Some(progress) = &progress {
            progress.begin_batch();
        }
        let sink: IFileOperationProgressSink = JobProgressSink {
            progress: progress.clone(),
            recycled: recycled.cloned(),
        }
        .into();
        // SAFETY: operation is live. sink stays alive until Unadvise below, which the advised cookie requires.
        let cookie = unsafe { operation.Advise(&sink) }.ok();
        if let (Some(progress), Some(_)) = (&progress, cookie) {
            progress.mark_cancellable();
        }
        // SAFETY: operation is live, and the sink it reports to is advised for this call.
        let performed = unsafe { operation.PerformOperations() };
        if let Some(cookie) = cookie {
            // SAFETY: cookie came from the Advise call above and is passed back to unregister it once.
            let _ = unsafe { operation.Unadvise(cookie) };
            // After the last announced batch nothing honours a cancel
            // request; between batches the next one still does.
            if let Some(progress) = progress.filter(ProgressHandle::in_last_batch) {
                progress.clear_cancellable();
            }
        }
        performed
    }

    #[implement(IFileOperationProgressSink)]
    struct JobProgressSink {
        progress: Option<ProgressHandle>,
        recycled: Option<Recycled>,
    }

    impl JobProgressSink_Impl {
        fn check(&self) -> windows::core::Result<()> {
            if self
                .progress
                .as_ref()
                .is_some_and(ProgressHandle::cancel_requested)
            {
                Err(CANCELLED.into())
            } else {
                Ok(())
            }
        }
    }

    #[allow(non_snake_case)]
    impl IFileOperationProgressSink_Impl for JobProgressSink_Impl {
        fn StartOperations(&self) -> windows::core::Result<()> {
            self.check()
        }
        fn FinishOperations(&self, _: HRESULT) -> windows::core::Result<()> {
            Ok(())
        }
        fn PreRenameItem(
            &self,
            _: u32,
            _: Option<&IShellItem>,
            _: &PCWSTR,
        ) -> windows::core::Result<()> {
            self.check()
        }
        fn PostRenameItem(
            &self,
            _: u32,
            _: Option<&IShellItem>,
            _: &PCWSTR,
            _: HRESULT,
            _: Option<&IShellItem>,
        ) -> windows::core::Result<()> {
            Ok(())
        }
        fn PreMoveItem(
            &self,
            _: u32,
            _: Option<&IShellItem>,
            _: Option<&IShellItem>,
            _: &PCWSTR,
        ) -> windows::core::Result<()> {
            self.check()
        }
        fn PostMoveItem(
            &self,
            _: u32,
            _: Option<&IShellItem>,
            _: Option<&IShellItem>,
            _: &PCWSTR,
            _: HRESULT,
            _: Option<&IShellItem>,
        ) -> windows::core::Result<()> {
            Ok(())
        }
        fn PreCopyItem(
            &self,
            _: u32,
            _: Option<&IShellItem>,
            _: Option<&IShellItem>,
            _: &PCWSTR,
        ) -> windows::core::Result<()> {
            self.check()
        }
        fn PostCopyItem(
            &self,
            _: u32,
            _: Option<&IShellItem>,
            _: Option<&IShellItem>,
            _: &PCWSTR,
            _: HRESULT,
            _: Option<&IShellItem>,
        ) -> windows::core::Result<()> {
            Ok(())
        }
        fn PreDeleteItem(&self, _: u32, _: Option<&IShellItem>) -> windows::core::Result<()> {
            self.check()
        }
        fn PostDeleteItem(
            &self,
            _: u32,
            item: Option<&IShellItem>,
            result: HRESULT,
            newly_created: Option<&IShellItem>,
        ) -> windows::core::Result<()> {
            if let Some(recycled) = self.recycled.as_ref().filter(|_| result.is_ok()) {
                if let (Some(from), Some(to)) = (
                    super::shell_item_path(item),
                    super::shell_item_path(newly_created),
                ) {
                    recycled
                        .lock()
                        .unwrap_or_else(|error| error.into_inner())
                        .push((from, to));
                }
            }
            Ok(())
        }
        fn PreNewItem(
            &self,
            _: u32,
            _: Option<&IShellItem>,
            _: &PCWSTR,
        ) -> windows::core::Result<()> {
            self.check()
        }
        fn PostNewItem(
            &self,
            _: u32,
            _: Option<&IShellItem>,
            _: &PCWSTR,
            _: &PCWSTR,
            _: u32,
            _: HRESULT,
            _: Option<&IShellItem>,
        ) -> windows::core::Result<()> {
            Ok(())
        }
        fn UpdateProgress(&self, total: u32, so_far: u32) -> windows::core::Result<()> {
            if let Some(progress) = &self.progress {
                progress.report(u64::from(so_far), u64::from(total));
            }
            self.check()
        }
        fn ResetTimer(&self) -> windows::core::Result<()> {
            Ok(())
        }
        fn PauseTimer(&self) -> windows::core::Result<()> {
            Ok(())
        }
        fn ResumeTimer(&self) -> windows::core::Result<()> {
            Ok(())
        }
    }
}

#[cfg(windows)]
pub(super) fn transfer_paths_with_shell(
    sources: &[PathBuf],
    destination: &Path,
    mode: TransferMode,
    move_names: &[Option<String>],
    overwrite: bool,
) -> OperationReport {
    use std::sync::{Arc, Mutex};
    use windows::core::{implement, GUID, PCWSTR};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::UI::Shell::{
        IFileOperation, IFileOperationProgressSink, IShellItem, SHCreateItemFromParsingName,
        COPYENGINE_E_USER_CANCELLED, FILEOPERATION_FLAGS, FOFX_ADDUNDORECORD,
        FOFX_PRESERVEFILEEXTENSIONS, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOCONFIRMMKDIR,
        FOF_RENAMEONCOLLISION, FOF_SILENT,
    };

    const CLSID_FILE_OPERATION: GUID = GUID::from_u128(0x3ad05575_8857_4850_9277_11b85bdb8e09);
    const HRESULT_CANCELLED: i32 = 0x8007_04c7u32 as i32;

    #[implement(IFileOperationProgressSink)]
    struct TransferProgressSink {
        outcome: Arc<Mutex<TransferItemOutcome>>,
        mode: TransferMode,
    }

    #[derive(Default)]
    struct TransferItemOutcome {
        completed: bool,
        new_path: Option<PathBuf>,
        skipped: bool,
        cancelled: bool,
        failures: Vec<String>,
    }

    fn record_result(
        outcome: &Mutex<TransferItemOutcome>,
        action: &str,
        result: windows::core::HRESULT,
        newly_created: bool,
        new_path: Option<PathBuf>,
    ) {
        let mut outcome = outcome.lock().unwrap_or_else(|error| error.into_inner());
        if result.is_ok() {
            if newly_created {
                outcome.completed = true;
                outcome.new_path = new_path;
            } else {
                outcome.skipped = true;
            }
        } else if result.0 == HRESULT_CANCELLED || result == COPYENGINE_E_USER_CANCELLED {
            outcome.cancelled = true;
        } else {
            let failure = format!("Windows shell {action} failed (0x{:08X})", result.0 as u32);
            if !outcome.failures.contains(&failure) {
                outcome.failures.push(failure);
            }
        }
    }

    #[allow(non_snake_case)]
    impl windows::Win32::UI::Shell::IFileOperationProgressSink_Impl for TransferProgressSink_Impl {
        fn StartOperations(&self) -> windows::core::Result<()> {
            Ok(())
        }

        fn FinishOperations(&self, _hrresult: windows::core::HRESULT) -> windows::core::Result<()> {
            Ok(())
        }

        fn PreRenameItem(
            &self,
            _dwflags: u32,
            _psiitem: Option<&IShellItem>,
            _psznewname: &PCWSTR,
        ) -> windows::core::Result<()> {
            Ok(())
        }

        fn PostRenameItem(
            &self,
            _dwflags: u32,
            _psiitem: Option<&IShellItem>,
            _psznewname: &PCWSTR,
            _hrrename: windows::core::HRESULT,
            _psinewlycreated: Option<&IShellItem>,
        ) -> windows::core::Result<()> {
            Ok(())
        }

        fn PreMoveItem(
            &self,
            _dwflags: u32,
            _psiitem: Option<&IShellItem>,
            _psidestinationfolder: Option<&IShellItem>,
            _psznewname: &PCWSTR,
        ) -> windows::core::Result<()> {
            Ok(())
        }

        fn PostMoveItem(
            &self,
            _dwflags: u32,
            _psiitem: Option<&IShellItem>,
            _psidestinationfolder: Option<&IShellItem>,
            _psznewname: &PCWSTR,
            hrmove: windows::core::HRESULT,
            psinewlycreated: Option<&IShellItem>,
        ) -> windows::core::Result<()> {
            if self.mode == TransferMode::Move {
                record_result(
                    &self.outcome,
                    "move",
                    hrmove,
                    psinewlycreated.is_some(),
                    shell_item_path(psinewlycreated),
                );
            }
            Ok(())
        }

        fn PreCopyItem(
            &self,
            _dwflags: u32,
            _psiitem: Option<&IShellItem>,
            _psidestinationfolder: Option<&IShellItem>,
            _psznewname: &PCWSTR,
        ) -> windows::core::Result<()> {
            Ok(())
        }

        fn PostCopyItem(
            &self,
            _dwflags: u32,
            _psiitem: Option<&IShellItem>,
            _psidestinationfolder: Option<&IShellItem>,
            _psznewname: &PCWSTR,
            hrcopy: windows::core::HRESULT,
            psinewlycreated: Option<&IShellItem>,
        ) -> windows::core::Result<()> {
            if self.mode == TransferMode::Copy {
                record_result(
                    &self.outcome,
                    "copy",
                    hrcopy,
                    psinewlycreated.is_some(),
                    shell_item_path(psinewlycreated),
                );
            }
            Ok(())
        }

        fn PreDeleteItem(
            &self,
            _dwflags: u32,
            _psiitem: Option<&IShellItem>,
        ) -> windows::core::Result<()> {
            Ok(())
        }

        fn PostDeleteItem(
            &self,
            _dwflags: u32,
            _psiitem: Option<&IShellItem>,
            _hrdelete: windows::core::HRESULT,
            _psinewlycreated: Option<&IShellItem>,
        ) -> windows::core::Result<()> {
            Ok(())
        }

        fn PreNewItem(
            &self,
            _dwflags: u32,
            _psidestinationfolder: Option<&IShellItem>,
            _psznewname: &PCWSTR,
        ) -> windows::core::Result<()> {
            Ok(())
        }

        fn PostNewItem(
            &self,
            _dwflags: u32,
            _psidestinationfolder: Option<&IShellItem>,
            _psznewname: &PCWSTR,
            _psztemplatename: &PCWSTR,
            _dwfileattributes: u32,
            _hrnew: windows::core::HRESULT,
            _psinewitem: Option<&IShellItem>,
        ) -> windows::core::Result<()> {
            Ok(())
        }

        fn UpdateProgress(&self, _iworktotal: u32, _iworksofar: u32) -> windows::core::Result<()> {
            Ok(())
        }

        fn ResetTimer(&self) -> windows::core::Result<()> {
            Ok(())
        }

        fn PauseTimer(&self) -> windows::core::Result<()> {
            Ok(())
        }

        fn ResumeTimer(&self) -> windows::core::Result<()> {
            Ok(())
        }
    }

    struct ComApartment;
    impl Drop for ComApartment {
        fn drop(&mut self) {
            // SAFETY: This CoUninitialize balances the successful CoInitializeEx in the caller, on the same thread.
            unsafe { CoUninitialize() };
        }
    }

    fn shell_item(path: &Path) -> windows::core::Result<IShellItem> {
        let wide = windows_shell_path(path).map_err(path_error_to_windows)?;
        // SAFETY: wide is NUL-terminated and lives for the call. The returned COM item is owned and is checked through the Result.
        unsafe { SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None) }
    }

    fn mark_all_retryable(report: &mut OperationReport, sources: &[PathBuf], reason: String) {
        for source in sources {
            report
                .failures
                .push(format!("{}: {reason}", source.display()));
            report.retry_paths.push(source.clone());
        }
    }

    let mut report = OperationReport::default();
    if sources.is_empty() {
        return report;
    }
    let copy_names = if mode == TransferMode::Copy {
        match allocate_copy_names(destination, sources) {
            Ok(names) => names,
            Err(error) => {
                mark_all_retryable(
                    &mut report,
                    sources,
                    format!("Could not inspect destination: {error}"),
                );
                return report;
            }
        }
    } else {
        vec![None; sources.len()]
    };

    // SAFETY: CoInitializeEx takes no pointers. Its result is checked before use, and ComApartment balances the successful call.
    if let Err(error) = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok() {
        mark_all_retryable(
            &mut report,
            sources,
            format!("Could not start Windows file operation: {error}"),
        );
        return report;
    }
    let _apartment = ComApartment;

    let operation: IFileOperation =
        // SAFETY: CLSID_FILE_OPERATION is a constant and CLSCTX_ALL takes no pointers. The result is matched, and ComApartment balances the initialization.
        match unsafe { CoCreateInstance(&CLSID_FILE_OPERATION, None, CLSCTX_ALL) } {
            Ok(operation) => operation,
            Err(error) => {
                mark_all_retryable(
                    &mut report,
                    sources,
                    format!("Could not start Windows file operation: {error}"),
                );
                return report;
            }
        };
    let destination_item = match shell_item(destination) {
        Ok(item) => item,
        Err(error) => {
            mark_all_retryable(
                &mut report,
                sources,
                format!(
                    "Could not open destination {}: {error}",
                    destination.display()
                ),
            );
            return report;
        }
    };
    // A Drift job shows its own progress, so the Shell's window stays hidden.
    // Drift asks about Move conflicts before the move starts.
    let silent = shell_progress::in_drift_job();
    // SAFETY: operation is the live IFileOperation created above. The flags are plain values, and the progress message is a HSTRING that lives for the call.
    unsafe {
        let collision_flags = match mode {
            TransferMode::Copy => FOF_RENAMEONCOLLISION.0 | FOFX_PRESERVEFILEEXTENSIONS.0,
            // "Yes to all": replace files and merge folders of the same name.
            TransferMode::Move if overwrite => FOF_NOCONFIRMATION.0,
            TransferMode::Move => 0,
        };
        let silent_flag = if silent { FOF_SILENT.0 } else { 0 };
        if let Err(error) = operation.SetOperationFlags(FILEOPERATION_FLAGS(
            FOF_ALLOWUNDO.0
                | FOFX_ADDUNDORECORD.0
                | FOF_NOCONFIRMMKDIR.0
                | collision_flags
                | silent_flag,
        )) {
            mark_all_retryable(
                &mut report,
                sources,
                format!("Could not configure Windows file operation: {error}"),
            );
            return report;
        }
        let progress_message = windows::core::HSTRING::from(match mode {
            TransferMode::Copy => "Copying files in Drift",
            TransferMode::Move => "Moving files in Drift",
        });
        let _ = operation.SetProgressMessage(&progress_message);
    }

    let mut item_outcomes = Vec::new();
    for (index, source) in sources.iter().enumerate() {
        if mode == TransferMode::Copy && copy_names[index].is_none() {
            report
                .failures
                .push(format!("{} has no file name", source.display()));
            report.retry_paths.push(source.clone());
            continue;
        }
        let source_item = match shell_item(source) {
            Ok(item) => item,
            Err(error) => {
                report
                    .failures
                    .push(format!("Could not open {}: {error}", source.display()));
                report.retry_paths.push(source.clone());
                continue;
            }
        };
        let outcome = Arc::new(Mutex::new(TransferItemOutcome::default()));
        let sink_object = TransferProgressSink {
            outcome: Arc::clone(&outcome),
            mode,
        };
        let sink: IFileOperationProgressSink = sink_object.into();
        // SAFETY: operation, source_item and destination_item are live COM interfaces created above. The name buffers are NUL-terminated and live until the call returns, and the sink is kept alive by sink until the operation completes.
        let queued = unsafe {
            match mode {
                TransferMode::Copy => {
                    // Sources without a file name were reported and skipped above.
                    let Some(name) = copy_names[index].as_deref() else {
                        continue;
                    };
                    let wide_name = name.encode_utf16().chain(Some(0)).collect::<Vec<_>>();
                    operation.CopyItem(
                        &source_item,
                        &destination_item,
                        PCWSTR(wide_name.as_ptr()),
                        Some(&sink),
                    )
                }
                TransferMode::Move => {
                    let wide_name = move_names
                        .get(index)
                        .cloned()
                        .flatten()
                        .map(|name| name.encode_utf16().chain(Some(0)).collect::<Vec<_>>());
                    let name = wide_name
                        .as_ref()
                        .map_or(PCWSTR::null(), |name| PCWSTR(name.as_ptr()));
                    operation.MoveItem(&source_item, &destination_item, name, Some(&sink))
                }
            }
        };
        if let Err(error) = queued {
            report
                .failures
                .push(format!("Could not queue {}: {error}", source.display()));
            report.retry_paths.push(source.clone());
        } else {
            item_outcomes.push((source.clone(), outcome));
        }
    }

    let performed = shell_progress::perform(&operation, None);
    let cancelled_by_hresult = performed.as_ref().err().is_some_and(|error| {
        error.code().0 == HRESULT_CANCELLED || error.code() == COPYENGINE_E_USER_CANCELLED
    });
    let aborted =
        // SAFETY: operation is live. GetAnyOperationsAborted takes no pointers and writes a plain result.
        unsafe { operation.GetAnyOperationsAborted() }.is_ok_and(|aborted| aborted.0 != 0);
    let cancelled = aborted || cancelled_by_hresult;
    let mut completed = OperationReport::default();
    for (source, outcome) in item_outcomes {
        let outcome = outcome.lock().unwrap_or_else(|error| error.into_inner());
        if !outcome.failures.is_empty()
            || outcome.skipped
            || outcome.cancelled
            || !outcome.completed
        {
            completed.retry_paths.push(source.clone());
        }
        if !outcome.failures.is_empty() {
            completed.failures.extend(
                outcome
                    .failures
                    .iter()
                    .map(|failure| format!("{}: {failure}", source.display())),
            );
        } else if outcome.cancelled {
            completed.cancelled_items += 1;
        } else if outcome.skipped {
            completed.skipped += 1;
        } else if outcome.completed {
            completed.completed += 1;
            if let Some(target) = outcome.new_path.as_ref() {
                completed
                    .completed_items
                    .push((source.clone(), target.clone()));
            }
        } else if cancelled {
            completed.cancelled_items += 1;
        } else {
            completed.failures.push(format!(
                "Windows shell did not report whether {} was copied",
                source.display()
            ));
        }
    }
    if let Err(error) = performed {
        if error.code().0 != HRESULT_CANCELLED && error.code() != COPYENGINE_E_USER_CANCELLED {
            completed.operation_error = Some(format!("Windows file operation failed: {error}"));
        }
    }
    completed.failures.extend(report.failures);
    completed.retry_paths.extend(report.retry_paths);
    completed.cancelled = cancelled;
    completed
}

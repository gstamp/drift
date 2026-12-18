//! Operations hub: the channel that file-operation jobs report back on, the
//! background job list, the operation details dialog, the pending transfer,
//! and the file operation history.

use crate::file_history::FileOperationHistory;
use crate::file_operations::{Completion, PendingTransfer};
use crate::operation_jobs::Operations;
use crate::operation_recovery::OperationDetails;
use std::sync::mpsc::{Receiver, Sender};

pub(crate) struct OperationsHub {
    pub(crate) tx: Sender<Completion>,
    pub(crate) rx: Receiver<Completion>,
    /// True while an operation's completion is still expected.
    pub(crate) pending: bool,
    /// Background file-operation jobs shown in the progress card, pill and list.
    pub(crate) jobs: Operations,
    /// Details shown for one job, from the operation details dialog.
    pub(crate) details: Option<OperationDetails>,
    /// The job whose results `details` shows, if any.
    pub(crate) details_job: Option<u64>,
    /// Set once Copy report is used, until the results dialog closes.
    pub(crate) report_copied: bool,
    pub(crate) pending_transfer: Option<PendingTransfer>,
    /// Generation for the next transfer; a stale transfer result is rejected.
    pub(crate) transfer_generation: u64,
    pub(crate) history: FileOperationHistory,
    /// Whether an owned Shell operation may prompt. Set in `new`.
    pub(crate) own_shell_prompts: bool,
    /// The open (or fading) confirmation before a permanent delete.
    pub(crate) confirm: Option<crate::delete_confirm::DeleteConfirm>,
}

impl OperationsHub {
    pub(crate) fn new(tx: Sender<Completion>, rx: Receiver<Completion>) -> Self {
        Self {
            tx,
            rx,
            pending: false,
            jobs: Operations::default(),
            details: None,
            details_job: None,
            report_copied: false,
            pending_transfer: None,
            transfer_generation: 1,
            history: FileOperationHistory::default(),
            own_shell_prompts: true,
            confirm: None,
        }
    }
}

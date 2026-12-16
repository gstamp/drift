//! Directory watch state: the stamps of the folders being watched, the poll and
//! retry channels and their pending flags, and the external refresh waiting to
//! be applied.

use crate::{
    DirectoryPollReceiver, DirectoryPollSender, DirectoryRetryComplete, DirectoryStamp,
    PendingExternalRefresh,
};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender};
use std::time::Instant;

pub(crate) struct DirectoryWatch {
    pub(crate) stamps: HashMap<PathBuf, DirectoryStamp>,
    pub(crate) identity_cache: HashMap<PathBuf, (u32, u64)>,
    pub(crate) next_poll: Instant,
    pub(crate) poll_tx: DirectoryPollSender,
    pub(crate) poll_rx: DirectoryPollReceiver,
    pub(crate) poll_pending: bool,
    pub(crate) pending_external_refresh: Option<PendingExternalRefresh>,
    pub(crate) retry_tx: Sender<DirectoryRetryComplete>,
    pub(crate) retry_rx: Receiver<DirectoryRetryComplete>,
    pub(crate) retry_generation: u64,
    pub(crate) retry_pending: HashMap<PathBuf, u64>,
}

impl DirectoryWatch {
    pub(crate) fn new(
        poll_tx: DirectoryPollSender,
        poll_rx: DirectoryPollReceiver,
        retry_tx: Sender<DirectoryRetryComplete>,
        retry_rx: Receiver<DirectoryRetryComplete>,
        next_poll: Instant,
    ) -> Self {
        Self {
            stamps: HashMap::new(),
            identity_cache: HashMap::new(),
            next_poll,
            poll_tx,
            poll_rx,
            poll_pending: false,
            pending_external_refresh: None,
            retry_tx,
            retry_rx,
            retry_generation: 1,
            retry_pending: HashMap::new(),
        }
    }
}

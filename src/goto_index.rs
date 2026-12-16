//! The go-to search index, owned by its worker.
//!
//! The index lives behind a mutex inside the worker's closure. The UI thread never
//! touches it: it sends queries, configuration and polls as requests, and reads the
//! replies. Each kind of request has its own key. A reply is dropped when a later
//! request shares its key, so a poll that reported progress could otherwise be
//! lost behind a newer poll.

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, PoisonError};

use drift_core::search::{SearchIndex, SearchResults};

use crate::worker::Worker;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum GoToIndexKey {
    Query,
    Configure,
    Poll,
}

pub(crate) enum GoToIndexOp {
    Query {
        generation: u64,
        query: String,
        index_revision: u64,
        cancel: Arc<AtomicBool>,
    },
    Configure {
        roots: Vec<PathBuf>,
        show_hidden: bool,
        show_system: bool,
    },
    Poll,
}

pub(crate) enum GoToIndexReply {
    Query {
        generation: u64,
        query: String,
        index_revision: u64,
        results: SearchResults,
    },
    Configured {
        scanning: bool,
    },
    Polled {
        changed: bool,
        scanning: bool,
    },
}

pub(crate) type GoToIndexWorker = Worker<GoToIndexKey, GoToIndexOp, GoToIndexReply>;

pub(crate) fn new_goto_index_worker(index: SearchIndex) -> GoToIndexWorker {
    let index = Mutex::new(index);
    Worker::new("drift-goto-index", move |op| run_op(&index, op))
}

fn run_op(index: &Mutex<SearchIndex>, op: GoToIndexOp) -> GoToIndexReply {
    let mut index = index.lock().unwrap_or_else(PoisonError::into_inner);
    match op {
        GoToIndexOp::Query {
            generation,
            query,
            index_revision,
            cancel,
        } => {
            let results = index.query_page_cancellable(&query, None, 0, Some(&cancel));
            GoToIndexReply::Query {
                generation,
                query,
                index_revision,
                results,
            }
        }
        GoToIndexOp::Configure {
            roots,
            show_hidden,
            show_system,
        } => {
            index.set_visibility(show_hidden, show_system);
            index.ensure_indexed_roots(&roots);
            GoToIndexReply::Configured {
                scanning: index.scanning(),
            }
        }
        GoToIndexOp::Poll => {
            let changed = index.poll();
            GoToIndexReply::Polled {
                changed,
                scanning: index.scanning(),
            }
        }
    }
}

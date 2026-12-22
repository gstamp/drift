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

use drift_core::search::{SearchIndex, SearchResults, SearchRow};

use crate::portable_devices::{PortableBackend, PortableItemRef};
use crate::portable_search::scan_root;
use crate::worker::Worker;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum GoToIndexKey {
    Query,
    Configure,
    Poll,
    Clear,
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
        portable_roots: Vec<PortableItemRef>,
        show_hidden: bool,
        show_system: bool,
    },
    Poll,
    Clear,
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

struct GoToIndexState {
    local: SearchIndex,
    portable: SearchIndex,
    backend: Arc<dyn PortableBackend>,
    portable_roots: Vec<PortableItemRef>,
    portable_visibility: (bool, bool),
}

pub(crate) fn new_goto_index_worker(
    index: SearchIndex,
    backend: Arc<dyn PortableBackend>,
) -> GoToIndexWorker {
    let state = Mutex::new(GoToIndexState {
        local: index,
        portable: SearchIndex::with_limits(200_000, 200_000),
        backend,
        portable_roots: Vec::new(),
        portable_visibility: (false, false),
    });
    Worker::new("drift-goto-index", move |op| run_op(&state, op))
}

fn run_op(state: &Mutex<GoToIndexState>, op: GoToIndexOp) -> GoToIndexReply {
    let mut state = state.lock().unwrap_or_else(PoisonError::into_inner);
    match op {
        GoToIndexOp::Query {
            generation,
            query,
            index_revision,
            cancel,
        } => {
            let local = state
                .local
                .query_page_cancellable(&query, None, 0, Some(&cancel));
            let portable = state
                .portable
                .query_page_cancellable(&query, None, 0, Some(&cancel));
            let local_matches = local.total_matches;
            let portable_matches = portable.total_matches;
            let local_truncated = local.matches_truncated;
            let portable_truncated = portable.matches_truncated;
            let local_incomplete = local.index_incomplete;
            let portable_incomplete = portable.index_incomplete;
            // Interleave so one source cannot fill the whole suggestion list
            // before the UI ranks matches by name.
            let mut local_rows = local.rows.into_iter();
            let mut portable_rows = portable.rows.into_iter();
            let mut rows = Vec::with_capacity(60);
            loop {
                let mut added = false;
                if let Some(row) = local_rows.next() {
                    rows.push(row);
                    added = true;
                }
                if rows.len() >= 60 {
                    break;
                }
                if let Some(row) = portable_rows.next() {
                    rows.push(row);
                    added = true;
                }
                if !added || rows.len() >= 60 {
                    break;
                }
            }
            let truncated = local_rows.next().is_some() || portable_rows.next().is_some();
            let total_matches = local_matches + portable_matches;
            let results = SearchResults {
                rows,
                offset: 0,
                total_matches,
                matches_truncated: truncated || local_truncated || portable_truncated,
                index_incomplete: local_incomplete || portable_incomplete,
            };
            GoToIndexReply::Query {
                generation,
                query,
                index_revision,
                results,
            }
        }
        GoToIndexOp::Configure {
            roots,
            portable_roots,
            show_hidden,
            show_system,
        } => {
            state.local.set_visibility(show_hidden, show_system);
            state.local.ensure_indexed_roots(&roots);
            let visibility = (show_hidden, show_system);
            if state.portable_roots != portable_roots || state.portable_visibility != visibility {
                let mut rows: Vec<SearchRow> = Vec::new();
                let mut incomplete = false;
                for root in &portable_roots {
                    match scan_root(state.backend.as_ref(), root, show_hidden, None) {
                        Ok((mut scanned, root_incomplete)) => {
                            rows.append(&mut scanned);
                            incomplete |= root_incomplete;
                        }
                        Err(_) => incomplete = true,
                    }
                }
                state.portable.replace_rows(rows, incomplete);
                state.portable_roots = portable_roots;
                state.portable_visibility = visibility;
            }
            GoToIndexReply::Configured {
                scanning: state.local.scanning(),
            }
        }
        GoToIndexOp::Poll => {
            let changed = state.local.poll();
            GoToIndexReply::Polled {
                changed,
                scanning: state.local.scanning(),
            }
        }
        GoToIndexOp::Clear => {
            state.portable.replace_rows(Vec::new(), false);
            state.portable_roots.clear();
            state.portable_visibility = (false, false);
            GoToIndexReply::Configured {
                scanning: state.local.scanning(),
            }
        }
    }
}

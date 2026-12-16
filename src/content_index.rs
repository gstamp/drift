//! The content search index, owned by its worker.
//!
//! Like the go-to index (`goto_index.rs`), the index lives behind a mutex inside the
//! worker's closure. The UI thread sends queries, configuration, clears and polls as
//! requests, and applies the replies. Each kind of request has its own key, so a
//! later request never drops the reply a progress poll is waiting on.

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, PoisonError};

use drift_core::search::{SearchIndex, SearchResults};

use crate::worker::Worker;
use crate::SearchQueryKey;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ContentIndexKey {
    Query,
    /// Configuration and clears. Their replies only report the scan state, so the
    /// newest one is enough.
    Configure,
    Poll,
}

pub(crate) enum ContentIndexOp {
    Query {
        generation: u64,
        key: SearchQueryKey,
        cancel: Arc<AtomicBool>,
    },
    Configure {
        root: PathBuf,
        show_hidden: bool,
        show_system: bool,
    },
    Clear,
    Poll,
}

pub(crate) enum ContentIndexReply {
    Query {
        generation: u64,
        key: SearchQueryKey,
        results: SearchResults,
    },
    Settled {
        scanning: bool,
    },
    Polled {
        changed: bool,
        scanning: bool,
    },
}

pub(crate) type ContentIndexWorker = Worker<ContentIndexKey, ContentIndexOp, ContentIndexReply>;

pub(crate) fn new_content_index_worker(index: SearchIndex) -> ContentIndexWorker {
    let index = Mutex::new(index);
    Worker::new("drift-content-index", move |op| run_op(&index, op))
}

fn run_op(index: &Mutex<SearchIndex>, op: ContentIndexOp) -> ContentIndexReply {
    let mut index = index.lock().unwrap_or_else(PoisonError::into_inner);
    match op {
        ContentIndexOp::Query {
            generation,
            key,
            cancel,
        } => {
            let results = index.query_page_cancellable(
                &key.query,
                key.extension.as_deref(),
                key.offset,
                Some(&cancel),
            );
            ContentIndexReply::Query {
                generation,
                key,
                results,
            }
        }
        ContentIndexOp::Configure {
            root,
            show_hidden,
            show_system,
        } => {
            index.set_visibility(show_hidden, show_system);
            index.ensure_indexed(&root);
            ContentIndexReply::Settled {
                scanning: index.scanning(),
            }
        }
        ContentIndexOp::Clear => {
            index.clear();
            ContentIndexReply::Settled {
                scanning: index.scanning(),
            }
        }
        ContentIndexOp::Poll => {
            let changed = index.poll();
            ContentIndexReply::Polled {
                changed,
                scanning: index.scanning(),
            }
        }
    }
}

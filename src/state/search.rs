//! Search state: the content and go-to search indexes with their workers, the
//! folder-search query and its results, and the go-to search results.

use crate::content_index::ContentIndexWorker;
use crate::goto_index::GoToIndexWorker;
use crate::portable_devices::PortableItemRef;
use crate::portable_search::PortableSearchWorker;
use crate::SearchQueryKey;
use drift_core::search;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Instant;

pub(crate) struct Search {
    pub(crate) content_index: ContentIndexWorker,
    pub(crate) content_scanning: bool,
    pub(crate) content_configured: Option<(PathBuf, bool, bool)>,
    pub(crate) portable_search: PortableSearchWorker,
    pub(crate) portable_search_configured: Option<(PathBuf, bool, bool)>,
    pub(crate) portable_search_cancel: Option<Arc<AtomicBool>>,
    pub(crate) portable_search_error: Option<(PathBuf, String)>,
    pub(crate) goto_index: GoToIndexWorker,
    pub(crate) goto_scanning: bool,
    pub(crate) goto_configured: Option<(Vec<PathBuf>, Vec<PortableItemRef>, bool, bool)>,
    pub(crate) query_generation: u64,
    pub(crate) query_key: Option<SearchQueryKey>,
    pub(crate) query_results: Option<(SearchQueryKey, search::SearchResults)>,
    pub(crate) query_pending: bool,
    pub(crate) query_cancel: Option<Arc<AtomicBool>>,
    pub(crate) query_stale_during_indexing: bool,
    pub(crate) query_stale_since: Option<Instant>,
    pub(crate) goto_generation: u64,
    pub(crate) goto_revision: u64,
    pub(crate) goto_scope_roots: Vec<PathBuf>,
    pub(crate) goto_scope_portable_roots: Vec<PortableItemRef>,
    pub(crate) goto_results: Option<(String, u64, search::SearchResults)>,
    pub(crate) goto_pending: bool,
    pub(crate) goto_cancel: Option<Arc<AtomicBool>>,
}

impl Search {
    pub(crate) fn new(
        content_index: ContentIndexWorker,
        goto_index: GoToIndexWorker,
        portable_search: PortableSearchWorker,
    ) -> Self {
        Self {
            content_index,
            content_scanning: false,
            content_configured: None,
            portable_search,
            portable_search_configured: None,
            portable_search_cancel: None,
            portable_search_error: None,
            goto_index,
            goto_scanning: false,
            goto_configured: None,
            query_generation: 1,
            query_key: None,
            query_results: None,
            query_pending: false,
            query_cancel: None,
            query_stale_during_indexing: false,
            query_stale_since: None,
            goto_generation: 1,
            goto_revision: 0,
            goto_scope_roots: Vec::new(),
            goto_scope_portable_roots: Vec::new(),
            goto_results: None,
            goto_pending: false,
            goto_cancel: None,
        }
    }
}

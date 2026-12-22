//! Recursive search over a portable or server folder through `PortableSession`.
//!
//! Server folders have no filesystem path, so the local filesystem index
//! cannot reach them. This worker scans the active portable folder into a
//! `SearchIndex` and answers the same queries as the local index. Results use
//! each item's location key as their path, which the UI turns back into a
//! `PortableItemRef` when a result is opened.

use std::collections::HashMap;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use drift_core::search::{SearchIndex, SearchResults, SearchRow};

use crate::portable_devices::{PortableBackend, PortableEntry, PortableError, PortableItemRef};
use crate::worker::Worker;
use crate::SearchQueryKey;

const MAX_INDEXED_ROWS: usize = 200_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum PortableSearchKey {
    Configure,
    Query,
    Clear,
}

pub(crate) enum PortableSearchOp {
    Configure {
        root: PortableItemRef,
        show_hidden: bool,
        show_system: bool,
        cancel: Option<Arc<AtomicBool>>,
    },
    Query {
        generation: u64,
        key: SearchQueryKey,
        cancel: Arc<AtomicBool>,
    },
    Clear,
}

pub(crate) enum PortableSearchReply {
    Configured {
        root_key: String,
        show_hidden: bool,
        show_system: bool,
        error: Option<String>,
    },
    Query {
        generation: u64,
        key: SearchQueryKey,
        results: SearchResults,
    },
}

pub(crate) type PortableSearchWorker =
    Worker<PortableSearchKey, PortableSearchOp, PortableSearchReply>;

struct CachedSearch {
    show_hidden: bool,
    show_system: bool,
    index: SearchIndex,
}

struct State {
    backend: Arc<dyn PortableBackend>,
    cache: HashMap<String, CachedSearch>,
}

pub(crate) fn new_portable_search_worker(
    backend: Arc<dyn PortableBackend>,
) -> PortableSearchWorker {
    let state = Mutex::new(State {
        backend,
        cache: HashMap::new(),
    });
    Worker::new("drift-portable-search", move |op| run_op(&state, op))
}

fn empty_results(key: &SearchQueryKey, incomplete: bool) -> SearchResults {
    SearchResults {
        rows: Vec::new(),
        offset: key.offset,
        total_matches: 0,
        matches_truncated: false,
        index_incomplete: incomplete,
    }
}

fn run_op(state: &Mutex<State>, op: PortableSearchOp) -> PortableSearchReply {
    match op {
        PortableSearchOp::Clear => {
            let mut state = state.lock().unwrap_or_else(PoisonError::into_inner);
            state.cache.clear();
            // The reply only needs a variant; Configured carries no cache
            // data the caller relies on for Clear.
            PortableSearchReply::Configured {
                root_key: String::new(),
                show_hidden: false,
                show_system: false,
                error: None,
            }
        }
        PortableSearchOp::Configure {
            root,
            show_hidden,
            show_system,
            cancel,
        } => {
            let root_key = root.key();
            let mut state = state.lock().unwrap_or_else(PoisonError::into_inner);
            if state.cache.get(&root_key).is_some_and(|cached| {
                cached.show_hidden == show_hidden && cached.show_system == show_system
            }) {
                return PortableSearchReply::Configured {
                    root_key,
                    show_hidden,
                    show_system,
                    error: None,
                };
            }
            // Drop any old entry for this root before scanning so a failed
            // visibility change cannot keep serving results from the old one.
            state.cache.remove(&root_key);
            let backend = Arc::clone(&state.backend);
            match scan_root(backend.as_ref(), &root, show_hidden, cancel.as_deref()) {
                Ok((rows, incomplete)) => {
                    let mut index = SearchIndex::new();
                    index.replace_rows(rows, incomplete);
                    if state.cache.len() >= 8 && !state.cache.contains_key(&root_key) {
                        if let Some(oldest) = state.cache.keys().next().cloned() {
                            state.cache.remove(&oldest);
                        }
                    }
                    state.cache.insert(
                        root_key.clone(),
                        CachedSearch {
                            show_hidden,
                            show_system,
                            index,
                        },
                    );
                    PortableSearchReply::Configured {
                        root_key,
                        show_hidden,
                        show_system,
                        error: None,
                    }
                }
                Err(error) => PortableSearchReply::Configured {
                    root_key,
                    show_hidden,
                    show_system,
                    error: Some(error.to_string()),
                },
            }
        }
        PortableSearchOp::Query {
            generation,
            key,
            cancel,
        } => {
            let root_key = key.root.to_string_lossy().into_owned();
            let mut state = state.lock().unwrap_or_else(PoisonError::into_inner);
            let results = match state.cache.get_mut(&root_key) {
                Some(cached) => cached.index.query_page_cancellable(
                    &key.query,
                    key.extension.as_deref(),
                    key.offset,
                    Some(cancel.as_ref()),
                ),
                None => empty_results(&key, true),
            };
            PortableSearchReply::Query {
                generation,
                key,
                results,
            }
        }
    }
}

/// Walks `root` depth-first through one session. Returns the indexed rows and
/// whether some part of the tree could not be read or the row cap was hit.
pub(crate) fn scan_root(
    backend: &dyn PortableBackend,
    root: &PortableItemRef,
    show_hidden: bool,
    cancel: Option<&AtomicBool>,
) -> Result<(Vec<SearchRow>, bool), PortableError> {
    let mut session = backend.open(&root.device_id)?;
    let mut rows = Vec::new();
    let mut incomplete = false;
    let mut queue = VecDeque::from([root.clone()]);
    while let Some(folder) = queue.pop_front() {
        if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            return Ok((Vec::new(), true));
        }
        let mut entries: Vec<PortableEntry> = Vec::new();
        let listed = session.list(&folder.object_id, &mut |chunk| {
            entries.extend(chunk);
        });
        if let Err(error) = listed {
            if folder == *root {
                return Err(error);
            }
            incomplete = true;
            continue;
        }
        for entry in entries {
            if !show_hidden && entry.name.starts_with('.') {
                continue;
            }
            if rows.len() >= MAX_INDEXED_ROWS {
                incomplete = true;
                break;
            }
            let child = folder.child(entry.object_id.clone(), entry.name.clone());
            rows.push(SearchRow {
                path: PathBuf::from(child.key()),
                match_path: Some(child.display_path()),
                name: entry.name,
                is_folder: entry.is_folder,
            });
            if entry.is_folder {
                queue.push_back(child);
            }
        }
        if rows.len() >= MAX_INDEXED_ROWS {
            incomplete = true;
            break;
        }
    }
    Ok((rows, incomplete))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::portable_devices::mock::MockBackend;
    use crate::portable_devices::PortableBackend;

    #[test]
    fn scans_nested_portable_folders_and_filters_hidden_names() {
        let backend = MockBackend::nextcloud();
        let root = backend.storage_root();
        let docs = backend.folder(&root, "Docs");
        backend.file(&docs, "report.pdf", b"pdf");
        backend.file(&docs, ".secret.txt", b"secret");
        backend.file(&root, "notes.txt", b"notes");

        let (rows, incomplete) =
            scan_root(&backend, &root, false, None).expect("the mock lists the tree");
        assert!(!incomplete);
        let names: Vec<_> = rows.iter().map(|row| row.name.as_str()).collect();
        assert!(names.contains(&"Docs"));
        assert!(names.contains(&"report.pdf"));
        assert!(names.contains(&"notes.txt"));
        assert!(!names.contains(&".secret.txt"));

        let (rows, _) = scan_root(&backend, &root, true, None).expect("hidden rows are included");
        assert!(rows.iter().any(|row| row.name == ".secret.txt"));
    }

    #[test]
    fn the_worker_indexes_a_server_folder_and_answers_queries() {
        let backend = MockBackend::nextcloud();
        let root = backend.storage_root();
        let docs = backend.folder(&root, "Docs");
        let report = backend.file(&docs, "report.pdf", b"pdf");
        backend.file(&root, "readme.txt", b"readme");
        backend.file(&root, "alpha.txt", b"alpha");
        let backend_for_scan: Arc<dyn PortableBackend> = Arc::new(backend.clone());
        let (rows, _) =
            scan_root(backend_for_scan.as_ref(), &root, false, None).expect("the mock lists");
        let mut probe = SearchIndex::new();
        probe.replace_rows(rows, false);
        let false_matches = probe.query_page("f", None, 0);
        assert!(
            false_matches.rows.iter().all(|row| row.name.contains('f')),
            "the opaque location key must not match every server row: {:?}",
            false_matches
                .rows
                .iter()
                .map(|row| row.name.as_str())
                .collect::<Vec<_>>()
        );
        let path_matches = probe.query_page("Docs", None, 0);
        assert!(
            path_matches.rows.iter().any(|row| row.name == "report.pdf"),
            "ancestor folder names should still be searchable"
        );
        assert!(
            path_matches
                .rows
                .iter()
                .all(|row| row.path.to_string_lossy().starts_with("drift-portable:")),
            "results keep their location key for activation"
        );
        let backend: Arc<dyn PortableBackend> = Arc::new(backend);
        let mut worker = new_portable_search_worker(backend);

        worker.request(
            PortableSearchKey::Configure,
            PortableSearchOp::Configure {
                root: root.clone(),
                show_hidden: false,
                show_system: false,
                cancel: None,
            },
        );
        let key = SearchQueryKey {
            root: PathBuf::from(root.key()),
            query: "report".into(),
            extension: None,
            offset: 0,
        };
        worker.request(
            PortableSearchKey::Query,
            PortableSearchOp::Query {
                generation: 1,
                key: key.clone(),
                cancel: Arc::new(AtomicBool::new(false)),
            },
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let mut found = false;
        while !found {
            assert!(
                std::time::Instant::now() < deadline,
                "the portable search worker did not answer"
            );
            for (_, reply) in worker.drain() {
                if let PortableSearchReply::Query { results, .. } = reply {
                    assert_eq!(results.rows.len(), 1);
                    assert_eq!(results.rows[0].path.to_string_lossy(), report.key());
                    found = true;
                    break;
                }
            }
            if !found {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        }
    }
}

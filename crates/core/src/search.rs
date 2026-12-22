//! Flattened file search for Drift (plan claim 3).
//!
//! [`SearchIndex`] walks a root once on a worker thread, then [`query`]
//! serves subsequence matches ranked exact-prefix first. Character bitmaps
//! and sparse Unicode postings narrow each query before scoring; extension
//! filters narrow by file type.

use std::collections::{BinaryHeap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::thread;

const SEARCH_PAGE_SIZE: usize = 60;
const SEARCH_INITIAL_RANKED_ROWS: usize = SEARCH_PAGE_SIZE * 10;
const DEFAULT_MAX_INDEXED_ROWS: usize = 1_000_000;

/// One indexed row: full path plus its file name.
#[derive(Clone, Debug)]
pub struct SearchRow {
    pub path: PathBuf,
    pub name: String,
    pub is_folder: bool,
    /// Text used for ancestor/path matching when `path` is an opaque
    /// identifier, such as a server location key. `None` uses `path`.
    pub match_path: Option<String>,
}

/// One result page plus the total match and index completeness state.
#[derive(Clone)]
pub struct SearchResults {
    pub rows: Vec<SearchRow>,
    pub offset: usize,
    pub total_matches: usize,
    pub matches_truncated: bool,
    pub index_incomplete: bool,
}

enum IndexMessage {
    Rows(Vec<SearchRow>),
    Complete { incomplete: bool },
}

enum CandidateRows<'a> {
    AsciiBitmap(&'a [u64]),
    UnicodeRows(&'a [usize]),
}

struct QueryCache {
    query: String,
    extension: Option<String>,
    generation: u64,
    ranked_indices: Vec<usize>,
    total_matches: usize,
}

struct CandidateScoring<'a> {
    query: &'a str,
    extension: Option<&'a str>,
    query_characters: &'a [char],
    candidate_count: usize,
    keep: usize,
    cancel: Option<&'a AtomicBool>,
}

fn same_root(left: &Path, right: &Path) -> bool {
    #[cfg(windows)]
    {
        left.to_string_lossy()
            .eq_ignore_ascii_case(&right.to_string_lossy())
    }
    #[cfg(not(windows))]
    {
        left == right
    }
}

/// Background-built flattened index over indexed roots.
pub struct SearchIndex {
    rows: Vec<SearchRow>,
    normalized_names: Vec<Option<String>>,
    normalized_paths: Vec<Option<String>>,
    ascii_character_rows: [Vec<u64>; 128],
    ascii_character_counts: [usize; 128],
    unicode_character_rows: HashMap<char, Vec<usize>>,
    query_generation: u64,
    query_cache: Option<QueryCache>,
    index_incomplete: bool,
    indexed: HashSet<PathBuf>,
    queued: VecDeque<PathBuf>,
    scope_roots: Vec<PathBuf>,
    max_indexed_rows: usize,
    max_rows_per_root: usize,
    active_root: Option<PathBuf>,
    show_hidden: bool,
    show_system: bool,
    rx: Option<Receiver<IndexMessage>>,
    cancel: Arc<AtomicBool>,
}

impl Default for SearchIndex {
    fn default() -> Self {
        Self::new()
    }
}

impl SearchIndex {
    pub fn new() -> Self {
        Self::with_limits(DEFAULT_MAX_INDEXED_ROWS, DEFAULT_MAX_INDEXED_ROWS)
    }

    /// Create an index with total and per-root row bounds. Multiple roots are
    /// useful for global pickers, while folder search keeps its original
    /// one-million-row bound through [`Self::new`].
    pub fn with_limits(max_indexed_rows: usize, max_rows_per_root: usize) -> Self {
        Self {
            rows: Vec::new(),
            normalized_names: Vec::new(),
            normalized_paths: Vec::new(),
            ascii_character_rows: std::array::from_fn(|_| Vec::new()),
            ascii_character_counts: [0; 128],
            unicode_character_rows: HashMap::new(),
            query_generation: 0,
            query_cache: None,
            index_incomplete: false,
            indexed: HashSet::new(),
            queued: VecDeque::new(),
            scope_roots: Vec::new(),
            max_indexed_rows: max_indexed_rows.max(1),
            max_rows_per_root: max_rows_per_root.max(1),
            active_root: None,
            show_hidden: false,
            show_system: false,
            rx: None,
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Start or reuse the index for `root`, discarding rows from another scope.
    pub fn ensure_indexed(&mut self, root: &Path) {
        self.ensure_indexed_roots(&[root.to_path_buf()]);
    }

    /// Start or reuse an index spanning `roots`, discarding rows from another
    /// root set. Roots are processed in order and each walk has its own limit
    /// in addition to the total index bound.
    pub fn ensure_indexed_roots(&mut self, roots: &[PathBuf]) {
        let mut unique_roots: Vec<PathBuf> = Vec::with_capacity(roots.len());
        for root in roots {
            if !unique_roots.iter().any(|seen| same_root(seen, root)) {
                unique_roots.push(root.clone());
            }
        }
        if self.scope_roots != unique_roots {
            self.clear();
            self.scope_roots = unique_roots.clone();
        }
        for root in unique_roots {
            if !self.indexed.contains(&root)
                && self.active_root.as_ref() != Some(&root)
                && !self.queued.iter().any(|pending| pending == &root)
            {
                self.queued.push_back(root);
            }
        }
        self.start_next();
    }

    /// Change which hidden/system entries are indexed. Existing rows no
    /// longer match the selected visibility when either setting changes.
    pub fn set_visibility(&mut self, show_hidden: bool, show_system: bool) -> bool {
        if self.show_hidden == show_hidden && self.show_system == show_system {
            return false;
        }
        self.clear();
        self.show_hidden = show_hidden;
        self.show_system = show_system;
        true
    }

    /// Replace the index with rows gathered elsewhere, such as a server
    /// listing. No filesystem walk is started; queries rank these rows the
    /// same way they rank local ones.
    pub fn replace_rows(&mut self, rows: Vec<SearchRow>, incomplete: bool) {
        self.clear();
        self.index_incomplete = incomplete;
        for row in rows {
            self.append_row(row);
        }
        self.query_generation = self.query_generation.wrapping_add(1).max(1);
    }

    fn start_next(&mut self) {
        if self.rx.is_some() {
            return;
        }
        if self.rows.len() >= self.max_indexed_rows {
            self.queued.clear();
            self.active_root = None;
            return;
        }
        let Some(root) = self.queued.pop_front() else {
            self.active_root = None;
            return;
        };
        self.active_root = Some(root.clone());
        let row_limit = self
            .max_rows_per_root
            .min(self.max_indexed_rows.saturating_sub(self.rows.len()));
        let show_hidden = self.show_hidden;
        let show_system = self.show_system;
        let (tx, rx) = mpsc::sync_channel(4);
        self.rx = Some(rx);
        let cancel = Arc::clone(&self.cancel);
        thread::spawn(move || {
            let incomplete = index_folder_streaming(
                &root,
                show_hidden,
                show_system,
                row_limit,
                Some(&cancel),
                |rows| tx.send(IndexMessage::Rows(rows)).is_ok(),
            );
            let _ = tx.send(IndexMessage::Complete { incomplete });
        });
    }

    /// Drop stale rows and stop any current walk after its next directory read.
    pub fn clear(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        self.cancel = Arc::new(AtomicBool::new(false));
        self.rows.clear();
        self.normalized_names.clear();
        self.normalized_paths.clear();
        for rows in &mut self.ascii_character_rows {
            rows.clear();
        }
        self.ascii_character_counts.fill(0);
        self.unicode_character_rows.clear();
        self.query_generation = self.query_generation.wrapping_add(1);
        self.query_cache = None;
        self.index_incomplete = false;
        self.indexed.clear();
        self.queued.clear();
        self.scope_roots.clear();
        self.active_root = None;
        self.rx = None;
    }

    /// True while a worker walk is still running.
    pub fn scanning(&self) -> bool {
        self.rx.is_some() || !self.queued.is_empty()
    }

    /// Drain finished walks. Returns true when new rows landed.
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        let mut done = false;
        let mut incomplete = false;
        // The producer can refill its bounded queue while it is drained. Limit
        // ingestion per tick so a fast scan cannot monopolize the UI thread.
        for _ in 0..4 {
            let Some(rx) = self.rx.as_ref() else { break };
            match rx.try_recv() {
                Ok(IndexMessage::Rows(mut batch)) => {
                    changed |= !batch.is_empty();
                    self.append_rows(&mut batch);
                }
                Ok(IndexMessage::Complete {
                    incomplete: root_incomplete,
                }) => {
                    incomplete = root_incomplete;
                    done = true;
                    changed = true;
                    break;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    incomplete = true;
                    done = true;
                    changed = true;
                    break;
                }
            }
        }
        if done {
            if let Some(root) = self.active_root.take() {
                self.indexed.insert(root);
            }
            self.index_incomplete |= incomplete;
            self.rx = None;
            self.start_next();
        }
        if changed {
            self.query_generation = self.query_generation.wrapping_add(1);
        }
        changed
    }

    /// Ranked matches for `q`, folders and files mixed. Empty query matches nothing.
    #[allow(dead_code)]
    pub fn query(&mut self, q: &str, ext: Option<&str>) -> Vec<SearchRow> {
        self.query_page(q, ext, 0).rows
    }

    /// One 60-row page of ranked matches. `matches_truncated` means more pages remain.
    pub fn query_page(&mut self, q: &str, ext: Option<&str>, offset: usize) -> SearchResults {
        self.query_page_cancellable(q, ext, offset, None)
    }

    pub fn query_page_cancellable(
        &mut self,
        q: &str,
        ext: Option<&str>,
        offset: usize,
        cancel: Option<&AtomicBool>,
    ) -> SearchResults {
        let q = q.to_lowercase();
        let normalized_ext = ext.map(|extension| extension.trim_start_matches('.').to_lowercase());
        let cache_matches = self.query_cache.as_ref().is_some_and(|cache| {
            cache.query == q
                && cache.extension == normalized_ext
                && cache.generation == self.query_generation
        });
        if cache_matches {
            if let Some(results) = self
                .query_cache
                .as_ref()
                .and_then(|cache| self.page_from_cache(cache, offset))
            {
                return results;
            }
        }

        let previous_prefix = self
            .query_cache
            .as_ref()
            .filter(|cache| {
                cache.query == q
                    && cache.extension == normalized_ext
                    && cache.generation == self.query_generation
            })
            .map_or(0, |cache| cache.ranked_indices.len());
        let keep = offset
            .saturating_add(SEARCH_PAGE_SIZE)
            .max(SEARCH_INITIAL_RANKED_ROWS)
            .max(previous_prefix.saturating_mul(2))
            .min(self.rows.len());
        let (ranked_indices, total_matches) =
            self.ranked_indices_for_query(&q, normalized_ext.as_deref(), keep, cancel);
        if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            return self.empty_results();
        }
        self.query_cache = Some(QueryCache {
            query: q,
            extension: normalized_ext,
            generation: self.query_generation,
            ranked_indices,
            total_matches,
        });
        self.query_cache
            .as_ref()
            .and_then(|cache| self.page_from_cache(cache, offset))
            .unwrap_or_else(|| self.empty_results())
    }

    fn page_from_cache(
        &self,
        cache: &QueryCache,
        requested_offset: usize,
    ) -> Option<SearchResults> {
        let offset = (requested_offset / SEARCH_PAGE_SIZE * SEARCH_PAGE_SIZE)
            .min(cache.total_matches.saturating_sub(1) / SEARCH_PAGE_SIZE * SEARCH_PAGE_SIZE);
        let page_end = (offset + SEARCH_PAGE_SIZE).min(cache.total_matches);
        let indices = cache.ranked_indices.get(offset..page_end)?;
        let rows = indices
            .iter()
            .filter_map(|index| self.rows.get(*index).cloned())
            .collect::<Vec<_>>();
        let matches_truncated = offset + rows.len() < cache.total_matches;
        Some(SearchResults {
            rows,
            offset,
            total_matches: cache.total_matches,
            matches_truncated,
            index_incomplete: self.index_incomplete,
        })
    }

    fn ranked_indices_for_query(
        &self,
        q: &str,
        ext: Option<&str>,
        keep: usize,
        cancel: Option<&AtomicBool>,
    ) -> (Vec<usize>, usize) {
        if q.is_empty() {
            return (Vec::new(), 0);
        }
        let query_characters: Vec<char> = q.chars().collect();
        // A subsequence match must contain every query character. Use the
        // rarest character bitmap/posting as a safe candidate superset, then
        // reject rows missing other characters before the scorer validates
        // order, repeated characters, prefixes and substrings.
        let mut candidates = None;
        let mut rarest_count = usize::MAX;
        for character in q.chars() {
            if character.is_ascii() {
                let index = character as usize;
                let count = self.ascii_character_counts[index];
                if count == 0 {
                    return (Vec::new(), 0);
                }
                if count < rarest_count {
                    candidates = Some(CandidateRows::AsciiBitmap(
                        &self.ascii_character_rows[index],
                    ));
                    rarest_count = count;
                }
            } else {
                let Some(rows) = self.unicode_character_rows.get(&character) else {
                    return (Vec::new(), 0);
                };
                if rows.len() < rarest_count {
                    candidates = Some(CandidateRows::UnicodeRows(rows));
                    rarest_count = rows.len();
                }
            }
        }

        let (mut scored, total_matches) = match candidates {
            Some(CandidateRows::AsciiBitmap(bitmap)) => self.score_candidates(
                set_bit_indices(bitmap),
                CandidateScoring {
                    query: q,
                    extension: ext,
                    query_characters: &query_characters,
                    candidate_count: rarest_count,
                    keep,
                    cancel,
                },
            ),
            Some(CandidateRows::UnicodeRows(rows)) => self.score_candidates(
                rows.iter().copied(),
                CandidateScoring {
                    query: q,
                    extension: ext,
                    query_characters: &query_characters,
                    candidate_count: rarest_count,
                    keep,
                    cancel,
                },
            ),
            None => (Vec::new(), 0),
        };
        scored.sort_unstable();
        (
            scored.into_iter().map(|(_, _, index)| index).collect(),
            total_matches,
        )
    }

    fn empty_results(&self) -> SearchResults {
        SearchResults {
            rows: Vec::new(),
            offset: 0,
            total_matches: 0,
            matches_truncated: false,
            index_incomplete: self.index_incomplete,
        }
    }

    fn score_candidates(
        &self,
        candidates: impl IntoIterator<Item = usize>,
        scoring: CandidateScoring<'_>,
    ) -> (Vec<(u8, usize, usize)>, usize) {
        let CandidateScoring {
            query,
            extension,
            query_characters,
            candidate_count,
            keep,
            cancel,
        } = scoring;
        const HEAP_CANDIDATE_THRESHOLD: usize = 4_096;
        let use_heap = candidate_count > HEAP_CANDIDATE_THRESHOLD;
        let mut scored = Vec::with_capacity(if use_heap {
            0
        } else {
            candidate_count.min(keep)
        });
        let mut heap = use_heap.then(BinaryHeap::<(u8, usize, usize)>::new);
        let mut total_matches = 0;
        for (iteration, index) in candidates.into_iter().enumerate() {
            if iteration % 256 == 0 && cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
                break;
            }
            let Some(row) = self.rows.get(index) else {
                continue;
            };
            if query_characters
                .iter()
                .any(|character| !self.row_contains_character(index, *character))
            {
                continue;
            }
            let normalized_name = self.normalized_names.get(index).and_then(Option::as_deref);
            if extension
                .is_some_and(|extension| !matches_extension(row, normalized_name, extension))
            {
                continue;
            }
            let match_path = row.match_path.as_deref().map(std::borrow::Cow::Borrowed);
            let rank = score_match(query, &row.name, normalized_name).or_else(|| {
                let path = match_path.unwrap_or_else(|| row.path.to_string_lossy());
                score_match(
                    query,
                    &path,
                    self.normalized_paths.get(index).and_then(Option::as_deref),
                )
                .map(|rank| rank + 3)
            });
            if let Some(rank) = rank {
                total_matches += 1;
                let key = (rank, row.name.len(), index);
                if let Some(heap) = heap.as_mut() {
                    if heap.len() < keep {
                        heap.push(key);
                    } else if heap.peek().is_some_and(|worst| key < *worst) {
                        heap.pop();
                        heap.push(key);
                    }
                } else {
                    scored.push(key);
                }
            }
        }
        if let Some(heap) = heap {
            scored.extend(heap);
        } else if keep < scored.len() {
            scored.select_nth_unstable(keep);
            scored.truncate(keep);
        }
        (scored, total_matches)
    }

    fn row_contains_character(&self, row_index: usize, character: char) -> bool {
        if character.is_ascii() {
            let character = character.to_ascii_lowercase() as usize;
            let word_index = row_index / u64::BITS as usize;
            let bit = 1u64 << (row_index % u64::BITS as usize);
            self.ascii_character_rows[character]
                .get(word_index)
                .is_some_and(|word| word & bit != 0)
        } else {
            self.unicode_character_rows
                .get(&character)
                .is_some_and(|rows| rows.binary_search(&row_index).is_ok())
        }
    }

    #[allow(dead_code)]
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    fn append_rows(&mut self, rows: &mut Vec<SearchRow>) {
        if !rows.is_empty() {
            self.query_generation = self.query_generation.wrapping_add(1);
        }
        for row in rows.drain(..) {
            self.append_row(row);
        }
    }

    fn append_row(&mut self, row: SearchRow) {
        let index = self.rows.len();
        if index.is_multiple_of(u64::BITS as usize) {
            for bitmap in &mut self.ascii_character_rows {
                bitmap.push(0);
            }
        }
        let normalized_name = (!row.name.is_ascii()).then(|| row.name.to_lowercase());
        let path_string = row
            .match_path
            .clone()
            .unwrap_or_else(|| row.path.to_string_lossy().into_owned());
        let normalized_path = (!path_string.is_ascii()).then(|| path_string.to_lowercase());
        let indexed_name = normalized_name.as_deref().unwrap_or(&row.name);
        let indexed_path = normalized_path.as_deref().unwrap_or(&path_string);
        let mut ascii_seen = [0u64; 2];
        let mut non_ascii_seen = Vec::new();

        for character in indexed_name.chars().chain(indexed_path.chars()) {
            if character.is_ascii() {
                let value = character.to_ascii_lowercase() as usize;
                let word = value / u64::BITS as usize;
                let mask = 1u64 << (value % u64::BITS as usize);
                let was_seen = ascii_seen[word] & mask != 0;
                ascii_seen[word] |= mask;
                if !was_seen {
                    self.ascii_character_rows[value][index / u64::BITS as usize] |=
                        1u64 << (index % u64::BITS as usize);
                    self.ascii_character_counts[value] += 1;
                }
            } else if !non_ascii_seen.contains(&character) {
                non_ascii_seen.push(character);
                self.unicode_character_rows
                    .entry(character)
                    .or_default()
                    .push(index);
            }
        }

        self.normalized_names.push(normalized_name);
        self.normalized_paths.push(normalized_path);
        self.rows.push(row);
    }
}

fn set_bit_indices(bitmap: &[u64]) -> impl Iterator<Item = usize> + '_ {
    bitmap
        .iter()
        .copied()
        .enumerate()
        .flat_map(|(word_index, mut word)| {
            std::iter::from_fn(move || {
                if word == 0 {
                    return None;
                }
                let bit = word.trailing_zeros() as usize;
                word &= word - 1;
                Some(word_index * u64::BITS as usize + bit)
            })
        })
}

fn matches_extension(row: &SearchRow, normalized_name: Option<&str>, extension: &str) -> bool {
    if row.is_folder {
        return false;
    }
    let Some((stem, candidate)) = normalized_name.unwrap_or(&row.name).rsplit_once('.') else {
        return false;
    };
    if stem.is_empty() || candidate.is_empty() {
        return false;
    }
    if candidate.is_ascii() && extension.is_ascii() {
        candidate.eq_ignore_ascii_case(extension)
    } else {
        candidate.to_lowercase() == extension
    }
}

/// Background walk returning flattened rows, capped to keep pathological
/// drives and network shares from growing the index without bound.
#[cfg(test)]
pub fn index_folder(root: &Path) -> Vec<SearchRow> {
    index_folder_with_visibility(root, false, false)
}

#[cfg(test)]
fn index_folder_with_visibility(
    root: &Path,
    show_hidden: bool,
    show_system: bool,
) -> Vec<SearchRow> {
    let mut rows = Vec::new();
    index_folder_streaming(
        root,
        show_hidden,
        show_system,
        DEFAULT_MAX_INDEXED_ROWS,
        None,
        |mut batch| {
            rows.append(&mut batch);
            true
        },
    );
    rows
}

/// Walk a root and publish each bounded batch as soon as a directory has been
/// read. The returned flag reports unreadable folders or safety limits.
fn index_folder_streaming(
    root: &Path,
    show_hidden: bool,
    show_system: bool,
    max_rows: usize,
    cancel: Option<&AtomicBool>,
    mut publish: impl FnMut(Vec<SearchRow>) -> bool,
) -> bool {
    // A Windows path tops out near 32K UTF-16 units, so this bound is above
    // the depth of any path the filesystem can return while still stopping
    // pathological reparse-point cycles.
    const MAX_DEPTH: usize = 16_384;
    const BATCH_ROWS: usize = 256;

    let mut incomplete = false;
    let mut indexed_rows = 0usize;
    let mut batch = Vec::with_capacity(BATCH_ROWS);
    let mut stack = vec![(root.to_path_buf(), 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            return incomplete;
        }
        if depth > MAX_DEPTH {
            incomplete = true;
            continue;
        }
        if indexed_rows >= max_rows {
            incomplete = true;
            break;
        }
        let read = match std::fs::read_dir(&dir) {
            Ok(read) => read,
            Err(_) => {
                incomplete = true;
                continue;
            }
        };
        for item in read {
            if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
                return incomplete;
            }
            if indexed_rows >= max_rows {
                incomplete = true;
                break;
            }
            let item = match item {
                Ok(item) => item,
                Err(_) => {
                    incomplete = true;
                    continue;
                }
            };
            let name = item.file_name().to_string_lossy().into_owned();
            let (hidden, system) = entry_attributes(&item, &name);
            if (hidden && !show_hidden) || (system && !show_system) {
                continue;
            }
            let file_type = match item.file_type() {
                Ok(file_type) if !file_type.is_symlink() => file_type,
                Ok(_) => continue,
                Err(_) => {
                    incomplete = true;
                    continue;
                }
            };
            let is_folder = file_type.is_dir();
            batch.push(SearchRow {
                path: item.path(),
                name,
                is_folder,
                match_path: None,
            });
            indexed_rows += 1;
            if is_folder {
                stack.push((item.path(), depth + 1));
            }
            if batch.len() >= BATCH_ROWS {
                let rows = std::mem::replace(&mut batch, Vec::with_capacity(BATCH_ROWS));
                if !publish(rows) {
                    return incomplete;
                }
            }
        }
        if !batch.is_empty() {
            let rows = std::mem::replace(&mut batch, Vec::with_capacity(BATCH_ROWS));
            if !publish(rows) {
                return incomplete;
            }
        }
    }
    incomplete
}

fn entry_attributes(entry: &std::fs::DirEntry, name: &str) -> (bool, bool) {
    let hidden_by_name = name.starts_with('.');
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        let attributes = entry
            .metadata()
            .map_or(0, |metadata| metadata.file_attributes());
        (
            hidden_by_name || attributes & 0x2 != 0,
            attributes & 0x4 != 0,
        )
    }
    #[cfg(not(windows))]
    {
        let _ = entry;
        (hidden_by_name, false)
    }
}

/// Case-insensitive subsequence score: 0 exact prefix, 1 contains, 2 fuzzy.
/// ASCII filenames use byte comparisons; Unicode names use their cached
/// lowercase form.
fn score_match(q: &str, name: &str, normalized_name: Option<&str>) -> Option<u8> {
    if q.is_empty() {
        return None;
    }
    if q.is_ascii() && name.is_ascii() {
        let query = q.as_bytes();
        let candidate = name.as_bytes();
        if candidate
            .get(..query.len())
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(query))
        {
            return Some(0);
        }
        if query.len() <= candidate.len()
            && candidate
                .windows(query.len())
                .any(|part| part.eq_ignore_ascii_case(query))
        {
            return Some(1);
        }
        let mut chars = candidate.iter().copied();
        for query_byte in query {
            if !chars
                .by_ref()
                .any(|byte| byte.eq_ignore_ascii_case(query_byte))
            {
                return None;
            }
        }
        return Some(2);
    }

    let normalized_name = normalized_name.unwrap_or(name);
    if normalized_name.starts_with(q) {
        return Some(0);
    }
    if normalized_name.contains(q) {
        return Some(1);
    }
    let mut chars = normalized_name.chars();
    for query_char in q.chars() {
        if !chars.by_ref().any(|character| character == query_char) {
            return None;
        }
    }
    Some(2)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    #[test]
    fn index_ingestion_is_bounded_per_ui_tick() {
        let (tx, rx) = mpsc::channel();
        for index in 0..8 {
            tx.send(IndexMessage::Rows(vec![SearchRow {
                path: PathBuf::from(format!("file{index}.txt")),
                name: format!("file{index}.txt"),
                is_folder: false,
                match_path: None,
            }]))
            .unwrap();
        }
        tx.send(IndexMessage::Complete { incomplete: false })
            .unwrap();
        let mut index = SearchIndex::new();
        index.rx = Some(rx);
        assert!(index.poll());
        assert_eq!(index.rows.len(), 4);
        assert!(index.scanning());
        index.poll();
        assert_eq!(index.rows.len(), 8);
        index.poll();
        assert!(!index.scanning());
        assert_eq!(index.query("file", None).len(), 8);
    }

    /// A scratch folder that is removed when the guard drops, including when a test panics.
    struct TestDir(PathBuf);

    impl std::ops::Deref for TestDir {
        type Target = Path;

        fn deref(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn fixture() -> TestDir {
        static NEXT_FIXTURE: AtomicU64 = AtomicU64::new(0);
        let dir = TestDir(std::env::temp_dir().join(format!(
            "drift-search-{}-{}",
            std::process::id(),
            NEXT_FIXTURE.fetch_add(1, Ordering::Relaxed)
        )));
        std::fs::create_dir_all(dir.join("pics").join("raw")).unwrap();
        std::fs::write(dir.join("wallpaper-summer.jpg"), "x").unwrap();
        std::fs::write(dir.join("pics").join("wallpaper-winter.jpg"), "x").unwrap();
        std::fs::write(dir.join("pics").join("notes.txt"), "x").unwrap();
        dir
    }

    #[test]
    fn index_finds_flattened_rows() {
        let dir = fixture();
        let rows = index_folder(&dir);
        let names: Vec<&str> = rows.iter().map(|r| r.name.as_str()).collect();
        assert!(names.contains(&"wallpaper-winter.jpg"));
        assert!(names.contains(&"raw"));
    }

    #[test]
    fn index_respects_hidden_visibility_for_files_and_subtrees() {
        let dir = fixture();
        std::fs::create_dir_all(dir.join(".private")).unwrap();
        std::fs::write(dir.join(".secret.txt"), "hidden").unwrap();
        std::fs::write(dir.join(".private").join("buried.txt"), "hidden").unwrap();

        let visible = index_folder(&dir);
        assert!(!visible.iter().any(|row| row.name.starts_with('.')));
        assert!(!visible.iter().any(|row| row.name == "buried.txt"));

        let with_hidden = index_folder_with_visibility(&dir, true, false);
        assert!(with_hidden.iter().any(|row| row.name == ".secret.txt"));
        assert!(with_hidden.iter().any(|row| row.name == ".private"));
        assert!(with_hidden.iter().any(|row| row.name == "buried.txt"));
    }

    #[test]
    fn visibility_setting_change_discards_and_rebuilds_the_index() {
        let dir = fixture();
        std::fs::write(dir.join(".hidden-result.txt"), "hidden").unwrap();
        let mut index = SearchIndex::new();
        index.ensure_indexed(&dir);
        wait_until_indexed(&mut index);
        assert!(!index
            .rows
            .iter()
            .any(|row| row.name == ".hidden-result.txt"));

        assert!(index.set_visibility(true, false));
        assert!(index.rows.is_empty());
        assert!(!index.set_visibility(true, false));
        index.ensure_indexed(&dir);
        wait_until_indexed(&mut index);
        assert!(index
            .rows
            .iter()
            .any(|row| row.name == ".hidden-result.txt"));
    }

    #[test]
    fn indexed_root_sets_combine_matches_without_rebuilding_the_same_scope() {
        let first = fixture();
        let second = TestDir(first.with_file_name(format!(
            "{}-second",
            first.file_name().unwrap().to_string_lossy()
        )));
        std::fs::create_dir_all(&*second).unwrap();
        std::fs::write(first.join("needle-first.txt"), "first").unwrap();
        std::fs::write(second.join("needle-second.txt"), "second").unwrap();

        let mut index = SearchIndex::with_limits(100, 50);
        let roots = vec![first.to_path_buf(), second.to_path_buf()];
        index.ensure_indexed_roots(&roots);
        wait_until_indexed(&mut index);
        let first_results = index.query("needle", None);
        assert_eq!(first_results.len(), 2);
        assert!(first_results
            .iter()
            .any(|row| row.name == "needle-first.txt"));
        assert!(first_results
            .iter()
            .any(|row| row.name == "needle-second.txt"));

        index.ensure_indexed_roots(&roots);
        assert_eq!(index.query("needle", None).len(), 2);
    }

    #[test]
    fn query_cancellation_stops_scoring_without_poisoning_the_query_cache() {
        let dir = fixture();
        let mut index = SearchIndex::new();
        let mut rows = index_folder(&dir);
        index.append_rows(&mut rows);
        let cancel = AtomicBool::new(true);

        let results = index.query_page_cancellable("wallpaper", None, 0, Some(&cancel));

        assert!(results.rows.is_empty());
        assert_eq!(results.total_matches, 0);
        assert_eq!(index.query("wallpaper", None).len(), 2);
    }

    #[test]
    fn query_pages_are_bounded_and_report_remaining_matches() {
        let mut index = SearchIndex::new();
        let mut rows = (0..130)
            .map(|number| SearchRow {
                path: PathBuf::from(format!("C:/fixture/file-{number:03}.txt")),
                name: format!("file-{number:03}.txt"),
                is_folder: false,
                match_path: None,
            })
            .collect();
        index.append_rows(&mut rows);

        let first = index.query_page("file", None, 0);
        let second = index.query_page("file", None, 60);
        let third = index.query_page("file", None, 120);

        assert_eq!(first.rows.len(), 60);
        assert_eq!(first.total_matches, 130);
        assert!(first.matches_truncated);
        assert_eq!(second.offset, 60);
        assert_eq!(second.rows.len(), 60);
        assert!(second.matches_truncated);
        assert_eq!(third.offset, 120);
        assert_eq!(third.rows.len(), 10);
        assert!(!third.matches_truncated);
    }

    #[test]
    fn appended_index_rows_are_visible_to_live_queries() {
        let mut index = SearchIndex::new();
        let mut first = vec![SearchRow {
            path: PathBuf::from("C:/fixture/result-one.txt"),
            name: "result-one.txt".into(),
            is_folder: false,
            match_path: None,
        }];
        index.append_rows(&mut first);
        assert_eq!(index.query("result", None).len(), 1);

        let mut second = vec![SearchRow {
            path: PathBuf::from("C:/fixture/result-two.txt"),
            name: "result-two.txt".into(),
            is_folder: false,
            match_path: None,
        }];
        index.append_rows(&mut second);
        let results = index.query_page("result", None, 0);
        assert_eq!(results.total_matches, 2);
        assert_eq!(results.rows.len(), 2);
    }

    fn wait_until_indexed(index: &mut SearchIndex) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while index.scanning() {
            index.poll();
            assert!(
                std::time::Instant::now() < deadline,
                "search index worker did not finish"
            );
            thread::yield_now();
        }
    }

    #[test]
    fn query_ranks_prefix_first_and_filters_ext() {
        let dir = fixture();
        let mut index = SearchIndex::new();
        let mut rows = index_folder(&dir);
        index.append_rows(&mut rows);
        let hits = index.query("wallpaper", None);
        assert_eq!(hits.len(), 2);
        let jpgs = index.query("wallpaper", Some("jpg"));
        assert_eq!(jpgs.len(), 2);
        let txt = index.query("wallpaper", Some("txt"));
        assert!(txt.is_empty());
        let fuzzy = index.query("wlppr", None);
        assert_eq!(fuzzy.len(), 2);
    }

    #[test]
    fn path_fragments_match_after_filename_matches_and_keep_extension_filtering() {
        let mut index = SearchIndex::new();
        let mut rows = vec![
            SearchRow {
                path: PathBuf::from("C:/fixture/target-folder/notes.md"),
                name: "notes.md".into(),
                is_folder: false,
                match_path: None,
            },
            SearchRow {
                path: PathBuf::from("C:/fixture/other/target.txt"),
                name: "target.txt".into(),
                is_folder: false,
                match_path: None,
            },
        ];
        index.append_rows(&mut rows);

        let hits = index.query("target", None);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].name, "target.txt", "filename prefix keeps its rank");
        assert_eq!(
            hits[1].name, "notes.md",
            "ancestor path fragment is searchable"
        );
        assert_eq!(index.query("target", Some("md"))[0].name, "notes.md");
    }
}

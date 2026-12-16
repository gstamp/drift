//! Read-only, repository-wide Git diffs for the Inspector.
//!
//! The worker keeps repository reads off the UI thread. Each request scans
//! status once, then computes staged and worktree changes for every changed file.

use gix::bstr::{BStr, ByteSlice};
use gix::diff::blob::unified_diff::{
    ConsumeHunk, ContextSize, DiffLineKind as UnifiedLineKind, HunkHeader,
};
use gix::diff::blob::ResourceKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use crate::worker::Worker;

const MAX_DIFF_LINES: usize = 3_000;

/// Why a Git diff could not be read. The message is the text the Inspector
/// shows, so it is kept as written.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct GitError {
    pub kind: GitErrorKind,
    message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum GitErrorKind {
    /// The repository or a Git library call failed, or the path is not in a repository.
    Failed,
    /// The request was superseded, or the worker is shutting down.
    Canceled,
}

impl GitError {
    pub fn new(kind: GitErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    pub fn failed(message: impl Into<String>) -> Self {
        Self::new(GitErrorKind::Failed, message)
    }

    pub fn canceled() -> Self {
        Self::new(GitErrorKind::Canceled, "Git diff request was canceled")
    }

    /// The user-facing text.
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl From<String> for GitError {
    fn from(message: String) -> Self {
        Self::failed(message)
    }
}

impl From<&str> for GitError {
    fn from(message: &str) -> Self {
        Self::failed(message)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffLineKind {
    Added,
    Removed,
    Context,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: DiffLineKind,
    pub text: String,
    pub old_line: Option<usize>,
    pub new_line: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiffChunk {
    Hunk { lines: Vec<DiffLine> },
    Fold { lines: Vec<DiffLine> },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffSection {
    pub chunks: Vec<DiffChunk>,
    pub summary: String,
    pub truncated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffContent {
    pub staged: Option<DiffSection>,
    pub unstaged: Option<DiffSection>,
    pub is_directory: bool,
    pub is_conflict: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectDiff {
    pub files: Vec<ProjectDiffFile>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectDiffFile {
    pub path: PathBuf,
    pub content: DiffContent,
}

/// Keyed by repository root. Batched only so the thread gets the stop flag.
pub type DiffWorker = Worker<PathBuf, PathBuf, Result<ProjectDiff, GitError>>;

pub fn new_diff_worker() -> DiffWorker {
    Worker::batched(
        "drift-git-diff",
        |roots: Vec<PathBuf>, shutdown: &Arc<AtomicBool>| {
            roots
                .iter()
                .map(|root| read_project_diff_with_shutdown(root, shutdown))
                .collect()
        },
    )
}

#[derive(Clone, Copy)]
struct Resource {
    id: gix::hash::ObjectId,
    mode: gix::object::tree::EntryKind,
}

#[derive(Clone, Copy)]
struct DiffContext<'a> {
    repo: &'a gix::Repository,
    index: &'a gix::index::State,
    root: &'a Path,
    shutdown: &'a Arc<AtomicBool>,
}

#[cfg(test)]
fn read_diff(path: &Path) -> Result<DiffContent, GitError> {
    read_diff_with_shutdown(path, &Arc::new(AtomicBool::new(false)))
}

#[cfg(test)]
fn read_diff_with_shutdown(
    path: &Path,
    shutdown: &Arc<AtomicBool>,
) -> Result<DiffContent, GitError> {
    if shutdown.load(Ordering::Acquire) {
        return Err(GitError::canceled());
    }
    let metadata = std::fs::symlink_metadata(path).ok();
    if metadata.as_ref().is_some_and(std::fs::Metadata::is_dir) {
        return Ok(DiffContent {
            staged: None,
            unstaged: None,
            is_directory: true,
            is_conflict: false,
        });
    }

    let repo = gix::discover(path.parent().unwrap_or(path))
        .map_err(|_| "This file is not inside a Git repository.".to_string())?;
    let root = repo
        .workdir()
        .ok_or_else(|| "This Git repository has no working tree.".to_string())?;
    let relative = path
        .strip_prefix(root)
        .map_err(|_| "This file is outside the Git working tree.".to_string())?;
    let relative_bytes = gix::path::into_bstr(relative).map_err(|error| error.to_string())?;
    let relative_bytes = gix::path::to_unix_separators_on_windows(relative_bytes);
    let relative = relative_bytes.as_ref();
    let index = repo
        .index_or_load_from_head_or_empty()
        .map_err(|error| error.to_string())?;

    let is_conflict = [
        gix::index::entry::Stage::Base,
        gix::index::entry::Stage::Ours,
        gix::index::entry::Stage::Theirs,
    ]
    .into_iter()
    .any(|stage| index.entry_by_path_and_stage(relative, stage).is_some());

    if is_conflict {
        return Ok(DiffContent {
            staged: None,
            unstaged: None,
            is_directory: false,
            is_conflict: true,
        });
    }

    let (has_staged, has_unstaged) = changed_sides(&repo, relative, shutdown)?;

    read_file_diff(
        DiffContext {
            repo: &repo,
            index: &index,
            root,
            shutdown,
        },
        relative,
        metadata,
        has_staged,
        has_unstaged,
    )
}

#[cfg(test)]
fn read_project_diff(root: &Path) -> Result<ProjectDiff, GitError> {
    read_project_diff_with_shutdown(root, &Arc::new(AtomicBool::new(false)))
}

fn read_project_diff_with_shutdown(
    root: &Path,
    shutdown: &Arc<AtomicBool>,
) -> Result<ProjectDiff, GitError> {
    if shutdown.load(Ordering::Acquire) {
        return Err(GitError::canceled());
    }
    let repo = gix::discover(root)
        .map_err(|_| "This folder is not inside a Git repository.".to_string())?;
    let workdir = repo
        .workdir()
        .ok_or_else(|| "This Git repository has no working tree.".to_string())?;
    let index = repo
        .index_or_load_from_head_or_empty()
        .map_err(|error| error.to_string())?;

    // Opening the project diff is the explicit point where we expand collapsed
    // untracked directories into their files. Ordinary status remains collapsed.
    let platform = repo
        .status(gix::progress::Discard)
        .map_err(|error| error.to_string())?
        .should_interrupt_owned(Arc::clone(shutdown))
        .index_worktree_options_mut(|options| options.thread_limit = Some(1))
        .untracked_files(gix::status::UntrackedFiles::Files);
    let mut changed = std::collections::HashMap::<gix::bstr::BString, (bool, bool)>::new();
    let items = platform
        .into_iter(std::iter::empty::<gix::bstr::BString>())
        .map_err(|error| error.to_string())?;
    for item in items {
        if shutdown.load(Ordering::Acquire) {
            return Err(GitError::canceled());
        }
        match item.map_err(|error| error.to_string())? {
            gix::status::Item::TreeIndex(change) => {
                changed.entry(change.location().to_owned()).or_default().0 = true;
            }
            gix::status::Item::IndexWorktree(change) => {
                changed.entry(change.rela_path().to_owned()).or_default().1 = true;
            }
        }
    }

    let mut changed: Vec<_> = changed.into_iter().collect();
    changed.sort_by(|(left, _), (right, _)| left.cmp(right));
    let mut files = Vec::with_capacity(changed.len());
    let context = DiffContext {
        repo: &repo,
        index: &index,
        root: workdir,
        shutdown,
    };
    for (relative, (has_staged, has_unstaged)) in changed {
        if shutdown.load(Ordering::Acquire) {
            return Err(GitError::canceled());
        }
        let relative = relative.as_ref();
        let relative_path = gix::path::from_bstr(relative).map_err(|error| error.to_string())?;
        let path = workdir.join(relative_path);
        let metadata = std::fs::symlink_metadata(&path).ok();
        let content = read_file_diff(context, relative, metadata, has_staged, has_unstaged)?;
        files.push(ProjectDiffFile { path, content });
    }
    Ok(ProjectDiff { files })
}

fn read_file_diff(
    context: DiffContext<'_>,
    relative: &BStr,
    metadata: Option<std::fs::Metadata>,
    has_staged: bool,
    has_unstaged: bool,
) -> Result<DiffContent, GitError> {
    if context.shutdown.load(Ordering::Acquire) {
        return Err(GitError::canceled());
    }

    let is_conflict = [
        gix::index::entry::Stage::Base,
        gix::index::entry::Stage::Ours,
        gix::index::entry::Stage::Theirs,
    ]
    .into_iter()
    .any(|stage| {
        context
            .index
            .entry_by_path_and_stage(relative, stage)
            .is_some()
    });
    if is_conflict {
        return Ok(DiffContent {
            staged: None,
            unstaged: None,
            is_directory: false,
            is_conflict: true,
        });
    }

    let tree_entry = context
        .repo
        .head_commit()
        .and_then(|commit| commit.tree())
        .and_then(|tree| {
            let path = gix::path::from_bstr(relative)?;
            tree.lookup_entry_by_path(path)
        })
        .ok()
        .flatten();
    let head_resource = tree_entry.map(|entry| Resource {
        id: entry.object_id(),
        mode: entry.mode().kind(),
    });
    let index_resource = context.index.entry_by_path(relative).and_then(|entry| {
        entry.mode.to_tree_entry_mode().map(|mode| Resource {
            id: entry.id,
            mode: mode.kind(),
        })
    });

    let staged = match (has_staged, head_resource, index_resource) {
        (false, _, _) => None,
        (_, None, None) => None,
        (_, Some(old), Some(new)) if old.id == new.id && old.mode == new.mode => None,
        (_, old, new) => Some(diff_pair(
            context.repo,
            context.index,
            relative,
            old,
            new,
            gix::diff::blob::pipeline::WorktreeRoots::default(),
        )?),
    };

    let exists = metadata
        .as_ref()
        .is_some_and(|metadata| metadata.is_file() || metadata.file_type().is_symlink());
    let unstaged = match (has_unstaged, index_resource, exists) {
        (false, _, _) => None,
        (_, None, false) => None,
        (_, Some(resource), false) => Some(diff_pair(
            context.repo,
            context.index,
            relative,
            Some(resource),
            None,
            gix::diff::blob::pipeline::WorktreeRoots {
                old_root: None,
                new_root: Some(context.root.to_path_buf()),
            },
        )?),
        (_, resource, true) => {
            let Some(metadata) = metadata.as_ref() else {
                return Err(GitError::new(
                    GitErrorKind::Failed,
                    "The worktree file disappeared before it was read.",
                ));
            };
            let worktree_mode = if metadata.file_type().is_symlink() {
                gix::object::tree::EntryKind::Link
            } else {
                resource.map_or(gix::object::tree::EntryKind::Blob, |resource| resource.mode)
            };
            Some(diff_pair(
                context.repo,
                context.index,
                relative,
                resource,
                Some(Resource {
                    id: context.repo.object_hash().null(),
                    mode: worktree_mode,
                }),
                gix::diff::blob::pipeline::WorktreeRoots {
                    old_root: None,
                    new_root: Some(context.root.to_path_buf()),
                },
            )?)
        }
    };

    Ok(DiffContent {
        staged,
        unstaged,
        is_directory: false,
        is_conflict: false,
    })
}

#[cfg(test)]
fn changed_sides(
    repo: &gix::Repository,
    relative: &BStr,
    shutdown: &Arc<AtomicBool>,
) -> Result<(bool, bool), GitError> {
    let platform = repo
        .status(gix::progress::Discard)
        .map_err(|error| error.to_string())?
        .should_interrupt_owned(Arc::clone(shutdown))
        .index_worktree_options_mut(|options| options.thread_limit = Some(1))
        .untracked_files(gix::status::UntrackedFiles::Collapsed);
    let mut staged = false;
    let mut unstaged = false;
    let items = platform
        .into_iter(std::iter::once(relative.to_owned()))
        .map_err(|error| error.to_string())?;
    for item in items {
        match item.map_err(|error| error.to_string())? {
            gix::status::Item::TreeIndex(_) => staged = true,
            gix::status::Item::IndexWorktree(_) => unstaged = true,
        }
    }
    Ok((staged, unstaged))
}

fn diff_pair(
    repo: &gix::Repository,
    index: &gix::index::State,
    relative: &BStr,
    old: Option<Resource>,
    new: Option<Resource>,
    roots: gix::diff::blob::pipeline::WorktreeRoots,
) -> Result<DiffSection, GitError> {
    let blob = gix::object::tree::EntryKind::Blob;
    let null = repo.object_hash().null();
    let old = old.unwrap_or(Resource {
        id: null,
        mode: blob,
    });
    let new = new.unwrap_or(Resource {
        id: null,
        mode: blob,
    });
    let attributes = repo
        .attributes_only(
            index,
            gix::worktree::stack::state::attributes::Source::WorktreeThenIdMapping,
        )
        .map_err(|error| error.to_string())?
        .detach();
    let mut resources = gix::diff::resource_cache(
        repo,
        gix::diff::blob::pipeline::Mode::ToGit,
        attributes,
        roots,
    )
    .map_err(|error| error.to_string())?;
    resources
        .set_resource(
            old.id,
            old.mode,
            relative,
            ResourceKind::OldOrSource,
            &repo.objects,
        )
        .map_err(|error| error.to_string())?;
    resources
        .set_resource(
            new.id,
            new.mode,
            relative,
            ResourceKind::NewOrDestination,
            &repo.objects,
        )
        .map_err(|error| error.to_string())?;

    let diff = gix::object::blob::diff::Platform {
        resource_cache: &mut resources,
    };
    diff.resource_cache
        .options
        .skip_internal_diff_if_external_is_configured = false;
    let outcome = diff
        .resource_cache
        .prepare_diff()
        .map_err(|error| error.to_string())?;
    let (chunks, additions, removals, truncated, binary_summary) = match outcome.operation {
        gix::diff::blob::platform::prepare_diff::Operation::InternalDiff { algorithm } => {
            let input = outcome.interned_input();
            let line_diff = gix::diff::blob::diff_with_slider_heuristics(algorithm, &input);
            let (hunks, truncated) = gix::diff::blob::UnifiedDiff::new(
                &line_diff,
                &input,
                HunkCollector::default(),
                ContextSize::symmetrical(3),
            )
            .consume()
            .map_err(|error| error.to_string())?;
            let chunks = assemble_diff_chunks(&input, hunks, truncated);
            (
                chunks,
                line_diff.count_additions() as usize,
                line_diff.count_removals() as usize,
                truncated,
                None,
            )
        }
        gix::diff::blob::platform::prepare_diff::Operation::SourceOrDestinationIsBinary => {
            let size = |data: gix::diff::blob::platform::resource::Data<'_>| match data {
                gix::diff::blob::platform::resource::Data::Binary { size } => size,
                gix::diff::blob::platform::resource::Data::Buffer { buf, .. } => buf.len() as u64,
                gix::diff::blob::platform::resource::Data::Missing => 0,
            };
            (
                Vec::new(),
                0,
                0,
                false,
                Some(format!(
                    "Binary file changed · {} bytes → {} bytes",
                    size(outcome.old.data),
                    size(outcome.new.data)
                )),
            )
        }
        gix::diff::blob::platform::prepare_diff::Operation::ExternalCommand { .. } => {
            return Err("This file uses an external Git diff driver.".into());
        }
    };

    let summary = binary_summary.unwrap_or_else(|| {
        if additions == 0 && removals == 0 && old.mode != new.mode {
            "File mode changed".into()
        } else if additions == 0 && removals == 0 {
            "No text changes".into()
        } else {
            format!("{additions} additions · {removals} removals")
        }
    });
    if truncated {
        return Ok(DiffSection {
            chunks,
            summary: format!("{summary} · showing first {MAX_DIFF_LINES} changed lines"),
            truncated: true,
        });
    }
    Ok(DiffSection {
        chunks,
        summary,
        truncated: false,
    })
}

struct RawHunk {
    header: HunkHeader,
    lines: Vec<DiffLine>,
}

#[derive(Default)]
struct HunkCollector {
    hunks: Vec<RawHunk>,
    changed_lines: usize,
    truncated: bool,
}

impl ConsumeHunk for HunkCollector {
    type Out = (Vec<RawHunk>, bool);

    fn consume_hunk(
        &mut self,
        header: HunkHeader,
        lines: &[(UnifiedLineKind, &[u8])],
    ) -> std::io::Result<()> {
        if self.truncated {
            return Ok(());
        }
        let mut old_line = header.before_hunk_start as usize;
        let mut new_line = header.after_hunk_start as usize;
        let mut lines_out = Vec::with_capacity(lines.len());
        for (kind, text) in lines {
            let line = match kind {
                UnifiedLineKind::Context => {
                    let line = DiffLine {
                        kind: DiffLineKind::Context,
                        text: text.to_str_lossy().into_owned(),
                        old_line: Some(old_line),
                        new_line: Some(new_line),
                    };
                    old_line += 1;
                    new_line += 1;
                    line
                }
                UnifiedLineKind::Remove => {
                    let line = DiffLine {
                        kind: DiffLineKind::Removed,
                        text: text.to_str_lossy().into_owned(),
                        old_line: Some(old_line),
                        new_line: None,
                    };
                    old_line += 1;
                    line
                }
                UnifiedLineKind::Add => {
                    let line = DiffLine {
                        kind: DiffLineKind::Added,
                        text: text.to_str_lossy().into_owned(),
                        old_line: None,
                        new_line: Some(new_line),
                    };
                    new_line += 1;
                    line
                }
            };
            let is_changed = matches!(line.kind, DiffLineKind::Added | DiffLineKind::Removed);
            if is_changed && self.changed_lines >= MAX_DIFF_LINES {
                self.truncated = true;
                break;
            }
            self.changed_lines += usize::from(is_changed);
            lines_out.push(line);
        }
        if !lines_out.is_empty() {
            self.hunks.push(RawHunk {
                header,
                lines: lines_out,
            });
        }
        Ok(())
    }

    fn finish(self) -> Self::Out {
        (self.hunks, self.truncated)
    }
}

fn assemble_diff_chunks(
    input: &gix::diff::blob::InternedInput<&[u8]>,
    hunks: Vec<RawHunk>,
    truncated: bool,
) -> Vec<DiffChunk> {
    let mut chunks = Vec::new();
    let mut old_cursor = 0usize;
    let mut new_cursor = 0usize;
    for hunk in hunks {
        let old_start = (hunk.header.before_hunk_start as usize).saturating_sub(1);
        let new_start = (hunk.header.after_hunk_start as usize).saturating_sub(1);
        let gap = old_start
            .saturating_sub(old_cursor)
            .min(new_start.saturating_sub(new_cursor));
        if gap > 0 {
            chunks.push(DiffChunk::Fold {
                lines: context_lines(input, old_cursor, new_cursor, gap),
            });
        }
        chunks.push(DiffChunk::Hunk { lines: hunk.lines });
        old_cursor = old_start + hunk.header.before_hunk_len as usize;
        new_cursor = new_start + hunk.header.after_hunk_len as usize;
    }

    if !truncated {
        let gap = input
            .before
            .len()
            .saturating_sub(old_cursor)
            .min(input.after.len().saturating_sub(new_cursor));
        if gap > 0 {
            chunks.push(DiffChunk::Fold {
                lines: context_lines(input, old_cursor, new_cursor, gap),
            });
        }
    }
    chunks
}

fn context_lines(
    input: &gix::diff::blob::InternedInput<&[u8]>,
    old_start: usize,
    new_start: usize,
    count: usize,
) -> Vec<DiffLine> {
    (0..count)
        .map(|offset| DiffLine {
            kind: DiffLineKind::Context,
            text: input.interner[input.before[old_start + offset]]
                .as_bstr()
                .to_str_lossy()
                .into_owned(),
            old_line: Some(old_start + offset + 1),
            new_line: Some(new_start + offset + 1),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn fixture_dir() -> crate::test_support::TestPath {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = crate::test_support::TestPath::new(
            std::env::temp_dir().join(format!("drift-git-diff-{nonce}")),
        );
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn previews_untracked_text_as_additions() {
        let root = fixture_dir();
        gix::init(&root).unwrap();
        let file = root.join("notes.txt");
        fs::write(&file, "first\nsecond\n").unwrap();

        let diff = read_diff(&file).unwrap();
        let section = diff.unstaged.unwrap();
        let lines: Vec<_> = section
            .chunks
            .iter()
            .flat_map(|chunk| match chunk {
                DiffChunk::Hunk { lines } | DiffChunk::Fold { lines } => lines,
            })
            .collect();
        assert_eq!(lines.len(), 2);
        assert!(lines.iter().all(|line| line.kind == DiffLineKind::Added));
        assert_eq!(section.summary, "2 additions · 0 removals");
    }

    #[test]
    fn staged_file_is_not_also_reported_as_a_worktree_change() {
        let root = fixture_dir();
        gix::init(&root).unwrap();
        let file = root.join("clean.txt");
        fs::write(&file, "clean\n").unwrap();

        let repo = gix::discover(&root).unwrap();
        let blob = repo.write_blob(b"clean\n").unwrap().detach();
        let mut index = repo
            .index_or_load_from_head_or_empty()
            .unwrap()
            .into_owned();
        index.dangerously_push_entry(
            gix::index::entry::Stat::default(),
            blob,
            gix::index::entry::Flags::empty(),
            gix::index::entry::Mode::FILE,
            BStr::new(b"clean.txt"),
        );
        index.sort_entries();
        index.write(Default::default()).unwrap();

        let diff = read_diff(&file).unwrap();
        assert!(diff.staged.is_some());
        assert!(diff.unstaged.is_none());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn keeps_staged_and_unstaged_changes_in_separate_sections() {
        let root = fixture_dir();
        gix::init(&root).unwrap();
        let file = root.join("notes.txt");
        fs::write(&file, "first\nstaged\nworktree\n").unwrap();

        let repo = gix::discover(&root).unwrap();
        let staged_blob = repo.write_blob(b"first\nstaged\n").unwrap().detach();
        let mut index = repo
            .index_or_load_from_head_or_empty()
            .unwrap()
            .into_owned();
        index.dangerously_push_entry(
            gix::index::entry::Stat::default(),
            staged_blob,
            gix::index::entry::Flags::empty(),
            gix::index::entry::Mode::FILE,
            BStr::new(b"notes.txt"),
        );
        index.sort_entries();
        index.write(Default::default()).unwrap();

        let diff = read_diff(&file).unwrap();
        let staged = diff.staged.unwrap();
        let unstaged = diff.unstaged.unwrap();
        assert_eq!(staged.summary, "2 additions · 0 removals");
        assert_eq!(unstaged.summary, "1 additions · 0 removals");
        let line = unstaged
            .chunks
            .iter()
            .flat_map(|chunk| match chunk {
                DiffChunk::Hunk { lines } | DiffChunk::Fold { lines } => lines,
            })
            .find(|line| line.kind == DiffLineKind::Added)
            .unwrap();
        assert_eq!(line.text, "worktree");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn summarizes_binary_changes_without_rendering_bytes_as_text() {
        let root = fixture_dir();
        gix::init(&root).unwrap();
        let file = root.join("image.bin");
        fs::write(&file, [0, 1, 2, 0]).unwrap();

        let diff = read_diff(&file).unwrap();
        let section = diff.unstaged.unwrap();
        assert!(section.chunks.is_empty());
        assert!(section.summary.starts_with("Binary file changed"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn unified_diff_folds_unchanged_ranges_and_keeps_line_numbers() {
        let root = fixture_dir();
        gix::init(&root).unwrap();
        let file = root.join("long.txt");
        let before = (1..=100)
            .map(|line| format!("line {line}"))
            .collect::<Vec<_>>();
        let mut after = before.clone();
        after[4] = "changed near top".into();
        after[94] = "changed near bottom".into();
        fs::write(&file, format!("{}\n", after.join("\n"))).unwrap();

        let repo = gix::discover(&root).unwrap();
        let blob = repo
            .write_blob(format!("{}\n", before.join("\n")).as_bytes())
            .unwrap()
            .detach();
        let mut index = repo
            .index_or_load_from_head_or_empty()
            .unwrap()
            .into_owned();
        index.dangerously_push_entry(
            gix::index::entry::Stat::default(),
            blob,
            gix::index::entry::Flags::empty(),
            gix::index::entry::Mode::FILE,
            BStr::new(b"long.txt"),
        );
        index.sort_entries();
        index.write(Default::default()).unwrap();

        let diff = read_diff(&file).unwrap();
        let section = diff.unstaged.unwrap();
        let fold = section
            .chunks
            .iter()
            .filter_map(|chunk| match chunk {
                DiffChunk::Fold { lines } => Some(lines),
                DiffChunk::Hunk { .. } => None,
            })
            .max_by_key(|lines| lines.len())
            .expect("unchanged lines between the two hunks should be folded");
        assert_eq!(fold.len(), 83);
        assert_eq!(fold.first().unwrap().old_line, Some(9));
        assert_eq!(fold.first().unwrap().new_line, Some(9));
        let hunks: Vec<_> = section
            .chunks
            .iter()
            .filter_map(|chunk| match chunk {
                DiffChunk::Hunk { lines } => Some(lines),
                DiffChunk::Fold { .. } => None,
            })
            .collect();
        assert_eq!(hunks.len(), 2);
        assert!(hunks[0]
            .iter()
            .any(|line| { line.kind == DiffLineKind::Added && line.new_line == Some(5) }));
        assert!(hunks[1]
            .iter()
            .any(|line| { line.kind == DiffLineKind::Added && line.new_line == Some(95) }));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn diff_worker_returns_the_project_diff_for_the_requested_root() {
        let root = fixture_dir();
        gix::init(&root).unwrap();
        fs::write(root.join("new.txt"), "new file\n").unwrap();

        let mut worker = new_diff_worker();
        assert!(worker.request(root.to_path_buf(), root.to_path_buf()));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let results = loop {
            let results = worker.drain();
            if !results.is_empty() || std::time::Instant::now() > deadline {
                break results;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        };
        let (key, result) = results.into_iter().next().expect("the diff should arrive");
        assert_eq!(key, root.to_path_buf());
        let project = result.expect("the diff should read");
        assert_eq!(project.files.len(), 1);
        assert!(project.files[0].content.unstaged.is_some());
        assert!(!worker.is_pending(&root.to_path_buf()));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn project_diff_includes_tracked_and_nested_untracked_changes() {
        let root = fixture_dir();
        gix::init(&root).unwrap();
        let tracked = root.join("src/edited.rs");
        fs::create_dir_all(tracked.parent().unwrap()).unwrap();
        fs::write(&tracked, "baseline\nworktree\n").unwrap();

        let repo = gix::discover(&root).unwrap();
        let staged_blob = repo.write_blob(b"baseline\n").unwrap().detach();
        let mut index = repo
            .index_or_load_from_head_or_empty()
            .unwrap()
            .into_owned();
        index.dangerously_push_entry(
            gix::index::entry::Stat::default(),
            staged_blob,
            gix::index::entry::Flags::empty(),
            gix::index::entry::Mode::FILE,
            BStr::new(b"src/edited.rs"),
        );
        index.sort_entries();
        index.write(Default::default()).unwrap();

        let untracked = root.join("new/deep/notes.txt");
        fs::create_dir_all(untracked.parent().unwrap()).unwrap();
        fs::write(&untracked, "new file\n").unwrap();

        let project = read_project_diff(&root).unwrap();
        assert_eq!(project.files.len(), 2);
        let tracked_diff = project
            .files
            .iter()
            .find(|file| file.path == tracked)
            .expect("tracked file should be present");
        assert!(tracked_diff.content.staged.is_some());
        assert!(tracked_diff.content.unstaged.is_some());
        let untracked_diff = project
            .files
            .iter()
            .find(|file| file.path == untracked)
            .expect("nested untracked file should be expanded");
        assert!(untracked_diff.content.staged.is_none());
        assert!(untracked_diff.content.unstaged.is_some());

        fs::remove_dir_all(root).unwrap();
    }
}

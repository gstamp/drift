//! Logical inline rename state and completion ownership. No native editor state lives here.
#[cfg(test)]
#[path = "rename_session_tests.rs"]
mod lifecycle_tests;
use crate::path_remapping::remap_path_prefix;
use crate::rename_commands::{self, FileDates, Insertion};
use crate::rename_text::{Deletion, LinkedEdits, Movement, Selection};
use crate::{PanelId, TabId};
use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Origin {
    pub panel: PanelId,
    pub tab: Option<TabId>,
    pub directory: PathBuf,
}

pub(crate) struct Source {
    pub path: PathBuf,
    pub folder: bool,
    pub dates: FileDates,
}

pub(crate) struct Draft {
    id: u64,
    origin: Origin,
    sources: Vec<(PathBuf, bool)>,
    names: HashMap<PathBuf, String>,
    dates: HashMap<PathBuf, FileDates>,
    edits: LinkedEdits,
}

impl Draft {
    pub fn origin(&self) -> &Origin {
        &self.origin
    }
    pub fn sources(&self) -> &[(PathBuf, bool)] {
        &self.sources
    }
    pub fn names(&self) -> &HashMap<PathBuf, String> {
        &self.names
    }
    pub fn contains(&self, path: &Path) -> bool {
        self.names.contains_key(path)
    }
    pub fn selection(&self, path: &Path) -> Selection {
        self.edits.selection(path)
    }
    fn break_group(&mut self) {
        self.edits.break_group();
    }
    pub fn reconcile_selection(&mut self, path: &Path, actual: Selection, linked: bool) {
        if self.selection(path) == actual {
            return;
        }
        if linked {
            let folder = self
                .sources
                .iter()
                .find(|(source, _)| source == path)
                .is_some_and(|(_, folder)| *folder);
            let selection = LinkedSelection {
                name: self.names[path].clone(),
                folder,
                range: actual.range(),
                cursor: actual.cursor,
            };
            for (target, folder) in &self.sources {
                let (range, cursor) = selection.for_name(&self.names[target], *folder);
                self.edits
                    .set_selection(target, Selection::from_range(range, cursor));
            }
            self.edits.break_group();
        } else {
            self.edits
                .follow_source_selection(&self.names, path, actual);
        }
    }
    pub fn normalize_selection_edges(&mut self) {
        for (path, _) in &self.sources {
            let range = self.edits.selection(path).range();
            self.edits
                .set_selection(path, Selection::from_range(range.clone(), range.end));
        }
        self.edits.break_group();
    }
    pub fn accept_native(&mut self, path: &Path, value: String, selection: Selection, force: bool) {
        self.edits
            .accept_native(&mut self.names, path, value, selection, force);
    }
    pub fn navigate(&mut self, movement: Movement, extend: bool) {
        self.edits.navigate(&self.names, movement, extend);
    }
    pub fn delete(&mut self, deletion: Deletion) {
        self.edits.delete(&mut self.names, deletion);
    }
    pub fn history(&mut self, redo: bool) {
        self.edits.history(&mut self.names, redo);
    }
    pub fn insert(&mut self, values: Vec<String>, whole_names: bool) {
        let values = self
            .sources
            .iter()
            .map(|(path, _)| path.clone())
            .zip(values)
            .collect();
        self.edits.insert(&mut self.names, &values, whole_names);
    }
    pub fn insert_token(
        &mut self,
        insertion: Insertion,
        now: SystemTime,
    ) -> Result<(), crate::rename::RenameError> {
        let values = rename_commands::insertion_values(insertion, &self.sources, &self.dates, now)?;
        self.insert(values, false);
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Direction {
    Previous,
    Next,
}
pub(crate) enum FinishIntent {
    Commit,
    CommitAndAdvance(Direction),
}

pub(crate) struct View {
    pub origin: Option<Origin>,
    pub listing_focused: bool,
}

struct Pending {
    draft: Draft,
    advance: Option<Source>,
}

#[derive(Default)]
pub(crate) struct RenameSession {
    next_id: u64,
    next_ticket: u64,
    current: Option<(u64, Origin)>,
    pending: HashMap<u64, Pending>,
}

pub(crate) struct CommitJob {
    ticket: u64,
    names: Vec<(PathBuf, String)>,
}

pub(crate) struct CompletedRename {
    ticket: u64,
    result: Result<ExecutionResult, crate::rename::RenameError>,
}

struct ExecutionResult {
    operations: Vec<(PathBuf, PathBuf)>,
    unchanged: usize,
    report: crate::rename::RenameCommitReport,
}

pub(crate) struct BatchResult {
    pub origin: Origin,
    pub operations: Vec<(PathBuf, PathBuf)>,
    pub unchanged: usize,
    pub report: crate::rename::RenameCommitReport,
    pub select_completed: bool,
}

pub(crate) enum EditorTransition {
    None,
    Retry(Box<Draft>),
    Start(Source),
}
pub(crate) struct Completion {
    pub batch: Option<BatchResult>,
    pub error: Option<String>,
    pub editor: EditorTransition,
}

impl RenameSession {
    pub fn start(
        &mut self,
        origin: Origin,
        sources: Vec<(PathBuf, bool)>,
        dates: HashMap<PathBuf, FileDates>,
    ) -> Draft {
        // A u64 counter cannot run out in practice, so exhaustion is treated as a bug.
        #[allow(
            clippy::expect_used,
            reason = "u64 ids cannot be exhausted in practice"
        )]
        {
            self.next_id = self
                .next_id
                .checked_add(1)
                .expect("rename session identity exhausted");
        }
        self.current = Some((self.next_id, origin.clone()));
        let names = sources
            .iter()
            .map(|(path, _)| {
                (
                    path.clone(),
                    path.file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned(),
                )
            })
            .collect();
        let edits = LinkedEdits::new(&sources, &names);
        Draft {
            id: self.next_id,
            origin,
            sources,
            names,
            dates,
            edits,
        }
    }

    pub fn cancel(&mut self) {
        self.current = None;
    }

    /// Navigation invalidates continuation even if the user returns before the worker finishes.
    pub fn leave_panel(&mut self, panel: PanelId) {
        if self
            .current
            .as_ref()
            .is_some_and(|(_, origin)| origin.panel == panel)
        {
            self.cancel();
        }
    }

    /// Rows are needed only for apply-and-advance, never for ordinary edits.
    pub fn request(
        &mut self,
        draft: Draft,
        intent: FinishIntent,
        view: &View,
        rows: &[Source],
    ) -> Option<CommitJob> {
        if !self.current.as_ref().is_some_and(|(id, _)| *id == draft.id)
            || view.origin.as_ref() != Some(&draft.origin)
        {
            return None;
        }
        let advance = match intent {
            FinishIntent::Commit => None,
            FinishIntent::CommitAndAdvance(direction) => {
                let mut positions = rows
                    .iter()
                    .enumerate()
                    .filter_map(|(index, row)| draft.contains(&row.path).then_some(index));
                let index = match direction {
                    Direction::Previous => positions.next().and_then(|index| index.checked_sub(1)),
                    Direction::Next => positions.next_back().and_then(|index| index.checked_add(1)),
                };
                index.and_then(|index| rows.get(index)).map(|row| Source {
                    path: row.path.clone(),
                    folder: row.folder,
                    dates: row.dates,
                })
            }
        };
        // A u64 counter cannot run out in practice, so exhaustion is treated as a bug.
        #[allow(
            clippy::expect_used,
            reason = "u64 tickets cannot be exhausted in practice"
        )]
        {
            self.next_ticket = self
                .next_ticket
                .checked_add(1)
                .expect("rename submission identity exhausted");
        }
        let ticket = self.next_ticket;
        let names = draft
            .sources
            .iter()
            .map(|(path, _)| (path.clone(), draft.names[path].clone()))
            .collect();
        self.pending.insert(ticket, Pending { draft, advance });
        Some(CommitJob { ticket, names })
    }

    pub fn complete(&mut self, completed: CompletedRename, view: &View) -> Option<Completion> {
        let Pending {
            mut draft,
            mut advance,
        } = self.pending.remove(&completed.ticket)?;
        let current = self.current.as_ref().is_some_and(|(id, _)| *id == draft.id);
        let same_context = current && view.origin.as_ref() == Some(&draft.origin);
        let can_edit = same_context && view.listing_focused;
        let mut completion = Completion {
            batch: None,
            error: None,
            editor: EditorTransition::None,
        };
        match completed.result {
            Ok(result) => {
                let batch = BatchResult {
                    origin: draft.origin,
                    operations: result.operations,
                    unchanged: result.unchanged,
                    report: result.report,
                    select_completed: same_context,
                };
                if can_edit && batch.report.failures.is_empty() {
                    if let Some(target) = advance.as_mut() {
                        for (from, to) in &batch.operations {
                            if let Some(path) = remap_path_prefix(&target.path, from, to) {
                                target.path = path;
                            }
                        }
                    }
                    if let Some(target) = advance {
                        completion.editor = EditorTransition::Start(target);
                    }
                }
                completion.batch = Some(batch);
                if current {
                    self.current = None;
                }
            }
            Err(error) => {
                completion.error = Some(error.message().to_string());
                if can_edit {
                    draft.break_group();
                    completion.editor = EditorTransition::Retry(Box::new(draft));
                } else if current {
                    self.current = None;
                }
            }
        }
        Some(completion)
    }
}

impl CommitJob {
    pub fn run(self) -> CompletedRename {
        let result = crate::rename::RenamePlan::from_names(&self.names).map(|plan| {
            let report = plan.commit_detailed();
            ExecutionResult {
                operations: plan.ops,
                unchanged: plan.unchanged,
                report,
            }
        });
        CompletedRename {
            ticket: self.ticket,
            result,
        }
    }
}

fn linked_range(
    reference: &str,
    name: &str,
    reference_folder: bool,
    folder: bool,
    range: Range<usize>,
) -> Range<usize> {
    let (start, end) = (range.start, range.end);
    let stem_end = |name: &str| {
        if folder {
            name.len()
        } else {
            Path::new(name)
                .file_stem()
                .map_or(name.len(), |stem| stem.to_string_lossy().len())
        }
    };
    let reference_stem = if reference_folder {
        reference.len()
    } else {
        Path::new(reference)
            .file_stem()
            .map_or(reference.len(), |stem| stem.to_string_lossy().len())
    };
    let target_stem = stem_end(name);
    let boundary = |offset: usize| {
        let characters = reference[..offset].chars().count();
        name.char_indices()
            .nth(characters)
            .map_or(name.len(), |(offset, _)| offset)
    };
    let whole_stem = start == 0 && end == reference_stem;
    let start = if whole_stem {
        0
    } else if start == reference.len() {
        name.len()
    } else if start == reference_stem {
        target_stem
    } else {
        boundary(start)
    };
    let end = if whole_stem {
        target_stem
    } else if end == reference.len() {
        name.len()
    } else if end == reference_stem {
        target_stem
    } else {
        boundary(end)
    }
    .max(start);
    start..end
}

#[derive(Clone, PartialEq, Eq)]
struct LinkedSelection {
    name: String,
    folder: bool,
    range: Range<usize>,
    cursor: usize,
}

impl LinkedSelection {
    fn for_name(&self, name: &str, folder: bool) -> (Range<usize>, usize) {
        let range = linked_range(&self.name, name, self.folder, folder, self.range.clone());
        let cursor = if self.cursor == self.range.start {
            range.start
        } else {
            range.end
        };
        (range, cursor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linked_selections_preserve_stems_unicode_boundaries_and_active_edges() {
        let mut selection = LinkedSelection {
            name: "α.txt".into(),
            folder: false,
            range: 0..2,
            cursor: 0,
        };
        assert_eq!(selection.for_name("long.jpeg", false), (0..4, 0));
        assert_eq!(selection.for_name("folder", true), (0..6, 0));
        selection.cursor = 2;
        assert_eq!(selection.for_name("long.jpeg", false), (0..4, 4));
        selection.range = 2..2;
        assert_eq!(selection.for_name("long.jpeg", false), (4..4, 4));
        selection.name = "αb.txt".into();
        selection.range = 0..2;
        selection.cursor = 2;
        assert_eq!(selection.for_name("🌿c.jpg", false), (0..4, 4));
        selection.range = 7..7;
        selection.cursor = 7;
        assert_eq!(selection.for_name("short.jpeg", false), (10..10, 10));
    }
}

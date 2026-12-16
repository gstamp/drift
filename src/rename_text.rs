//! Per-filename text selections and batch undo, without allocating UI inputs
//! for offscreen names. Native input still owns focused IME composition.
use std::collections::{HashMap, VecDeque};
use std::ops::Range;
use std::path::{Path, PathBuf};
use unicode_segmentation::UnicodeSegmentation;

pub(crate) fn text_change(old: &str, new: &str) -> (usize, usize, String) {
    let prefix = old
        .chars()
        .zip(new.chars())
        .take_while(|(a, b)| a == b)
        .map(|(character, _)| character.len_utf8())
        .sum::<usize>();
    let suffix = old[prefix..]
        .chars()
        .rev()
        .zip(new[prefix..].chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(character, _)| character.len_utf8())
        .sum::<usize>();
    (
        prefix,
        old.len() - suffix,
        new[prefix..new.len() - suffix].to_string(),
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Selection {
    pub anchor: usize,
    pub cursor: usize,
}

impl Selection {
    pub fn at(cursor: usize) -> Self {
        Self {
            anchor: cursor,
            cursor,
        }
    }
    pub fn from_range(range: Range<usize>, cursor: usize) -> Self {
        Self {
            anchor: if cursor == range.start {
                range.end
            } else {
                range.start
            },
            cursor,
        }
    }
    pub fn range(self) -> Range<usize> {
        self.anchor.min(self.cursor)..self.anchor.max(self.cursor)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Movement {
    Left,
    Right,
    WordLeft,
    WordRight,
    Start,
    End,
    All,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Deletion {
    Selection,
    Backward,
    Forward,
    WordBackward,
    WordForward,
    ToStart,
    ToEnd,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EditKind {
    Typing,
    Command,
    Delete(Deletion),
}

struct Patch {
    before: String,
    after: String,
    before_selection: Selection,
    after_selection: Selection,
}

impl Patch {
    fn bytes(&self) -> usize {
        self.before.len() + self.after.len()
    }
}

struct Edit {
    kind: EditKind,
    patches: HashMap<PathBuf, Patch>,
    bytes: usize,
}

const HISTORY_BYTES: usize = 16 * 1024 * 1024;
const HISTORY_STEPS: usize = 64;

pub(crate) struct LinkedEdits {
    selections: HashMap<PathBuf, Selection>,
    undo: VecDeque<Edit>,
    redo: Vec<Edit>,
    bytes: usize,
    coalescing: bool,
}

pub(crate) fn previous_character(text: &str, cursor: usize) -> usize {
    text.grapheme_indices(true)
        .take_while(|(index, _)| *index < cursor)
        .last()
        .map_or(0, |(index, _)| index)
}

fn next_character(text: &str, cursor: usize) -> usize {
    text.grapheme_indices(true)
        .find(|(index, _)| *index > cursor)
        .map_or(text.len(), |(index, _)| index)
}

fn previous_word(text: &str, cursor: usize) -> usize {
    text[..cursor]
        .split_word_bound_indices()
        .rfind(|(_, word)| !word.trim_start().is_empty())
        .map_or(0, |(index, _)| index)
}

fn next_word(text: &str, cursor: usize) -> usize {
    text[cursor..]
        .split_word_bound_indices()
        .find(|(_, word)| !word.trim_start().is_empty())
        .map_or(text.len(), |(index, word)| cursor + index + word.len())
}

/// Map an IME replacement relative to each cursor, rather than relative to the
/// first filename's start. Scalar offsets also preserve partial compositions.
fn relative_offset(
    reference: &str,
    origin: usize,
    offset: usize,
    target: &str,
    cursor: usize,
) -> usize {
    if offset < origin {
        let count = reference[offset..origin].chars().count();
        target[..cursor]
            .char_indices()
            .rev()
            .nth(count.saturating_sub(1))
            .map_or(0, |(index, _)| index)
    } else {
        let count = reference[origin..offset].chars().count();
        target[cursor..]
            .char_indices()
            .nth(count)
            .map_or(target.len(), |(index, _)| cursor + index)
    }
}

impl LinkedEdits {
    pub fn new(sources: &[(PathBuf, bool)], names: &HashMap<PathBuf, String>) -> Self {
        let selections = sources
            .iter()
            .map(|(path, folder)| {
                let name = &names[path];
                let end = if *folder {
                    name.len()
                } else {
                    Path::new(name)
                        .file_stem()
                        .map_or(name.len(), |stem| stem.to_string_lossy().len())
                };
                (
                    path.clone(),
                    Selection {
                        anchor: 0,
                        cursor: end,
                    },
                )
            })
            .collect();
        Self {
            selections,
            undo: VecDeque::new(),
            redo: Vec::new(),
            bytes: 0,
            coalescing: false,
        }
    }

    pub fn selection(&self, path: &Path) -> Selection {
        self.selections[path]
    }
    pub fn set_selection(&mut self, path: &Path, selection: Selection) {
        self.selections.insert(path.to_path_buf(), selection);
    }
    pub fn break_group(&mut self) {
        self.coalescing = false;
    }

    pub fn follow_source_selection(
        &mut self,
        names: &HashMap<PathBuf, String>,
        source: &Path,
        actual: Selection,
    ) {
        let old = self.selection(source);
        let reference = &names[source];
        for (path, selection) in &mut self.selections {
            if path == source {
                *selection = actual;
            } else {
                let name = &names[path];
                *selection = Selection {
                    anchor: relative_offset(
                        reference,
                        old.cursor,
                        actual.anchor,
                        name,
                        selection.cursor,
                    ),
                    cursor: relative_offset(
                        reference,
                        old.cursor,
                        actual.cursor,
                        name,
                        selection.cursor,
                    ),
                };
            }
        }
    }

    pub fn navigate(&mut self, names: &HashMap<PathBuf, String>, movement: Movement, extend: bool) {
        self.break_group();
        for (path, selection) in &mut self.selections {
            let name = &names[path];
            let range = selection.range();
            let cursor = match movement {
                Movement::Left if !extend && !range.is_empty() => range.start,
                Movement::Right if !extend && !range.is_empty() => range.end,
                Movement::Left => previous_character(name, selection.cursor),
                Movement::Right => next_character(name, selection.cursor),
                Movement::WordLeft => previous_word(name, selection.cursor),
                Movement::WordRight => next_word(name, selection.cursor),
                Movement::Start => 0,
                Movement::End | Movement::All => name.len(),
            };
            if movement == Movement::All {
                selection.anchor = 0;
            } else if !extend {
                selection.anchor = cursor;
            }
            selection.cursor = cursor;
        }
    }

    fn edit(
        &mut self,
        names: &mut HashMap<PathBuf, String>,
        kind: EditKind,
        mut change: impl FnMut(&Path, &str, Selection) -> (String, Selection),
    ) {
        let mut patches = HashMap::new();
        for (path, selection) in &mut self.selections {
            let before = &names[path];
            let (after, after_selection) = change(path, before, *selection);
            if before == &after && *selection == after_selection {
                continue;
            }
            patches.insert(
                path.clone(),
                Patch {
                    before: before.clone(),
                    after: after.clone(),
                    before_selection: *selection,
                    after_selection,
                },
            );
            names.insert(path.clone(), after);
            *selection = after_selection;
        }
        if patches.is_empty() {
            return;
        }
        self.bytes -= self.redo.drain(..).map(|edit| edit.bytes).sum::<usize>();
        if self.coalescing
            && kind != EditKind::Command
            && self.undo.back().is_some_and(|edit| edit.kind == kind)
        {
            let Some(edit) = self.undo.back_mut() else {
                return;
            };
            self.bytes -= edit.bytes;
            for (path, patch) in patches {
                if let Some(previous) = edit.patches.get_mut(&path) {
                    edit.bytes -= previous.bytes();
                    previous.after = patch.after;
                    previous.after_selection = patch.after_selection;
                    edit.bytes += previous.bytes();
                } else {
                    edit.bytes += patch.bytes();
                    edit.patches.insert(path, patch);
                }
            }
            self.bytes += edit.bytes;
        } else {
            let bytes = patches.values().map(Patch::bytes).sum();
            self.bytes += bytes;
            self.undo.push_back(Edit {
                kind,
                patches,
                bytes,
            });
        }
        self.coalescing = kind != EditKind::Command;
        // Keep the latest edit even when one very large batch exceeds the cap.
        while self.undo.len() > 1 && (self.bytes > HISTORY_BYTES || self.undo.len() > HISTORY_STEPS)
        {
            let Some(oldest) = self.undo.pop_front() else {
                break;
            };
            self.bytes -= oldest.bytes;
        }
    }

    pub fn accept_native(
        &mut self,
        names: &mut HashMap<PathBuf, String>,
        source: &Path,
        value: String,
        after_selection: Selection,
        force: bool,
    ) {
        let before = names[source].clone();
        if before == value && !force {
            return;
        }
        let source_selection = self.selection(source);
        let selected = source_selection.range();
        let prefix = &before[..selected.start];
        let suffix = &before[selected.end..];
        let replaces_selection = value.starts_with(prefix)
            && value.ends_with(suffix)
            && value.len() >= prefix.len() + suffix.len();
        let (range, replacement) = if replaces_selection {
            (
                selected,
                value[prefix.len()..value.len() - suffix.len()].to_string(),
            )
        } else {
            let (start, end, replacement) = text_change(&before, &value);
            (start..end, replacement)
        };
        let source_insert_end = range.start + replacement.len();
        self.edit(names, EditKind::Typing, |path, name, selection| {
            let target = if path == source {
                range.clone()
            } else if replaces_selection {
                selection.range()
            } else {
                relative_offset(
                    &before,
                    source_selection.cursor,
                    range.start,
                    name,
                    selection.cursor,
                )
                    ..relative_offset(
                        &before,
                        source_selection.cursor,
                        range.end,
                        name,
                        selection.cursor,
                    )
            };
            let mut next = name.to_string();
            next.replace_range(target.clone(), &replacement);
            let end = target.start + replacement.len();
            let after = if path == source {
                after_selection
            } else {
                Selection {
                    anchor: relative_offset(
                        &value,
                        source_insert_end,
                        after_selection.anchor,
                        &next,
                        end,
                    ),
                    cursor: relative_offset(
                        &value,
                        source_insert_end,
                        after_selection.cursor,
                        &next,
                        end,
                    ),
                }
            };
            (next, after)
        });
    }

    pub fn insert(
        &mut self,
        names: &mut HashMap<PathBuf, String>,
        values: &HashMap<PathBuf, String>,
        whole_names: bool,
    ) {
        self.edit(names, EditKind::Command, |path, name, selection| {
            let range = if whole_names {
                0..name.len()
            } else {
                selection.range()
            };
            let value = &values[path];
            let mut next = name.to_string();
            next.replace_range(range.clone(), value);
            (next, Selection::at(range.start + value.len()))
        });
    }

    pub fn delete(&mut self, names: &mut HashMap<PathBuf, String>, deletion: Deletion) {
        self.edit(names, EditKind::Delete(deletion), |_, name, selection| {
            let selected = selection.range();
            let range = if selected.is_empty() {
                let cursor = selection.cursor;
                match deletion {
                    Deletion::Selection => cursor..cursor,
                    Deletion::Backward => previous_character(name, cursor)..cursor,
                    Deletion::Forward => cursor..next_character(name, cursor),
                    Deletion::WordBackward => previous_word(name, cursor)..cursor,
                    Deletion::WordForward => cursor..next_word(name, cursor),
                    Deletion::ToStart => 0..cursor,
                    Deletion::ToEnd => cursor..name.len(),
                }
            } else {
                selected
            };
            let mut next = name.to_string();
            next.replace_range(range.clone(), "");
            (next, Selection::at(range.start))
        });
    }

    pub fn history(&mut self, names: &mut HashMap<PathBuf, String>, redo: bool) -> bool {
        self.break_group();
        let edit = if redo {
            self.redo.pop()
        } else {
            self.undo.pop_back()
        };
        let Some(edit) = edit else { return false };
        for (path, patch) in &edit.patches {
            names.insert(
                path.clone(),
                if redo {
                    patch.after.clone()
                } else {
                    patch.before.clone()
                },
            );
            self.selections.insert(
                path.clone(),
                if redo {
                    patch.after_selection
                } else {
                    patch.before_selection
                },
            );
        }
        if redo {
            self.undo.push_back(edit);
        } else {
            self.redo.push(edit);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(
        first: &str,
        second: &str,
    ) -> (Vec<(PathBuf, bool)>, HashMap<PathBuf, String>, LinkedEdits) {
        let sources = vec![
            (PathBuf::from(first), false),
            (PathBuf::from(second), false),
        ];
        let names = sources
            .iter()
            .map(|(path, _)| (path.clone(), path.to_string_lossy().into_owned()))
            .collect();
        let edits = LinkedEdits::new(&sources, &names);
        (sources, names, edits)
    }

    #[test]
    fn independent_ends_and_noop_primary_deletion_keep_other_cursors_editable() {
        let (sources, mut names, mut edits) = fixture("a.txt", "much-longer-name.jpeg");
        edits.navigate(&names, Movement::End, false);
        for _ in 0..7 {
            edits.navigate(&names, Movement::Left, false);
        }
        assert_eq!(edits.selection(&sources[0].0).cursor, 0);
        assert_eq!(edits.selection(&sources[1].0).cursor, 14);
        edits.delete(&mut names, Deletion::Backward);
        assert_eq!(names[&sources[0].0], "a.txt");
        assert_eq!(names[&sources[1].0], "much-longer-nme.jpeg");
        assert!(edits.history(&mut names, false));
        assert_eq!(names[&sources[1].0], "much-longer-name.jpeg");
        assert!(edits.history(&mut names, true));
        assert_eq!(names[&sources[1].0], "much-longer-nme.jpeg");
    }

    #[test]
    fn undo_restores_different_names_and_redo_reapplies_one_typing_run() {
        let (sources, mut names, mut edits) = fixture("a.txt", "long.jpeg");
        edits.accept_native(
            &mut names,
            &sources[0].0,
            "s.txt".into(),
            Selection::at(1),
            false,
        );
        edits.accept_native(
            &mut names,
            &sources[0].0,
            "shared.txt".into(),
            Selection::at(6),
            false,
        );
        assert_eq!(names[&sources[1].0], "shared.jpeg");
        edits.history(&mut names, false);
        assert_eq!(names[&sources[0].0], "a.txt");
        assert_eq!(names[&sources[1].0], "long.jpeg");
        edits.history(&mut names, true);
        assert_eq!(names[&sources[0].0], "shared.txt");
        assert_eq!(names[&sources[1].0], "shared.jpeg");
    }

    #[test]
    fn word_selection_and_unicode_grapheme_deletion_preserve_each_extension() {
        let (sources, mut names, mut edits) = fixture("red blue.txt", "several-long_words.jpeg");
        edits.navigate(&names, Movement::Right, false);
        edits.navigate(&names, Movement::WordLeft, true);
        assert_eq!(
            &names[&sources[0].0][edits.selection(&sources[0].0).range()],
            "blue"
        );
        assert_eq!(
            &names[&sources[1].0][edits.selection(&sources[1].0).range()],
            "long_words"
        );
        edits.delete(&mut names, Deletion::Selection);
        assert_eq!(names[&sources[0].0], "red .txt");
        assert_eq!(names[&sources[1].0], "several-.jpeg");
        edits.history(&mut names, false);
        assert_eq!(
            edits.selection(&sources[0].0),
            Selection {
                anchor: 8,
                cursor: 4
            }
        );
        let (sources, mut names, mut edits) = fixture("e\u{301}.txt", "👨‍👩‍👧‍👦.jpeg");
        edits.navigate(&names, Movement::Right, false);
        edits.delete(&mut names, Deletion::Backward);
        assert_eq!(names[&sources[0].0], ".txt");
        assert_eq!(names[&sources[1].0], ".jpeg");
        edits.history(&mut names, false);
        assert_eq!(names[&sources[0].0], "e\u{301}.txt");
        assert_eq!(names[&sources[1].0], "👨‍👩‍👧‍👦.jpeg");
    }

    #[test]
    fn composition_replacements_follow_each_insertion_and_undo_as_a_batch() {
        let (sources, mut names, mut edits) = fixture("a.txt", "long.jpeg");
        edits.navigate(&names, Movement::Right, false);
        edits.accept_native(
            &mut names,
            &sources[0].0,
            "aあ.txt".into(),
            Selection::at(4),
            false,
        );
        edits.accept_native(
            &mut names,
            &sources[0].0,
            "aい.txt".into(),
            Selection::at(4),
            false,
        );
        assert_eq!(names[&sources[0].0], "aい.txt");
        assert_eq!(names[&sources[1].0], "longい.jpeg");
        edits.history(&mut names, false);
        assert_eq!(names[&sources[1].0], "long.jpeg");
    }

    #[test]
    fn identical_primary_replacement_still_changes_and_restores_other_names() {
        let (sources, mut names, mut edits) = fixture("a.txt", "different.jpeg");
        edits.accept_native(
            &mut names,
            &sources[0].0,
            "a.txt".into(),
            Selection::at(1),
            true,
        );
        assert_eq!(names[&sources[1].0], "a.jpeg");
        edits.history(&mut names, false);
        assert_eq!(names[&sources[1].0], "different.jpeg");
    }
}

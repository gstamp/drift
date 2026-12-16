use crate::{config, fs, FileEntry};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

type FileIdentity = (u32, u64);

pub(super) struct ExternalSelectionSnapshot {
    pub(super) directory: Option<PathBuf>,
    pub(super) previous_rows: Vec<FileEntry>,
    pub(super) selected_rows: Vec<FileEntry>,
    pub(super) preview: Option<FileEntry>,
    pub(super) expanded_rows: HashMap<PathBuf, Vec<FileEntry>>,
    pub(super) tree_selected: Vec<(PathBuf, FileEntry)>,
    pub(super) tree_anchor: Option<(PathBuf, FileEntry)>,
    pub(super) tree_anchor_changed: bool,
}

pub(super) struct InactiveTabRefresh {
    pub(super) tab_id: crate::tabs::TabId,
    pub(super) tab_generation: u64,
    pub(super) directory: PathBuf,
    pub(super) previous_rows: Option<Vec<FileEntry>>,
    pub(super) previous_tree_rows: HashMap<PathBuf, Vec<FileEntry>>,
    pub(super) tab_state: config::ClosedTab,
}

pub(super) struct ActivePanelRestoration {
    pub(super) selected_indices: Vec<usize>,
    pub(super) selection_anchor: Option<usize>,
    pub(super) preview_index: Option<usize>,
    pub(super) tree_selected_paths: Vec<PathBuf>,
    pub(super) tree_selection_anchor: Option<PathBuf>,
}

/// Restores row-based state after listings have been replaced.
///
/// The app seeds known identities from its cache. Identities not present there
/// are read lazily and cached for the duration of this reconciliation batch.
pub(super) struct Reconciliation {
    identity_cache: HashMap<PathBuf, Option<FileIdentity>>,
}

impl Reconciliation {
    pub(super) fn new(known_identities: &HashMap<PathBuf, FileIdentity>) -> Self {
        Self {
            identity_cache: known_identities
                .iter()
                .map(|(path, identity)| (path.clone(), Some(*identity)))
                .collect(),
        }
    }

    pub(super) fn restore_active_panel(
        &mut self,
        snapshot: &ExternalSelectionSnapshot,
        current_rows: &[(usize, FileEntry)],
        current_tree_rows: &HashMap<PathBuf, Vec<FileEntry>>,
        mut tree_selected_paths: Vec<PathBuf>,
        current_tree_selection_anchor: Option<PathBuf>,
    ) -> ActivePanelRestoration {
        let selected_indices = snapshot
            .selected_rows
            .iter()
            .filter_map(|entry| {
                self.reloaded_entry_index(
                    entry,
                    &snapshot.previous_rows,
                    current_rows,
                    snapshot.directory.as_deref(),
                )
            })
            .collect::<Vec<_>>();
        let preview_index = snapshot.preview.as_ref().and_then(|entry| {
            self.reloaded_entry_index(
                entry,
                &snapshot.previous_rows,
                current_rows,
                snapshot.directory.as_deref(),
            )
        });

        for (old_path, old_entry) in &snapshot.tree_selected {
            let Some(parent) = old_path.parent() else {
                continue;
            };
            let Some(previous_rows) = snapshot.expanded_rows.get(parent) else {
                continue;
            };
            let Some(rows) = current_tree_rows.get(parent) else {
                continue;
            };
            if let Some(position) = tree_selected_paths.iter().position(|path| path == old_path) {
                if let Some(new_path) =
                    self.reloaded_entry_path(old_path, old_entry, previous_rows, rows)
                {
                    tree_selected_paths[position] = new_path;
                } else {
                    tree_selected_paths.remove(position);
                }
            }
        }
        let mut unique_tree_paths = HashSet::new();
        tree_selected_paths.retain(|path| unique_tree_paths.insert(path.clone()));

        let tree_selection_anchor = if snapshot.tree_anchor_changed {
            snapshot
                .tree_anchor
                .as_ref()
                .and_then(|(old_path, old_entry)| {
                    let parent = old_path.parent()?;
                    let previous_rows = snapshot.expanded_rows.get(parent)?;
                    let current_rows = current_tree_rows.get(parent)?;
                    self.reloaded_entry_path(old_path, old_entry, previous_rows, current_rows)
                })
                .or_else(|| tree_selected_paths.last().cloned())
        } else {
            current_tree_selection_anchor
        };

        ActivePanelRestoration {
            selection_anchor: selected_indices.last().copied(),
            preview_index: preview_index.filter(|index| selected_indices.contains(index)),
            selected_indices,
            tree_selected_paths,
            tree_selection_anchor,
        }
    }

    pub(super) fn restore_inactive_tab(
        &mut self,
        snapshot: &mut InactiveTabRefresh,
        current_rows: &HashMap<PathBuf, Vec<FileEntry>>,
    ) {
        if let Some(previous_rows) = snapshot.previous_rows.as_ref() {
            let rows = current_rows
                .get(&snapshot.directory)
                .cloned()
                .unwrap_or_default();
            let indexed_rows = rows.into_iter().enumerate().collect::<Vec<_>>();
            snapshot.tab_state.selected_names = snapshot
                .tab_state
                .selected_names
                .iter()
                .filter_map(|name| {
                    self.reloaded_entry_name(
                        name,
                        previous_rows,
                        &indexed_rows,
                        &snapshot.directory,
                    )
                })
                .collect();
            snapshot.tab_state.selection_anchor_name = snapshot
                .tab_state
                .selection_anchor_name
                .as_deref()
                .and_then(|name| {
                    self.reloaded_entry_name(
                        name,
                        previous_rows,
                        &indexed_rows,
                        &snapshot.directory,
                    )
                });
            snapshot.tab_state.preview_name =
                snapshot.tab_state.preview_name.as_deref().and_then(|name| {
                    self.reloaded_entry_name(
                        name,
                        previous_rows,
                        &indexed_rows,
                        &snapshot.directory,
                    )
                });
        }

        snapshot.tab_state.tree_selected_paths = snapshot
            .tab_state
            .tree_selected_paths
            .iter()
            .filter_map(|path| {
                self.reloaded_tree_path(Path::new(path), &snapshot.previous_tree_rows, current_rows)
                    .map(|path| path.to_string_lossy().into_owned())
            })
            .collect();
        snapshot.tab_state.tree_selection_anchor = snapshot
            .tab_state
            .tree_selection_anchor
            .as_deref()
            .and_then(|path| {
                self.reloaded_tree_path(Path::new(path), &snapshot.previous_tree_rows, current_rows)
                    .map(|path| path.to_string_lossy().into_owned())
            });
    }

    fn reloaded_entry_index(
        &mut self,
        previous: &FileEntry,
        previous_rows: &[FileEntry],
        current_rows: &[(usize, FileEntry)],
        directory: Option<&Path>,
    ) -> Option<usize> {
        // A still-existing path is the strongest refresh match. Metadata may
        // change in place, especially on network and removable volumes where
        // stable file identity is unavailable.
        if let Some(index) = current_rows
            .iter()
            .find(|(_, entry)| entry.view.name == previous.view.name)
            .map(|(index, _)| *index)
        {
            return Some(index);
        }

        if let Some(directory) = directory {
            if let Some(identity) = self.cached_file_identity(previous, directory) {
                let previous_identity_count = previous_rows
                    .iter()
                    .filter(|entry| self.cached_file_identity(entry, directory) == Some(identity))
                    .count();
                if previous_identity_count == 1 {
                    let previous_names: HashSet<String> = previous_rows
                        .iter()
                        .map(|entry| entry.view.name.to_string())
                        .collect();
                    let mut renamed_matches = current_rows.iter().filter(|(_, entry)| {
                        !previous_names.contains(entry.view.name.as_ref())
                            && entry.is_folder == previous.is_folder
                            && entry.view.created == previous.view.created
                            && self.cached_file_identity(entry, directory) == Some(identity)
                    });
                    let renamed_index = renamed_matches.next().map(|(index, _)| *index);
                    if renamed_matches.next().is_none() && renamed_index.is_some() {
                        return renamed_index;
                    }
                }
            }
        }

        let fingerprint = external_rename_fingerprint(previous)?;
        let previous_names: HashSet<String> = previous_rows
            .iter()
            .map(|entry| entry.view.name.to_string())
            .collect();
        let previous_matches = previous_rows
            .iter()
            .filter(|entry| external_rename_fingerprint(entry).as_ref() == Some(&fingerprint))
            .count();
        if previous_matches != 1 {
            return None;
        }

        let mut renamed_matches = current_rows.iter().filter(|(_, entry)| {
            !previous_names.contains(entry.view.name.as_ref())
                && external_rename_fingerprint(entry).as_ref() == Some(&fingerprint)
        });
        let renamed_index = renamed_matches.next().map(|(index, _)| *index);
        if renamed_matches.next().is_none() {
            renamed_index
        } else {
            None
        }
    }

    fn reloaded_entry_name(
        &mut self,
        name: &str,
        previous_rows: &[FileEntry],
        current_rows: &[(usize, FileEntry)],
        directory: &Path,
    ) -> Option<String> {
        let previous = previous_rows
            .iter()
            .find(|entry| entry.view.name.as_ref() == name)?;
        let index =
            self.reloaded_entry_index(previous, previous_rows, current_rows, Some(directory))?;
        current_rows
            .iter()
            .find(|(current_index, _)| *current_index == index)
            .map(|(_, entry)| entry.view.name.to_string())
    }

    fn reloaded_entry_path(
        &mut self,
        old_path: &Path,
        old_entry: &FileEntry,
        previous_rows: &[FileEntry],
        current_rows: &[FileEntry],
    ) -> Option<PathBuf> {
        let parent = old_path.parent()?;
        let indexed_current_rows = current_rows.iter().cloned().enumerate().collect::<Vec<_>>();
        let index = self.reloaded_entry_index(
            old_entry,
            previous_rows,
            &indexed_current_rows,
            Some(parent),
        )?;
        indexed_current_rows
            .iter()
            .find(|(current_index, _)| *current_index == index)
            .map(|(_, entry)| parent.join(entry.view.name.as_ref()))
    }

    fn reloaded_tree_path(
        &mut self,
        path: &Path,
        previous_rows: &HashMap<PathBuf, Vec<FileEntry>>,
        current_rows: &HashMap<PathBuf, Vec<FileEntry>>,
    ) -> Option<PathBuf> {
        let parent = path.parent()?;
        let Some(previous_directory_rows) = previous_rows.get(parent) else {
            return Some(path.to_path_buf());
        };
        let Some(current_directory_rows) = current_rows.get(parent) else {
            return Some(path.to_path_buf());
        };
        let name = path.file_name()?.to_string_lossy();
        let indexed_current_rows = current_directory_rows
            .iter()
            .cloned()
            .enumerate()
            .collect::<Vec<_>>();
        self.reloaded_entry_name(
            &name,
            previous_directory_rows,
            &indexed_current_rows,
            parent,
        )
        .map(|name| parent.join(name))
    }

    fn cached_file_identity(
        &mut self,
        entry: &FileEntry,
        directory: &Path,
    ) -> Option<FileIdentity> {
        if entry.path.is_some() {
            return None;
        }
        let path = directory.join(entry.view.name.as_ref());
        *self
            .identity_cache
            .entry(path.clone())
            .or_insert_with(|| fs::file_identity(&path))
    }
}

fn external_rename_fingerprint(entry: &FileEntry) -> Option<ExternalRenameFingerprint> {
    if entry.path.is_some() || entry.view.created.as_ref() == "--" || entry.mord == 0 {
        return None;
    }
    if entry.is_folder != entry.size_bytes.is_none() {
        return None;
    }
    Some(ExternalRenameFingerprint {
        is_folder: entry.is_folder,
        created: entry.view.created.to_string(),
        modified_seconds: entry.mord,
        size_bytes: entry.size_bytes,
    })
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct ExternalRenameFingerprint {
    is_folder: bool,
    created: String,
    modified_seconds: u64,
    size_bytes: Option<u64>,
}

pub(super) fn cached_tree_entry_for_path(
    path: &Path,
    datasets: &HashMap<String, Vec<FileEntry>>,
) -> Option<FileEntry> {
    let parent = path.parent()?;
    let name = path.file_name()?.to_string_lossy();
    datasets
        .get(parent.to_string_lossy().as_ref())?
        .iter()
        .find(|entry| entry.view.name.as_ref() == name.as_ref())
        .cloned()
}

#[cfg(test)]
mod tests {
    use super::{ExternalSelectionSnapshot, InactiveTabRefresh, Reconciliation};
    use crate::{config, EntryView, FileEntry};
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};

    fn entry(
        name: &str,
        created: &str,
        modified_seconds: u64,
        size_bytes: Option<u64>,
    ) -> FileEntry {
        FileEntry {
            view: EntryView {
                name: name.into(),
                kind: "File".into(),
                created: created.into(),
                modified: "--".into(),
                accessed: "--".into(),
                deleted: "--".into(),
                original_location: "--".into(),
                folders: "--".into(),
                files: "--".into(),
                filesystem: "--".into(),
                free_space: "--".into(),
                size: "--".into(),
                volume_usage: "--".into(),
                folder_usage: "--".into(),
            },
            path: None,
            portable_target: None,
            created_secs: None,
            accessed_secs: None,
            deleted_secs: None,
            mord: modified_seconds,
            modified_time: None,
            size_bytes,
            size_mb: 0.0,
            folder_totals: None,
            volume_bytes: None,
            is_folder: false,
            cloud_status: crate::cloud_sync::CloudFileStatus::default(),
        }
    }

    fn empty_tab_state(path: &Path) -> config::ClosedTab {
        let mut state: config::ClosedTab =
            serde_json::from_str("{\"path\":\"\"}").expect("deserialize closed tab defaults");
        state.path = path.to_string_lossy().into_owned();
        state
    }

    #[test]
    fn same_name_wins_even_when_metadata_changes() {
        let previous = entry("report.txt", "created", 10, Some(10));
        let current = entry("report.txt", "changed", 20, Some(99));
        let snapshot = ExternalSelectionSnapshot {
            directory: None,
            previous_rows: vec![previous.clone()],
            selected_rows: vec![previous],
            preview: None,
            expanded_rows: HashMap::new(),
            tree_selected: Vec::new(),
            tree_anchor: None,
            tree_anchor_changed: false,
        };
        let mut reconciliation = Reconciliation::new(&HashMap::new());
        let restored = reconciliation.restore_active_panel(
            &snapshot,
            &[(4, current)],
            &HashMap::new(),
            Vec::new(),
            None,
        );
        assert_eq!(restored.selected_indices, vec![4]);
    }

    #[test]
    fn active_panel_restore_reconciles_selection_preview_and_tree_paths() {
        let directory = PathBuf::from("refresh-root");
        let previous = entry("before.txt", "created", 10, Some(10));
        let current = entry("after.txt", "created", 10, Some(10));
        let old_path = directory.join("before.txt");
        let new_path = directory.join("after.txt");
        let snapshot = ExternalSelectionSnapshot {
            directory: Some(directory.to_path_buf()),
            previous_rows: vec![previous.clone()],
            selected_rows: vec![previous.clone()],
            preview: Some(previous.clone()),
            expanded_rows: HashMap::from([(directory.clone(), vec![previous.clone()])]),
            tree_selected: vec![(old_path.clone(), previous.clone())],
            tree_anchor: Some((old_path.clone(), previous)),
            tree_anchor_changed: true,
        };
        let current_tree_rows = HashMap::from([(directory, vec![current.clone()])]);
        let mut reconciliation = Reconciliation::new(&HashMap::new());
        let restored = reconciliation.restore_active_panel(
            &snapshot,
            &[(7, current)],
            &current_tree_rows,
            vec![old_path.clone()],
            Some(old_path),
        );

        assert_eq!(restored.selected_indices, vec![7]);
        assert_eq!(restored.selection_anchor, Some(7));
        assert_eq!(restored.preview_index, Some(7));
        assert_eq!(restored.tree_selected_paths, vec![new_path.clone()]);
        assert_eq!(restored.tree_selection_anchor, Some(new_path));
    }

    #[test]
    fn ambiguous_fingerprint_does_not_restore_a_row() {
        let previous = entry("before.txt", "created", 10, Some(10));
        let current_a = entry("after-a.txt", "created", 10, Some(10));
        let current_b = entry("after-b.txt", "created", 10, Some(10));
        let snapshot = ExternalSelectionSnapshot {
            directory: None,
            previous_rows: vec![previous.clone()],
            selected_rows: vec![previous],
            preview: None,
            expanded_rows: HashMap::new(),
            tree_selected: Vec::new(),
            tree_anchor: None,
            tree_anchor_changed: false,
        };
        let mut reconciliation = Reconciliation::new(&HashMap::new());
        let restored = reconciliation.restore_active_panel(
            &snapshot,
            &[(0, current_a), (1, current_b)],
            &HashMap::new(),
            Vec::new(),
            None,
        );
        assert!(restored.selected_indices.is_empty());
    }

    #[test]
    fn inactive_tab_restore_reconciles_row_names_and_tree_paths() {
        let directory = PathBuf::from("inactive-root");
        let previous = entry("before.txt", "created", 10, Some(10));
        let current = entry("after.txt", "created", 10, Some(10));
        let old_path = directory.join("before.txt");
        let new_path = directory.join("after.txt");
        let mut tab_state = empty_tab_state(&directory);
        tab_state.selected_names = vec!["before.txt".into()];
        tab_state.selection_anchor_name = Some("before.txt".into());
        tab_state.preview_name = Some("before.txt".into());
        tab_state.tree_selected_paths = vec![old_path.to_string_lossy().into_owned()];
        tab_state.tree_selection_anchor = Some(old_path.to_string_lossy().into_owned());
        let mut snapshot = InactiveTabRefresh {
            tab_id: crate::tabs::TabId::from(1),
            tab_generation: 1,
            directory: directory.clone(),
            previous_rows: Some(vec![previous.clone()]),
            previous_tree_rows: HashMap::from([(directory.clone(), vec![previous])]),
            tab_state,
        };
        let current_rows = HashMap::from([(directory, vec![current])]);
        let mut reconciliation = Reconciliation::new(&HashMap::new());
        reconciliation.restore_inactive_tab(&mut snapshot, &current_rows);

        assert_eq!(snapshot.tab_state.selected_names, vec!["after.txt"]);
        assert_eq!(
            snapshot.tab_state.selection_anchor_name.as_deref(),
            Some("after.txt")
        );
        assert_eq!(
            snapshot.tab_state.preview_name.as_deref(),
            Some("after.txt")
        );
        assert_eq!(
            snapshot.tab_state.tree_selected_paths,
            vec![new_path.to_string_lossy().into_owned()]
        );
        assert_eq!(
            snapshot.tab_state.tree_selection_anchor.as_deref(),
            Some(new_path.to_string_lossy().as_ref())
        );
    }

    #[cfg(windows)]
    #[test]
    fn unique_file_identity_restores_a_renamed_row() {
        use std::sync::atomic::{AtomicU64, Ordering};

        static NEXT_DIR: AtomicU64 = AtomicU64::new(0);
        let directory = crate::test_support::TestPath::new(std::env::temp_dir().join(format!(
            "drift-refresh-identity-{}-{}",
            std::process::id(),
            NEXT_DIR.fetch_add(1, Ordering::Relaxed)
        )));
        std::fs::create_dir_all(&directory).unwrap();
        let old_path = directory.join("before.txt");
        let new_path = directory.join("after.txt");
        std::fs::write(&old_path, "unique identity").unwrap();
        let identity = crate::fs::file_identity(&old_path).unwrap();
        std::fs::rename(&old_path, &new_path).unwrap();

        let previous = entry("before.txt", "--", 0, Some(15));
        let current = entry("after.txt", "--", 0, Some(15));
        let snapshot = ExternalSelectionSnapshot {
            directory: Some(directory.to_path_buf()),
            previous_rows: vec![previous.clone()],
            selected_rows: vec![previous],
            preview: None,
            expanded_rows: HashMap::new(),
            tree_selected: Vec::new(),
            tree_anchor: None,
            tree_anchor_changed: false,
        };
        let known_identities = HashMap::from([(old_path, identity)]);
        let mut reconciliation = Reconciliation::new(&known_identities);
        let restored = reconciliation.restore_active_panel(
            &snapshot,
            &[(3, current)],
            &HashMap::new(),
            Vec::new(),
            None,
        );

        assert_eq!(restored.selected_indices, vec![3]);
    }
}

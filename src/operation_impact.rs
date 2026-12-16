//! Describes the folders changed by a filesystem mutation.
//!
//! Operation producers identify affected listings at the file-operation
//! boundary. The window uses this value to invalidate cached rows and to
//! remap open paths after moves.
use std::collections::HashSet;
use std::path::{Path, PathBuf};

pub(crate) use crate::model::MutationImpact;

impl MutationImpact {
    pub(crate) fn from_changed_paths(
        changed_paths: impl IntoIterator<Item = PathBuf>,
        path_moves: impl IntoIterator<Item = (PathBuf, PathBuf)>,
    ) -> Self {
        let mut locations = Vec::new();
        for path in changed_paths {
            if let Some(parent) = path.parent() {
                locations.push(parent.to_path_buf());
            }
        }
        Self::from_locations(locations, path_moves)
    }

    pub(crate) fn from_locations(
        locations: impl IntoIterator<Item = PathBuf>,
        path_moves: impl IntoIterator<Item = (PathBuf, PathBuf)>,
    ) -> Self {
        let mut unique_locations = Vec::new();
        let mut seen_locations = HashSet::new();
        for location in locations {
            if seen_locations.insert(path_key(&location)) {
                unique_locations.push(location);
            }
        }
        let mut unique_moves = Vec::new();
        let mut seen_moves = HashSet::new();
        for (from, to) in path_moves {
            if let Some(parent) = from.parent() {
                let parent = parent.to_path_buf();
                if seen_locations.insert(path_key(&parent)) {
                    unique_locations.push(parent);
                }
            }
            if let Some(parent) = to.parent() {
                let parent = parent.to_path_buf();
                if seen_locations.insert(path_key(&parent)) {
                    unique_locations.push(parent);
                }
            }
            if seen_moves.insert((path_key(&from), path_key(&to))) {
                unique_moves.push((from, to));
            }
        }
        let subtree_roots = unique_paths(
            unique_moves
                .iter()
                .flat_map(|(from, to)| [from.clone(), to.clone()]),
        );
        let location_keys = unique_locations.iter().map(|path| path_key(path)).collect();
        let subtree_root_keys = subtree_roots.iter().map(|path| path_key(path)).collect();
        if unique_locations.is_empty() && unique_moves.is_empty() {
            Self::NoChange
        } else {
            Self::Known {
                locations: unique_locations,
                location_keys,
                path_moves: unique_moves,
                subtree_roots,
                subtree_root_keys,
            }
        }
    }

    /// A change that invalidates one folder's subtree, with no listing rows
    /// of its own named.
    pub(crate) fn subtree(path: PathBuf) -> Self {
        Self::NoChange.with_subtree_root(path)
    }

    pub(crate) fn with_subtree_root(self, path: PathBuf) -> Self {
        self.with_subtree_roots([path])
    }

    pub(crate) fn with_subtree_roots(self, roots: impl IntoIterator<Item = PathBuf>) -> Self {
        match self {
            Self::NoChange => {
                let subtree_roots = unique_paths(roots);
                if subtree_roots.is_empty() {
                    return Self::NoChange;
                }
                let subtree_root_keys = subtree_roots.iter().map(|path| path_key(path)).collect();
                Self::Known {
                    locations: Vec::new(),
                    location_keys: HashSet::new(),
                    path_moves: Vec::new(),
                    subtree_roots,
                    subtree_root_keys,
                }
            }
            Self::Known {
                locations,
                location_keys,
                path_moves,
                mut subtree_roots,
                mut subtree_root_keys,
            } => {
                for root in roots {
                    if subtree_root_keys.insert(path_key(&root)) {
                        subtree_roots.push(root);
                    }
                }
                Self::Known {
                    locations,
                    location_keys,
                    path_moves,
                    subtree_roots,
                    subtree_root_keys,
                }
            }
            Self::Unknown => Self::Unknown,
        }
    }

    pub(crate) fn with_location(self, location: PathBuf) -> Self {
        match self {
            Self::NoChange => Self::from_locations([location], []),
            Self::Known {
                mut locations,
                mut location_keys,
                path_moves,
                subtree_roots,
                subtree_root_keys,
            } => {
                if location_keys.insert(path_key(&location)) {
                    locations.push(location);
                }
                Self::Known {
                    locations,
                    location_keys,
                    path_moves,
                    subtree_roots,
                    subtree_root_keys,
                }
            }
            Self::Unknown => Self::Unknown,
        }
    }

    pub(crate) fn merge(self, other: Self) -> Self {
        match (self, other) {
            (Self::Unknown, _) | (_, Self::Unknown) => Self::Unknown,
            (Self::NoChange, impact) | (impact, Self::NoChange) => impact,
            (
                Self::Known {
                    locations: left_locations,
                    path_moves: left_moves,
                    subtree_roots: left_roots,
                    ..
                },
                Self::Known {
                    locations: right_locations,
                    path_moves: right_moves,
                    subtree_roots: right_roots,
                    ..
                },
            ) => Self::from_locations(
                left_locations.into_iter().chain(right_locations),
                left_moves.into_iter().chain(right_moves),
            )
            .with_subtree_roots(left_roots.into_iter().chain(right_roots)),
        }
    }

    pub(crate) fn locations(&self) -> &[PathBuf] {
        match self {
            Self::Known { locations, .. } => locations,
            Self::NoChange | Self::Unknown => &[],
        }
    }

    pub(crate) fn path_moves(&self) -> &[(PathBuf, PathBuf)] {
        match self {
            Self::Known { path_moves, .. } => path_moves,
            Self::NoChange | Self::Unknown => &[],
        }
    }

    pub(crate) fn subtree_roots(&self) -> &[PathBuf] {
        match self {
            Self::Known { subtree_roots, .. } => subtree_roots,
            Self::NoChange | Self::Unknown => &[],
        }
    }

    /// Whether a cached directory listing is directly affected or belongs to
    /// a moved subtree.
    pub(crate) fn invalidates_directory(&self, directory: &Path) -> bool {
        match self {
            Self::Known {
                location_keys,
                subtree_root_keys,
                ..
            } => {
                location_keys.contains(&path_key(directory))
                    || directory
                        .ancestors()
                        .any(|ancestor| subtree_root_keys.contains(&path_key(ancestor)))
            }
            Self::NoChange | Self::Unknown => false,
        }
    }

    /// Whether cached content at this path belongs to a changed subtree, or
    /// the path itself is an affected listing. Sibling previews stay cached.
    pub(crate) fn affects_subtree(&self, path: &Path) -> bool {
        match self {
            Self::Known {
                location_keys,
                subtree_root_keys,
                ..
            } => {
                location_keys.contains(&path_key(path))
                    || path
                        .ancestors()
                        .any(|ancestor| subtree_root_keys.contains(&path_key(ancestor)))
            }
            Self::NoChange | Self::Unknown => false,
        }
    }
}

fn unique_paths(paths: impl IntoIterator<Item = PathBuf>) -> Vec<PathBuf> {
    let mut unique = Vec::new();
    let mut seen = HashSet::new();
    for path in paths {
        if seen.insert(path_key(&path)) {
            unique.push(path);
        }
    }
    unique
}

fn path_key(path: &Path) -> String {
    path.to_string_lossy()
        .replace('/', "\\")
        .to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changed_paths_become_unique_parent_locations_and_preserve_moves() {
        let source = PathBuf::from(r"C:\Data\Folder\item.txt");
        let target = PathBuf::from(r"D:\Archive\item.txt");
        let impact = MutationImpact::from_changed_paths(
            [source.clone(), target.clone()],
            [(source.clone(), target.clone())],
        );

        let MutationImpact::Known {
            locations,
            path_moves,
            ..
        } = impact
        else {
            panic!("changed paths should produce a known impact");
        };
        assert_eq!(
            locations,
            vec![
                PathBuf::from(r"C:\Data\Folder"),
                PathBuf::from(r"D:\Archive")
            ]
        );
        assert_eq!(path_moves, vec![(source, target)]);
    }

    #[test]
    fn known_impacts_invalidate_only_changed_listings_and_moved_subtrees() {
        let source = PathBuf::from(r"C:\Data\Folder");
        let target = PathBuf::from(r"D:\Archive\Folder");
        let impact = MutationImpact::from_changed_paths(
            [source.join("child.txt"), target.clone()],
            [(source.clone(), target.clone())],
        );

        assert!(impact.invalidates_directory(Path::new(r"C:\Data")));
        assert!(impact.invalidates_directory(Path::new(r"C:\Data\Folder\Child")));
        assert!(impact.invalidates_directory(Path::new(r"D:\Archive\Folder\Sub")));
        assert!(!impact.invalidates_directory(Path::new(r"C:\Data\Other")));
        assert!(impact.affects_subtree(Path::new(r"C:\Data\Folder\Child")));
        assert!(!impact.affects_subtree(Path::new(r"C:\Data\Other")));
    }

    #[test]
    fn unknown_effect_dominates_known_changes() {
        let known = MutationImpact::from_locations([PathBuf::from(r"C:\Data")], []);
        assert_eq!(
            known.clone().merge(MutationImpact::Unknown),
            MutationImpact::Unknown
        );
        assert_eq!(MutationImpact::NoChange.merge(known.clone()), known);
    }
}

//! Rename planning and commit for a batch of selected rows.
//!
//! [`RenamePlan::build`] is the dry run shown before anything moves. The commit
//! path calls the platform move helpers in [`crate::fs`] and records what
//! succeeded, failed or was rolled back in [`RenameCommitReport`].

use crate::fs::{
    ext_of, format_modified, rename_no_replace, rename_paths_equal, stem_of, validate_file_name,
};
use crate::FileEntry;
use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};

/// One planned rename from an old path to a new path.
/// Why a rename plan or name edit failed. The message is the text the UI shows, kept as written.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct RenameError {
    pub kind: RenameErrorKind,
    message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum RenameErrorKind {
    /// The operation failed, or the platform or a helper reported an error.
    Failed,
}

impl RenameError {
    pub fn new(kind: RenameErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    pub fn failed(message: impl Into<String>) -> Self {
        Self::new(RenameErrorKind::Failed, message)
    }

    /// The user-facing text.
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl From<String> for RenameError {
    fn from(message: String) -> Self {
        Self::failed(message)
    }
}

impl From<&str> for RenameError {
    fn from(message: &str) -> Self {
        Self::failed(message)
    }
}

pub struct RenameRule {
    /// Replace this text in each name (empty keeps the stem).
    pub find: String,
    /// Replacement text.
    pub replace_with: String,
    /// Append the file date as YYYYMMDD.
    pub add_date: bool,
    /// Append a unique 4-digit id.
    pub add_id: bool,
}

/// Dry-run result shown before anything moves on disk.
pub struct RenamePlan {
    pub ops: Vec<(PathBuf, PathBuf)>,
    pub conflicts: Vec<(PathBuf, PathBuf)>,
    pub unchanged: usize,
    pub missing_dates: usize,
}

#[derive(Default, Debug, PartialEq, Eq)]
pub struct RenameCommitReport {
    /// Renames that remain committed after any rollback attempt.
    pub completed: usize,
    /// New paths for renames that remain committed after rollback.
    pub completed_paths: Vec<PathBuf>,
    /// The operation failures, including failures to restore an original name.
    pub failures: Vec<String>,
    /// Successful renames that were restored after another item failed.
    pub rolled_back: usize,
    pub restored_paths: Vec<PathBuf>,
    pub not_attempted_paths: Vec<PathBuf>,
}

impl RenamePlan {
    /// Prepare explicit inline edits before any item moves. Commit still uses
    /// no-replace moves to protect destinations created after this check.
    pub fn from_names(names: &[(PathBuf, String)]) -> Result<Self, RenameError> {
        let mut plan = Self {
            ops: Vec::new(),
            conflicts: Vec::new(),
            unchanged: 0,
            missing_dates: 0,
        };
        let mut targets = HashSet::new();
        for (source, name) in names {
            validate_file_name(name).map_err(|error| format!("{}: {error}", source.display()))?;
            let target = source
                .parent()
                .ok_or("Cannot rename a filesystem root")?
                .join(name);
            if !targets.insert(rename_path_key(&target)) {
                return Err(
                    format!("More than one item would be named {}", target.display()).into(),
                );
            }
            if source == &target {
                plan.unchanged += 1;
            } else {
                let occupied = if rename_paths_equal(source, &target) {
                    false
                } else {
                    match std::fs::symlink_metadata(&target) {
                        Ok(_) => true,
                        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
                        Err(error) => {
                            return Err(
                                format!("Could not inspect {}: {error}", target.display()).into()
                            )
                        }
                    }
                };
                if occupied {
                    return Err(
                        format!("A file or folder already exists at {}", target.display()).into(),
                    );
                }
                plan.ops.push((source.clone(), target));
            }
        }
        Ok(plan)
    }

    /// Build new names for `rows` inside `dir` without touching disk.
    pub fn build(rows: &[FileEntry], dir: &Path, rule: &RenameRule) -> Self {
        let mut ops = Vec::new();
        let mut conflicts = Vec::new();
        let mut unchanged = 0;
        let mut missing_dates = 0;
        let mut seq = 1u32;
        let mut targets: HashMap<String, Vec<PathBuf>> = HashMap::new();
        for f in rows {
            let name = f.view.name.to_string();
            let mut next = if f.is_folder {
                if rule.find.is_empty() {
                    name.clone()
                } else {
                    name.replace(rule.find.as_str(), rule.replace_with.as_str())
                }
            } else {
                let stem = stem_of(&name);
                if rule.find.is_empty() {
                    stem.to_string()
                } else {
                    stem.replace(rule.find.as_str(), rule.replace_with.as_str())
                }
            };
            if rule.add_date {
                if f.mord == 0 {
                    missing_dates += 1;
                    continue;
                }
                let modified =
                    format_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(f.mord))
                        .0;
                let date = modified.split_whitespace().next().unwrap_or("");
                let mut parts = date.split('/');
                let Some(day) = parts.next() else {
                    missing_dates += 1;
                    continue;
                };
                let Some(month) = parts.next() else {
                    missing_dates += 1;
                    continue;
                };
                let Some(year) = parts.next() else {
                    missing_dates += 1;
                    continue;
                };
                if parts.next().is_some() {
                    missing_dates += 1;
                    continue;
                }
                next.push_str(year);
                next.push_str(month);
                next.push_str(day);
            }
            if rule.add_id {
                next.push_str(&format!("-{seq:04}"));
                seq += 1;
            }
            let ext = if f.is_folder { "" } else { ext_of(&name) };
            if !ext.is_empty() {
                next.push('.');
                next.push_str(ext);
            }
            let from = f.path.clone().unwrap_or_else(|| dir.join(&name));
            let to = from.parent().unwrap_or(dir).join(&next);
            if next == name {
                unchanged += 1;
                continue;
            }
            let target_key = rename_path_key(&to);
            let same_as_source = rename_paths_equal(&to, &from);
            let duplicate_target = targets
                .get(&target_key)
                .is_some_and(|paths| paths.iter().any(|path| rename_paths_equal(path, &to)));
            if validate_file_name(&next).is_err()
                || duplicate_target
                || (to.exists() && !same_as_source)
            {
                conflicts.push((from, to));
                continue;
            }
            targets.entry(target_key).or_default().push(to.clone());
            ops.push((from, to));
        }
        Self {
            ops,
            conflicts,
            unchanged,
            missing_dates,
        }
    }

    /// Run the moves. Returns the count of failed entries.
    #[cfg(test)]
    pub fn commit(&self) -> usize {
        self.commit_detailed().failures.len()
    }

    /// Run the moves and roll back successful items if any item fails.
    pub fn commit_detailed(&self) -> RenameCommitReport {
        self.commit_detailed_with(rename_no_replace)
    }

    fn commit_detailed_with(
        &self,
        mut move_item: impl FnMut(&Path, &Path) -> io::Result<()>,
    ) -> RenameCommitReport {
        let mut report = RenameCommitReport::default();
        let mut applied = Vec::new();
        for (index, (from, to)) in self.ops.iter().enumerate() {
            match move_item(from, to) {
                Ok(()) => applied.push((from, to)),
                Err(error) => {
                    report.failures.push(format!("{}: {error}", from.display()));
                    report
                        .not_attempted_paths
                        .extend(self.ops[index + 1..].iter().map(|(from, _)| from.clone()));
                    break;
                }
            }
        }
        if report.failures.is_empty() {
            report.completed = applied.len();
            report
                .completed_paths
                .extend(applied.into_iter().map(|(_, to)| to.clone()));
            return report;
        }

        for (from, to) in applied.into_iter().rev() {
            match move_item(to, from) {
                Ok(()) => {
                    report.rolled_back += 1;
                    report.restored_paths.push(from.clone());
                }
                Err(error) => {
                    report.completed += 1;
                    report.completed_paths.push(to.clone());
                    report.failures.push(format!(
                        "Could not roll back {} to {}: {error}",
                        to.display(),
                        from.display()
                    ));
                }
            }
        }
        report
    }
}

fn rename_path_key(path: &Path) -> String {
    let path = path.to_string_lossy();
    #[cfg(windows)]
    {
        path.to_lowercase()
    }
    #[cfg(not(windows))]
    {
        path.into_owned()
    }
}

#[cfg(test)]
mod rename_transaction_tests {
    use super::{RenamePlan, RenameRule};
    use crate::fs::move_no_replace;
    use std::path::Path;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn recursive_rename_keeps_each_parent_and_rejects_path_components() {
        let root = crate::test_support::TestPath::new(std::env::temp_dir().join(format!(
            "drift-recursive-rename-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        )));
        std::fs::create_dir_all(root.join("child")).unwrap();
        std::fs::write(root.join("same.txt"), "root").unwrap();
        std::fs::write(root.join("child/same.txt"), "child").unwrap();
        let mut rows = crate::fs::read_directory_snapshot(&root.join("child"), true, true).rows;
        rows[0].path = Some(root.join("child/same.txt"));
        let mut rule = RenameRule {
            find: "same".into(),
            replace_with: "renamed".into(),
            add_date: false,
            add_id: false,
        };
        let plan = RenamePlan::build(&rows, &root, &rule);
        assert_eq!(
            plan.ops,
            vec![(root.join("child/same.txt"), root.join("child/renamed.txt"))]
        );
        rule.replace_with = "../outside".into();
        let invalid = RenamePlan::build(&rows, &root, &rule);
        assert!(
            invalid.ops.is_empty(),
            "a rename pattern must not move an item out of its parent"
        );
        assert_eq!(invalid.conflicts.len(), 1);
    }

    #[test]
    fn rollback_and_late_targets_never_replace_new_user_files() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = crate::test_support::TestPath::new(
            std::env::temp_dir().join(format!("drift-rename-collision-{stamp}")),
        );
        std::fs::create_dir_all(&dir).unwrap();
        let first = dir.join("file-a.txt");
        let second = dir.join("file-b.txt");
        let first_target = dir.join("renamed-a.txt");
        let second_target = dir.join("renamed-b.txt");
        std::fs::write(&first, "first source").unwrap();
        std::fs::write(&second, "second source").unwrap();
        let mut rows = crate::fs::read_directory_snapshot(&dir, true, true).rows;
        rows.sort_by(|left, right| left.view.name.as_ref().cmp(right.view.name.as_ref()));
        let plan = RenamePlan::build(
            &rows,
            &dir,
            &RenameRule {
                find: "file-".into(),
                replace_with: "renamed-".into(),
                add_date: false,
                add_id: false,
            },
        );
        assert_eq!(plan.ops.len(), 2);
        // Simulate a file appearing after the preview but before the second move.
        std::fs::write(&second_target, "late target owner").unwrap();

        let report = plan.commit_detailed_with(|from: &Path, to: &Path| {
            if from == first && to == first_target {
                move_no_replace(from, to)?;
                // Simulate another process claiming the original path before
                // this transaction attempts to roll back its first rename.
                std::fs::write(from, "rollback path owner")?;
                Ok(())
            } else {
                move_no_replace(from, to)
            }
        });

        assert_eq!(std::fs::read(&first).unwrap(), b"rollback path owner");
        assert_eq!(std::fs::read(&first_target).unwrap(), b"first source");
        assert_eq!(std::fs::read(&second_target).unwrap(), b"late target owner");
        assert_eq!(report.completed, 1);
        assert_eq!(report.rolled_back, 0);
        assert!(report.completed_paths.contains(&first_target));
        assert_eq!(report.failures.len(), 2);
    }

    #[cfg(windows)]
    #[test]
    fn batch_rename_stops_at_locked_item_and_restores_prior_names() {
        use std::os::windows::fs::OpenOptionsExt;
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = crate::test_support::TestPath::new(
            std::env::temp_dir().join(format!("drift-rename-locked-{stamp}")),
        );
        std::fs::create_dir(&dir).unwrap();
        for name in ["file-a.txt", "file-b.txt", "file-c.txt"] {
            std::fs::write(dir.join(name), name).unwrap();
        }
        let mut rows = crate::fs::read_directory_snapshot(&dir, true, true).rows;
        rows.sort_by(|left, right| left.view.name.as_ref().cmp(right.view.name.as_ref()));
        let plan = RenamePlan::build(
            &rows,
            &dir,
            &RenameRule {
                find: "file-".into(),
                replace_with: "renamed-".into(),
                add_date: false,
                add_id: false,
            },
        );
        let locked = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(dir.join("file-b.txt"))
            .unwrap();
        let mut attempted = Vec::new();
        let report = plan.commit_detailed_with(|from, to| {
            attempted.push(from.to_path_buf());
            super::rename_no_replace(from, to)
        });
        drop(locked);
        assert_eq!(report.completed, 0);
        assert_eq!(report.rolled_back, 1);
        assert_eq!(report.restored_paths, vec![dir.join("file-a.txt")]);
        assert_eq!(report.not_attempted_paths, vec![dir.join("file-c.txt")]);
        assert_eq!(
            attempted,
            vec![
                dir.join("file-a.txt"),
                dir.join("file-b.txt"),
                dir.join("renamed-a.txt")
            ]
        );
        for name in ["file-a.txt", "file-b.txt", "file-c.txt"] {
            assert_eq!(std::fs::read_to_string(dir.join(name)).unwrap(), name);
        }
    }

    #[test]
    fn explicit_inline_names_reject_collisions_before_any_rename() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = crate::test_support::TestPath::new(
            std::env::temp_dir().join(format!("drift-inline-plan-{stamp}")),
        );
        std::fs::create_dir(&dir).unwrap();
        let a = dir.join("a.txt");
        let b = dir.join("b.txt");
        std::fs::write(&a, "alpha").unwrap();
        std::fs::write(&b, "beta").unwrap();
        assert!(RenamePlan::from_names(&[
            (a.clone(), "first.txt".into()),
            (b.clone(), "a.txt".into())
        ])
        .is_err());
        assert!(RenamePlan::from_names(&[
            (a.clone(), "same.txt".into()),
            (b.clone(), "same.txt".into())
        ])
        .is_err());
        assert!(RenamePlan::from_names(&[(a.clone(), "../escape.txt".into())]).is_err());
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "alpha");
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "beta");
        assert!(!dir.join("first.txt").exists());
        let plan =
            RenamePlan::from_names(&[(a, "renamed-α.txt".into()), (b, "renamed-β.txt".into())])
                .unwrap();
        let report = plan.commit_detailed();
        assert_eq!(report.completed, 2);
        assert!(report.failures.is_empty());
        assert_eq!(
            std::fs::read_to_string(dir.join("renamed-α.txt")).unwrap(),
            "alpha"
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("renamed-β.txt")).unwrap(),
            "beta"
        );
    }
}

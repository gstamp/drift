//! Batch rename: the pure dry run and the commit that moves items on disk.
//! The plan itself lives in [`plan`].

mod plan;

pub use plan::{RenameCommitReport, RenameError, RenamePlan, RenameRule};

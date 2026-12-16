//! Message table for the typed errors (P5.2). Each boundary error keeps the
//! user-facing text it was built from, verbatim, through its `Display` output
//! and through `From`, so the UI text does not change when a boundary is typed.

use crate::archives::ArchiveError;
use crate::fs::error::FsError;
use crate::git_diff::GitError;
use crate::portable_devices::PortableError;
use crate::preview::PreviewError;
use crate::rename::RenameError;
use crate::shell_integration::ShellError;
use crate::tab_transfer::TabTransferError;

const TEXTS: &[&str] = &[
    "The folder could not be read.",
    "Access is denied.",
    "Could not open \"C:\\Users\\a b\\café.txt\": the file is in use",
    "",
];

#[test]
fn every_error_from_a_string_shows_its_text_verbatim() {
    for text in TEXTS {
        assert_eq!(FsError::from(*text).to_string(), *text, "FsError");
        assert_eq!(GitError::from(*text).to_string(), *text, "GitError");
        assert_eq!(PreviewError::from(*text).to_string(), *text, "PreviewError");
        assert_eq!(ArchiveError::from(*text).to_string(), *text, "ArchiveError");
        assert_eq!(ShellError::from(*text).to_string(), *text, "ShellError");
        assert_eq!(
            TabTransferError::from(*text).to_string(),
            *text,
            "TabTransferError"
        );
        assert_eq!(RenameError::from(*text).to_string(), *text, "RenameError");
        assert_eq!(
            PortableError::from(text.to_string()).to_string(),
            *text,
            "PortableError"
        );
    }
}

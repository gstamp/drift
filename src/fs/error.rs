//! Typed errors for the `fs` boundary.
//!
//! [`FsError`] keeps the text the UI showed before the type existed, so no
//! message changes. The kind lets a caller decide what to do next without
//! matching on strings. Kinds are added only where a call site can tell
//! the cases apart.

/// Why a filesystem or shell call failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum FsErrorKind {
    /// Windows, or a helper process it started, reported a failure, or the
    /// feature is not available on this platform.
    Failed,
    /// The data returned by the system could not be read.
    InvalidData,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct FsError {
    pub kind: FsErrorKind,
    message: String,
}

impl FsError {
    pub fn new(kind: FsErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    pub fn failed(message: impl Into<String>) -> Self {
        Self::new(FsErrorKind::Failed, message)
    }

    pub fn invalid_data(message: impl Into<String>) -> Self {
        Self::new(FsErrorKind::InvalidData, message)
    }

    /// The user-facing text.
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl From<String> for FsError {
    fn from(message: String) -> Self {
        Self::failed(message)
    }
}

impl From<&str> for FsError {
    fn from(message: &str) -> Self {
        Self::failed(message)
    }
}

impl From<crate::portable_devices::PortableError> for FsError {
    fn from(error: crate::portable_devices::PortableError) -> Self {
        Self::failed(error.message)
    }
}

impl From<crate::archives::ArchiveError> for FsError {
    fn from(error: crate::archives::ArchiveError) -> Self {
        Self::failed(error.message())
    }
}

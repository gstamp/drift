//! Platform layer: the only place `unsafe` is allowed (architecture.md 5.1, rule 3).
#![deny(clippy::undocumented_unsafe_blocks)]

#[cfg(windows)]
pub mod win32;

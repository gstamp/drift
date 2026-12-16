//! File clipboard: Drift-owned file drop state and clipboard contracts.
//!
//! The Win32 calls live in `platform::win32::clipboard`. This file keeps the
//! rules: the owner marker, the sequence checks, path matching, effect
//! encoding, and the exact error messages.

use super::*;

pub use crate::model::TransferMode;
pub(super) const DRIFT_FILE_CLIPBOARD_MARKER: &[u8] = b"Drift CF_HDROP v1";

#[cfg(windows)]
use crate::platform::win32::clipboard::{register_format, ClipboardSession, FileDrop, WriteError};

#[cfg(windows)]
const OWNER_FORMAT_NAME: &str = "Drift File Clipboard Owner";
#[cfg(windows)]
const EFFECT_FORMAT_NAME: &str = "Preferred DropEffect";
#[cfg(windows)]
const CHANGED_BEFORE_SET: &str = "The file clipboard changed before its transfer mode was set";

/// Set the Windows shell's preferred effect for Drift's current CF_HDROP
/// payload. The marker and exact path list are checked while the clipboard is
/// open so another application's clipboard is never relabeled as a cut.
pub fn set_file_clipboard_mode(
    mode: TransferMode,
    expected_paths: &[PathBuf],
) -> Result<u32, FsError> {
    set_file_clipboard_mode_if_sequence(mode, expected_paths, None)
}

/// Set the shell's preferred effect only when the clipboard still has the
/// sequence captured by the caller. This lets cancellation avoid changing a
/// newer clipboard publication that happens to contain the same paths.
pub fn set_file_clipboard_mode_if_sequence(
    mode: TransferMode,
    expected_paths: &[PathBuf],
    expected_sequence: Option<u32>,
) -> Result<u32, FsError> {
    #[cfg(windows)]
    {
        let effect_format = register_format(EFFECT_FORMAT_NAME).map_err(|error| {
            format!("Could not register the Windows file clipboard format: {error}")
        })?;
        let session = ClipboardSession::open()
            .map_err(|error| format!("Could not open the Windows clipboard: {error}"))?;
        if expected_sequence.is_some_and(|expected| session.sequence_number() != expected) {
            return Err(CHANGED_BEFORE_SET.into());
        }
        if !owner_marker_matches(&session) {
            return Err(CHANGED_BEFORE_SET.into());
        }
        let actual_paths = match session.file_drop_paths() {
            FileDrop::Absent => {
                return Err("The file clipboard no longer contains file paths".into())
            }
            FileDrop::Unreadable => {
                return Err("Could not verify the current file clipboard paths".into())
            }
            FileDrop::Paths(paths) => paths,
        };
        if !clipboard_paths_match(expected_paths, &actual_paths) {
            return Err(CHANGED_BEFORE_SET.into());
        }
        let effect: u32 = if mode == TransferMode::Move { 2 } else { 1 };
        session
            .set_bytes(effect_format, &effect.to_ne_bytes())
            .map_err(|error| match error {
                WriteError::Allocate(error) => {
                    format!("Could not allocate Windows clipboard data: {error}")
                }
                WriteError::Lock(error) => {
                    format!("Could not lock Windows clipboard data: {error}")
                }
                WriteError::Set(error) => {
                    format!("Could not set the Windows clipboard transfer effect: {error}")
                }
            })?;
        Ok(session.sequence_number())
    }
    #[cfg(not(windows))]
    {
        let _ = (mode, expected_paths, expected_sequence);
        Ok(0)
    }
}

pub(super) fn clipboard_paths_match(expected: &[PathBuf], actual: &[PathBuf]) -> bool {
    expected.len() == actual.len()
        && expected.iter().zip(actual).all(|(expected, actual)| {
            expected
                .to_string_lossy()
                .eq_ignore_ascii_case(&actual.to_string_lossy())
        })
}

pub(super) fn decode_preferred_drop_effect(data: &[u8]) -> TransferMode {
    if data
        .first_chunk::<4>()
        .is_some_and(|bytes| u32::from_le_bytes(*bytes) == 2)
    {
        TransferMode::Move
    } else {
        TransferMode::Copy
    }
}

/// True when the open clipboard carries Drift's owner marker. An unregistered
/// format, a missing block and a short block all count as not owned.
#[cfg(windows)]
fn owner_marker_matches(session: &ClipboardSession) -> bool {
    register_format(OWNER_FORMAT_NAME)
        .ok()
        .and_then(|format| session.read_bytes(format))
        .is_some_and(|bytes| bytes.starts_with(DRIFT_FILE_CLIPBOARD_MARKER))
}

/// The shell's preferred effect on the open clipboard. Anything other than a
/// readable Move reads as Copy.
#[cfg(windows)]
fn read_drop_effect(session: &ClipboardSession) -> TransferMode {
    register_format(EFFECT_FORMAT_NAME)
        .ok()
        .and_then(|format| session.read_bytes(format))
        .map_or(TransferMode::Copy, |bytes| {
            decode_preferred_drop_effect(&bytes)
        })
}

/// Read the effect and Drift ownership marker while verifying GPUI's path
/// snapshot under the same clipboard lock.
pub fn file_clipboard_state(
    expected_paths: &[PathBuf],
) -> Result<(TransferMode, bool, u32), FsError> {
    #[cfg(windows)]
    {
        let session = ClipboardSession::open()
            .map_err(|error| format!("Could not open the Windows clipboard: {error}"))?;
        let actual_paths = match session.file_drop_paths() {
            FileDrop::Absent => return Err("The clipboard no longer contains file paths".into()),
            FileDrop::Unreadable => {
                return Err("Could not verify the current file clipboard paths".into())
            }
            FileDrop::Paths(paths) => paths,
        };
        if actual_paths.is_empty() {
            return Err("The clipboard contains no file paths".into());
        }
        if !clipboard_paths_match(expected_paths, &actual_paths) {
            return Err("The clipboard changed while reading its file paths".into());
        }
        let owned = owner_marker_matches(&session);
        let mode = read_drop_effect(&session);
        Ok((mode, owned, session.sequence_number()))
    }
    #[cfg(not(windows))]
    {
        let _ = expected_paths;
        Ok((TransferMode::Copy, true, 0))
    }
}

/// Clear a completed Drift cut only while the clipboard still contains the
/// exact owned file payload that was pasted. A newer clipboard is left alone.
pub fn clear_owned_file_clipboard(expected_paths: &[PathBuf], expected_sequence: u32) -> bool {
    #[cfg(windows)]
    {
        let Ok(session) = ClipboardSession::open() else {
            return false;
        };
        if session.sequence_number() != expected_sequence {
            return false;
        }
        if !owner_marker_matches(&session) {
            return false;
        }
        let actual_paths = match session.file_drop_paths() {
            FileDrop::Paths(paths) => paths,
            FileDrop::Absent | FileDrop::Unreadable => return false,
        };
        if !clipboard_paths_match(expected_paths, &actual_paths) {
            return false;
        }
        session.empty()
    }
    #[cfg(not(windows))]
    {
        let _ = (expected_paths, expected_sequence);
        false
    }
}

#[cfg(test)]
pub(super) mod file_clipboard_contract_tests {
    use super::{clipboard_paths_match, decode_preferred_drop_effect, TransferMode};
    use std::path::PathBuf;

    #[test]
    fn truncated_or_unknown_preferred_drop_effect_defaults_to_copy() {
        for bytes in [&[][..], &[2][..], &[2, 0, 0][..], &[4, 0, 0, 0][..]] {
            assert_eq!(decode_preferred_drop_effect(bytes), TransferMode::Copy);
        }
        assert_eq!(
            decode_preferred_drop_effect(&[2, 0, 0, 0]),
            TransferMode::Move
        );
    }

    #[test]
    fn clipboard_ownership_requires_same_paths_and_order() {
        let expected = vec![
            PathBuf::from(r"C:\\Data\\one.txt"),
            PathBuf::from(r"C:\\Data\\two.txt"),
        ];
        assert!(clipboard_paths_match(&expected, &expected));
        assert!(clipboard_paths_match(
            &expected,
            &[
                PathBuf::from(r"c:\\data\\ONE.txt"),
                PathBuf::from(r"c:\\data\\TWO.txt")
            ]
        ));
        assert!(!clipboard_paths_match(&expected, &[expected[0].clone()]));
        assert!(!clipboard_paths_match(
            &expected,
            &[expected[1].clone(), expected[0].clone()]
        ));
    }
}

/// Round trips against the real Windows clipboard. They replace whatever the
/// user has copied, so they are `#[ignore]`d. Run them alone, one at a time:
/// `cargo test fs::clipboard -- --ignored --test-threads=1 --nocapture`.
/// The setup goes through the platform session API only, with no raw Win32
/// calls of its own.
#[cfg(all(test, windows))]
mod clipboard_round_trip {
    use super::*;
    use crate::platform::win32::clipboard::{register_format, ClipboardSession, CF_HDROP};
    use std::time::Instant;

    const OWNER_FORMAT: &str = "Drift File Clipboard Owner";
    const EFFECT_FORMAT: &str = "Preferred DropEffect";

    fn probe_paths() -> Vec<PathBuf> {
        vec![
            PathBuf::from(r"C:\Drift Probe\one.txt"),
            PathBuf::from(r"C:\Drift Probe\two.txt"),
        ]
    }

    /// A DROPFILES header (pFiles = 20, pt = 0,0, fNC = 0, fWide = 1), then
    /// NUL-terminated UTF-16 paths and a final extra NUL.
    fn hdrop_bytes(paths: &[PathBuf]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&20u32.to_le_bytes());
        out.extend_from_slice(&[0u8; 12]);
        out.extend_from_slice(&1u32.to_le_bytes());
        for path in paths {
            for unit in path.to_string_lossy().encode_utf16() {
                out.extend_from_slice(&unit.to_le_bytes());
            }
            out.extend_from_slice(&[0, 0]);
        }
        out.extend_from_slice(&[0, 0]);
        out
    }

    /// Another process can hold the clipboard for a moment, and OpenClipboard
    /// then fails with "Access is denied". Retry that case only, and count the
    /// retries, so a busy clipboard does not fail the run or skew the timing.
    static OPEN_RETRIES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    const OPEN_FAILED: &str = "Could not open the Windows clipboard";

    fn retry_open<T>(mut call: impl FnMut() -> Result<T, FsError>) -> Result<T, FsError> {
        for _ in 0..400 {
            match call() {
                Err(error) if error.to_string().starts_with(OPEN_FAILED) => {
                    OPEN_RETRIES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                other => return other,
            }
        }
        call()
    }

    fn open_session() -> ClipboardSession {
        for _ in 0..400 {
            match ClipboardSession::open() {
                Ok(session) => return session,
                Err(_) => {
                    OPEN_RETRIES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
            }
        }
        ClipboardSession::open().expect("open clipboard")
    }

    /// The one positive clear in these tests. It returns a bool, so a busy
    /// clipboard looks like a refusal. Retry it the way `retry_open` does: a
    /// bounded number of times, counting the retries.
    fn clear_owned_retrying(expected_paths: &[PathBuf], expected_sequence: u32) -> bool {
        for _ in 0..400 {
            if super::clear_owned_file_clipboard(expected_paths, expected_sequence) {
                return true;
            }
            OPEN_RETRIES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        super::clear_owned_file_clipboard(expected_paths, expected_sequence)
    }

    // Shadow the public calls so every read and write in these tests retries a
    // busy clipboard. `clear_owned_file_clipboard` returns a bool and cannot
    // tell a busy clipboard from a refused clear, so the refusal cases call it
    // unwrapped, and only the positive clear uses `clear_owned_retrying`.
    fn file_clipboard_state(
        expected_paths: &[PathBuf],
    ) -> Result<(TransferMode, bool, u32), FsError> {
        retry_open(|| super::file_clipboard_state(expected_paths))
    }

    fn set_file_clipboard_mode(mode: TransferMode, expected: &[PathBuf]) -> Result<u32, FsError> {
        retry_open(|| super::set_file_clipboard_mode(mode, expected))
    }

    fn set_file_clipboard_mode_if_sequence(
        mode: TransferMode,
        expected: &[PathBuf],
        sequence: Option<u32>,
    ) -> Result<u32, FsError> {
        retry_open(|| super::set_file_clipboard_mode_if_sequence(mode, expected, sequence))
    }

    fn clear_clipboard() {
        let session = open_session();
        assert!(session.empty(), "empty clipboard");
    }

    /// Replace the clipboard with a CF_HDROP of `paths`, plus the owner marker
    /// when `owned` and a Preferred DropEffect when `effect` is set.
    fn seed(paths: &[PathBuf], owned: bool, effect: Option<u32>) {
        let effect = effect.map(u32::to_le_bytes);
        seed_blocks(
            paths,
            owned.then_some(DRIFT_FILE_CLIPBOARD_MARKER),
            effect.as_ref().map(|bytes| bytes.as_slice()),
        );
    }

    /// Replace the clipboard with a CF_HDROP of `paths` and the given raw owner
    /// and Preferred DropEffect blocks. Each block is set only when present.
    fn seed_blocks(paths: &[PathBuf], owner: Option<&[u8]>, effect: Option<&[u8]>) {
        let session = open_session();
        assert!(session.empty(), "empty clipboard");
        assert!(
            session.set_bytes(CF_HDROP, &hdrop_bytes(paths)).is_ok(),
            "set CF_HDROP"
        );
        if let Some(bytes) = owner {
            let format = register_format(OWNER_FORMAT).expect("register owner format");
            assert!(session.set_bytes(format, bytes).is_ok(), "set owner marker");
        }
        if let Some(bytes) = effect {
            let format = register_format(EFFECT_FORMAT).expect("register effect format");
            assert!(session.set_bytes(format, bytes).is_ok(), "set effect");
        }
    }

    /// After a refused clear the clipboard must hold the same paths at the same
    /// sequence. The clear's bool cannot tell a busy clipboard from a refusal, so
    /// this retried read is what shows the paths were not emptied. An unchanged
    /// sequence also shows the clear did not run EmptyClipboard.
    fn assert_untouched_after_refused_clear(paths: &[PathBuf], seq: u32) {
        let (_, _, now) = file_clipboard_state(paths).expect("paths survive refused clear");
        assert_eq!(now, seq, "refused clear left the sequence unchanged");
    }

    fn error_text<T>(result: Result<T, FsError>) -> String {
        match result {
            Ok(_) => panic!("expected an error"),
            Err(error) => error.to_string(),
        }
    }

    const CHANGED_BEFORE_SET: &str = "The file clipboard changed before its transfer mode was set";

    #[test]
    #[ignore = "replaces the real Windows clipboard; run alone with --ignored --test-threads=1"]
    fn file_clipboard_round_trip_on_the_real_clipboard() {
        let paths = probe_paths();
        let other = vec![PathBuf::from(r"C:\Drift Probe\other.txt")];

        // Owned Copy reads back with the current sequence.
        seed(&paths, true, None);
        let (mode, owned, seq) = file_clipboard_state(&paths).expect("owned copy state");
        assert_eq!((mode, owned), (TransferMode::Copy, true));
        assert_eq!(
            file_clipboard_state(&paths).expect("sequence read").2,
            seq,
            "reads back with the current sequence"
        );

        // Setting Move succeeds and the state reads it back.
        let move_seq = set_file_clipboard_mode(TransferMode::Move, &paths).expect("set move");
        assert_ne!(move_seq, seq, "setting the effect changes the sequence");
        let (mode, owned, state_seq) = file_clipboard_state(&paths).expect("move state");
        assert_eq!(
            (mode, owned, state_seq),
            (TransferMode::Move, true, move_seq)
        );

        // Wrong paths: the setter and the reader both refuse.
        assert_eq!(
            error_text(set_file_clipboard_mode(TransferMode::Copy, &other)),
            CHANGED_BEFORE_SET
        );
        assert_eq!(
            error_text(file_clipboard_state(&other)),
            "The clipboard changed while reading its file paths"
        );

        // A sequence mismatch is refused before anything is read.
        assert_eq!(
            error_text(set_file_clipboard_mode_if_sequence(
                TransferMode::Copy,
                &paths,
                Some(move_seq.wrapping_add(1))
            )),
            CHANGED_BEFORE_SET
        );
        let (mode, _, _) = file_clipboard_state(&paths).expect("unchanged after refusal");
        assert_eq!(mode, TransferMode::Move);

        // A matching sequence succeeds.
        let copy_seq =
            set_file_clipboard_mode_if_sequence(TransferMode::Copy, &paths, Some(move_seq))
                .expect("matching sequence");
        let (mode, owned, _) = file_clipboard_state(&paths).expect("copy state");
        assert_eq!((mode, owned), (TransferMode::Copy, true));
        assert_eq!(copy_seq, file_clipboard_state(&paths).expect("seq").2);

        // No owner marker: not owned, and the setter refuses.
        seed(&paths, false, Some(2));
        let (mode, owned, _) = file_clipboard_state(&paths).expect("unowned state");
        assert_eq!((mode, owned), (TransferMode::Move, false));
        assert_eq!(
            error_text(set_file_clipboard_mode(TransferMode::Copy, &paths)),
            CHANGED_BEFORE_SET
        );

        // A CF_HDROP with zero paths and a missing CF_HDROP give different errors.
        seed(&[], true, None);
        assert_eq!(
            error_text(file_clipboard_state(&paths)),
            "The clipboard contains no file paths"
        );
        clear_clipboard();
        assert_eq!(
            error_text(file_clipboard_state(&paths)),
            "The clipboard no longer contains file paths"
        );

        // Clear: a wrong sequence or wrong paths leave the paths alone.
        seed(&paths, true, Some(2));
        let (_, _, seq) = file_clipboard_state(&paths).expect("seeded state");
        assert!(!clear_owned_file_clipboard(&paths, seq.wrapping_add(1)));
        assert_untouched_after_refused_clear(&paths, seq);
        assert!(!clear_owned_file_clipboard(&other, seq));
        assert_untouched_after_refused_clear(&paths, seq);
        // The right sequence and paths clear the clipboard.
        assert!(clear_owned_retrying(&paths, seq));
        assert_eq!(
            error_text(file_clipboard_state(&paths)),
            "The clipboard no longer contains file paths"
        );
        clear_clipboard();

        // An owner block shorter than the marker is not ownership, even with a
        // valid CF_HDROP. The mode setter refuses, and the clear refuses with the
        // right sequence, so only the owner check can be what stops it.
        seed_blocks(&paths, Some(&DRIFT_FILE_CLIPBOARD_MARKER[..4]), None);
        let (mode, owned, seq) = file_clipboard_state(&paths).expect("short owner state");
        assert_eq!((mode, owned), (TransferMode::Copy, false));
        assert_eq!(
            error_text(set_file_clipboard_mode(TransferMode::Move, &paths)),
            CHANGED_BEFORE_SET
        );
        assert!(!clear_owned_file_clipboard(&paths, seq));
        assert_untouched_after_refused_clear(&paths, seq);
        clear_clipboard();

        // A 2-byte Preferred DropEffect is too short to be a DWORD, so it reads as
        // Copy. Its bytes [2, 0] would decode as Move if four bytes were read.
        seed_blocks(&paths, Some(DRIFT_FILE_CLIPBOARD_MARKER), Some(&[2, 0]));
        let (mode, owned, _) = file_clipboard_state(&paths).expect("short effect state");
        assert_eq!((mode, owned), (TransferMode::Copy, true));
        clear_clipboard();

        println!(
            "ROUND TRIP busy-clipboard retries: {}",
            OPEN_RETRIES.load(std::sync::atomic::Ordering::Relaxed)
        );
    }

    #[test]
    #[ignore = "replaces the real Windows clipboard; run alone with --ignored --test-threads=1"]
    fn file_clipboard_state_timing_probe() {
        let paths = probe_paths();
        seed(&paths, true, Some(2));
        let start = Instant::now();
        for _ in 0..1000 {
            file_clipboard_state(&paths).expect("state");
        }
        let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
        let retries = OPEN_RETRIES.load(std::sync::atomic::Ordering::Relaxed);
        println!("TIMING file_clipboard_state x1000: {elapsed_ms:.2} ms (busy-clipboard retries so far: {retries})");
        clear_clipboard();
    }
}

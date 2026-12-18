//! Native and Shell path spellings for Win32 and Shell APIs.

#[cfg(windows)]
use std::io;
#[cfg(windows)]
use std::path::Path;

/// Convert a filesystem path to an absolute Windows API path and add the
/// extended-length prefix when the legacy MAX_PATH threshold would be reached.
/// Rust's std::fs already performs this conversion internally; app-owned Win32
/// calls need to do it explicitly.
#[cfg(windows)]
pub(crate) fn windows_api_path(path: &Path) -> io::Result<Vec<u16>> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetFullPathNameW;

    const VERBATIM_PREFIX: &[u16] = &[b'\\' as u16, b'\\' as u16, b'?' as u16, b'\\' as u16];
    const NT_PREFIX: &[u16] = &[b'\\' as u16, b'?' as u16, b'?' as u16, b'\\' as u16];
    const EXTENDED_UNC_PREFIX: &[u16] = &[
        b'\\' as u16,
        b'\\' as u16,
        b'?' as u16,
        b'\\' as u16,
        b'U' as u16,
        b'N' as u16,
        b'C' as u16,
        b'\\' as u16,
    ];
    const LEGACY_MAX_PATH: usize = 248;

    let raw_input: Vec<u16> = path.as_os_str().encode_wide().collect();
    if raw_input.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Windows paths cannot contain a NUL character",
        ));
    }
    let input: Vec<u16> = raw_input.iter().copied().chain(Some(0)).collect();
    if input.starts_with(VERBATIM_PREFIX) || input.starts_with(NT_PREFIX) {
        return Ok(input);
    }
    let raw_path = &input[..input.len().saturating_sub(1)];
    if is_fully_qualified_windows_path(raw_path) && !has_dot_path_segment(raw_path) {
        if raw_path.len() + 1 < LEGACY_MAX_PATH {
            return Ok(input);
        }
        return Ok(extended_windows_path(
            raw_path,
            VERBATIM_PREFIX,
            EXTENDED_UNC_PREFIX,
        ));
    }
    let mut absolute = vec![0u16; 32_768];
    // SAFETY: input is NUL-terminated (every path from this function ends in 0). absolute is 32768 u16s and its length is passed, so the API writes within it.
    let length = unsafe {
        GetFullPathNameW(
            input.as_ptr(),
            absolute.len() as u32,
            absolute.as_mut_ptr(),
            std::ptr::null_mut(),
        )
    } as usize;
    if length == 0 {
        return Err(io::Error::last_os_error());
    }
    if length >= absolute.len() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Windows path exceeds the supported 32767-character limit",
        ));
    }
    absolute.truncate(length);
    if absolute.len() + 1 < LEGACY_MAX_PATH {
        absolute.push(0);
        return Ok(absolute);
    }

    Ok(extended_windows_path(
        &absolute,
        VERBATIM_PREFIX,
        EXTENDED_UNC_PREFIX,
    ))
}

/// Like [`windows_api_path`], but always in the `\\?\` form, so names joined
/// onto it may grow past the legacy MAX_PATH limit. The result is
/// NUL-terminated and has no trailing separator.
#[cfg(windows)]
pub(crate) fn verbatim_windows_path(path: &Path) -> io::Result<Vec<u16>> {
    const VERBATIM_PREFIX: &[u16] = &[b'\\' as u16, b'\\' as u16, b'?' as u16, b'\\' as u16];
    const EXTENDED_UNC_PREFIX: &[u16] = &[
        b'\\' as u16,
        b'\\' as u16,
        b'?' as u16,
        b'\\' as u16,
        b'U' as u16,
        b'N' as u16,
        b'C' as u16,
        b'\\' as u16,
    ];
    let api = windows_api_path(path)?;
    let mut raw = api[..api.len().saturating_sub(1)].to_vec();
    while raw.len() > 3 && raw.last().is_some_and(|unit| is_path_separator(*unit)) {
        raw.pop();
    }
    if raw.starts_with(VERBATIM_PREFIX) {
        raw.push(0);
        return Ok(raw);
    }
    if !is_fully_qualified_windows_path(&raw) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Only drive and network paths can be deleted directly",
        ));
    }
    Ok(extended_windows_path(
        &raw,
        VERBATIM_PREFIX,
        EXTENDED_UNC_PREFIX,
    ))
}

#[cfg_attr(not(windows), allow(dead_code))]
fn is_fully_qualified_windows_path(path: &[u16]) -> bool {
    (path.len() >= 3 && path[1] == b':' as u16 && is_path_separator(path[2]))
        || (path.len() >= 2 && is_path_separator(path[0]) && is_path_separator(path[1]))
}

#[cfg_attr(not(windows), allow(dead_code))]
fn is_path_separator(unit: u16) -> bool {
    unit == b'\\' as u16 || unit == b'/' as u16
}

#[cfg_attr(not(windows), allow(dead_code))]
fn has_dot_path_segment(path: &[u16]) -> bool {
    path.split(|unit| is_path_separator(*unit))
        .any(|segment| segment == [b'.' as u16] || segment == [b'.' as u16, b'.' as u16])
}

#[cfg_attr(not(windows), allow(dead_code))]
fn extended_windows_path(path: &[u16], verbatim_prefix: &[u16], unc_prefix: &[u16]) -> Vec<u16> {
    let mut absolute = path.to_vec();
    absolute
        .iter_mut()
        .filter(|unit| **unit == b'/' as u16)
        .for_each(|unit| *unit = b'\\' as u16);
    let mut extended = Vec::with_capacity(unc_prefix.len() + absolute.len() + 1);
    if absolute.len() >= 3 && absolute[1] == b':' as u16 && absolute[2] == b'\\' as u16 {
        extended.extend_from_slice(verbatim_prefix);
        extended.extend_from_slice(&absolute);
    } else if absolute.len() >= 2 && absolute[0] == b'\\' as u16 && absolute[1] == b'\\' as u16 {
        extended.extend_from_slice(unc_prefix);
        extended.extend_from_slice(&absolute[2..]);
    } else {
        extended.extend_from_slice(&absolute);
    }
    extended.push(0);
    extended
}

/// Produce the ordinary absolute path form used by Shell namespace parsers.
/// The `\\?\` prefix is required by low-level Win32 calls for long paths,
/// but Shell APIs can reject that syntax even when the filesystem supports it.
#[cfg(windows)]
pub(crate) fn windows_shell_path(path: &Path) -> io::Result<Vec<u16>> {
    const VERBATIM_PREFIX: &[u16] = &[b'\\' as u16, b'\\' as u16, b'?' as u16, b'\\' as u16];
    const EXTENDED_UNC_PREFIX: &[u16] = &[
        b'\\' as u16,
        b'\\' as u16,
        b'?' as u16,
        b'\\' as u16,
        b'U' as u16,
        b'N' as u16,
        b'C' as u16,
        b'\\' as u16,
    ];

    let api_path = windows_api_path(path)?;
    let path = &api_path[..api_path.len().saturating_sub(1)];
    let mut shell_path = if path.starts_with(EXTENDED_UNC_PREFIX) {
        let mut unc = Vec::with_capacity(path.len() - EXTENDED_UNC_PREFIX.len() + 2);
        unc.extend_from_slice(&[b'\\' as u16, b'\\' as u16]);
        unc.extend_from_slice(&path[EXTENDED_UNC_PREFIX.len()..]);
        unc
    } else if path.starts_with(VERBATIM_PREFIX) {
        let unprefixed = &path[VERBATIM_PREFIX.len()..];
        if is_fully_qualified_windows_path(unprefixed) {
            unprefixed.to_vec()
        } else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Shell paths must be fully qualified drive or UNC paths",
            ));
        }
    } else if path.starts_with(&[
        b'\\' as u16,
        b'\\' as u16,
        b'?' as u16,
        b'?' as u16,
        b'\\' as u16,
    ]) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "NT device paths cannot be passed to the Windows Shell",
        ));
    } else {
        path.to_vec()
    };
    // Short absolute paths bypass GetFullPathNameW in windows_api_path.
    // Win32 file APIs accept '/', but Shell namespace parsing does not.
    for unit in &mut shell_path {
        if *unit == b'/' as u16 {
            *unit = b'\\' as u16;
        }
    }
    shell_path.push(0);
    Ok(shell_path)
}

#[cfg(all(test, windows))]
mod windows_api_path_tests {
    use super::{has_dot_path_segment, windows_api_path, windows_shell_path};
    use std::path::Path;

    fn decoded(path: &[u16]) -> String {
        String::from_utf16(&path[..path.len().saturating_sub(1)]).unwrap()
    }

    #[test]
    fn extended_prefix_conversion_handles_drive_unc_and_verbatim_paths() {
        let drive_name = format!(r"C:\{}", "segment\\".repeat(42));
        let drive = Path::new(&drive_name);
        let converted = decoded(&windows_api_path(drive).unwrap());
        assert!(converted.starts_with(r"\\?\C:\"), "{converted}");

        let unc_name = format!(r"\\server\share\{}", "segment\\".repeat(40));
        let unc = Path::new(&unc_name);
        let converted = decoded(&windows_api_path(unc).unwrap());
        assert!(
            converted.starts_with(r"\\?\UNC\server\share\"),
            "{converted}"
        );

        let verbatim = Path::new(r"\\?\C:\already\verbatim\..");
        assert_eq!(
            decoded(&windows_api_path(verbatim).unwrap()),
            verbatim.to_string_lossy()
        );
    }

    #[test]
    fn shell_paths_are_absolute_but_drop_extended_filesystem_prefixes() {
        for (input, expected) in [
            (
                "C:/fixture/selected file.txt",
                r"C:\fixture\selected file.txt",
            ),
            ("//server/share/folder", r"\\server\share\folder"),
        ] {
            assert_eq!(
                decoded(&windows_shell_path(Path::new(input)).unwrap()),
                expected
            );
        }
        let drive_name = format!(r"C:\{}", "segment\\".repeat(42));
        let drive = decoded(&windows_shell_path(Path::new(&drive_name)).unwrap());
        assert!(drive.starts_with(r"C:\"), "{drive}");
        assert!(drive.encode_utf16().count() > 260);
        assert!(!drive.starts_with(r"\\?\"), "{drive}");

        let unc_name = format!(r"\\server\share\{}", "segment\\".repeat(40));
        let unc = decoded(&windows_shell_path(Path::new(&unc_name)).unwrap());
        assert!(unc.starts_with(r"\\server\share\"), "{unc}");
        assert!(!unc.starts_with(r"\\?\"), "{unc}");
    }

    #[test]
    fn raw_dot_segments_are_normalized_before_long_path_prefixing() {
        let raw = r"C:\fixture\..\child".encode_utf16().collect::<Vec<_>>();
        assert!(has_dot_path_segment(&raw));
        assert!(!has_dot_path_segment(
            &r"C:\fixture\child".encode_utf16().collect::<Vec<_>>()
        ));

        let dot_path = format!(r"C:\fixture\.\{}", "segment\\".repeat(38));
        let path = Path::new(&dot_path);
        let converted = decoded(&windows_api_path(path).unwrap());
        assert!(converted.starts_with(r"\\?\C:\"), "{converted}");
        assert!(
            !converted.contains(r"\.\"),
            "dot component survived: {converted}"
        );
        assert!(
            !converted.contains(r"\..\"),
            "parent component survived: {converted}"
        );
    }

    #[test]
    fn api_path_rejects_nul_characters() {
        let error = windows_api_path(Path::new("C:\\fixture\0child")).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
    }

    #[test]
    fn shell_path_rejects_unqualified_verbatim_and_nt_device_paths() {
        let relative_verbatim = windows_shell_path(Path::new(r"\\?\relative\child")).unwrap_err();
        assert_eq!(relative_verbatim.kind(), std::io::ErrorKind::InvalidInput);
        let nt_device = windows_shell_path(Path::new(r"\\??\C:\fixture")).unwrap_err();
        assert_eq!(nt_device.kind(), std::io::ErrorKind::InvalidInput);
    }

    #[test]
    fn legacy_max_path_boundary_adds_the_extended_prefix_at_247_characters() {
        let below = format!(r"C:\{}", "a".repeat(243));
        assert_eq!(below.encode_utf16().count(), 246);
        assert_eq!(
            decoded(&windows_api_path(Path::new(&below)).unwrap()),
            below
        );

        let at_threshold = format!(r"C:\{}", "a".repeat(244));
        assert_eq!(at_threshold.encode_utf16().count(), 247);
        assert_eq!(
            decoded(&windows_api_path(Path::new(&at_threshold)).unwrap()),
            format!(r"\\?\{at_threshold}")
        );
    }

    #[test]
    fn relative_and_root_relative_paths_become_absolute() {
        for raw in [
            Path::new(r".\folder\..\item.txt"),
            Path::new(r"\folder\item.txt"),
        ] {
            let converted = decoded(&windows_api_path(raw).unwrap());
            assert!(Path::new(&converted).is_absolute(), "{converted}");
            assert!(
                !converted.contains(r"\.\"),
                "dot component survived: {converted}"
            );
            assert!(
                !converted.contains(r"\..\"),
                "parent component survived: {converted}"
            );
        }
    }
}

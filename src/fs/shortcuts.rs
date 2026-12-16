//! Shortcut creation, setup shortcut changes, and long-path handling.

use super::*;

/// Format paths for Copy As Path (Smart), quoting paths with whitespace or
/// common shell metacharacters. This keeps copy-path output predictable;
/// it is not a general-purpose escaping function for every command interpreter.
pub fn smart_path_text(paths: &[PathBuf], fallback: Option<&Path>) -> String {
    let paths = if paths.is_empty() {
        fallback
            .into_iter()
            .map(Path::to_path_buf)
            .collect::<Vec<_>>()
    } else {
        paths.to_vec()
    };
    paths
        .iter()
        .map(|path| {
            let text = path.to_string_lossy();
            if text.chars().any(|ch| {
                ch.is_whitespace() || matches!(ch, '&' | '(' | ')' | '^' | '!' | '%' | ';' | ',')
            }) {
                format!("\"{}\"", text.replace('"', "\\\""))
            } else {
                text.into_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Create Windows shell shortcuts in the destination directory, preserving
/// every source and choosing a free name for each shortcut.
pub fn create_shortcuts(sources: &[PathBuf], destination: &Path) -> OperationReport {
    if crate::archives::refuse_mutation(sources, &[destination]).is_some() {
        return archive_refusal(sources);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
        // WScript expands short Windows names in saved targets. Normalize each
        // path without filesystem canonicalization so comparison matches.
        let items: Vec<_> = sources
            .iter()
            .map(|source| {
                serde_json::json!({
                    "source": source,
                    "target": shortcut_target_path(source),
                })
            })
            .collect();
        let payload = serde_json::json!({
            "destination": destination,
            "items": items,
        });
        let payload = serde_json::to_vec(&payload).unwrap_or_default();
        let encoded = base64_encode(&payload);
        const SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
$json = [Text.Encoding]::UTF8.GetString(
    [Convert]::FromBase64String('SHORTCUT_PAYLOAD')
)
$data = $json | ConvertFrom-Json
$shell = New-Object -ComObject WScript.Shell
$results = @()

foreach ($item in $data.items) {
    $source = [string]$item.source
    $resolved = [string]$item.target
    try {
        $leaf = [IO.Path]::GetFileName($source)
        if (!$leaf) { throw 'Source has no name' }

        $base = [IO.Path]::GetFileNameWithoutExtension($leaf)
        $target = Join-Path $data.destination ($base + '.lnk')
        $created = $true
        $number = 2
        while (Test-Path -LiteralPath $target) {
            $existing = $shell.CreateShortcut($target)
            if ([string]::Equals(
                $existing.TargetPath,
                $resolved,
                [StringComparison]::OrdinalIgnoreCase
            )) { $created = $false; break }

            $target = Join-Path $data.destination ($base + ' - Shortcut (' + $number + ').lnk')
            $number++
        }

        if ($created) {
            $shortcut = $shell.CreateShortcut($target)
            $shortcut.TargetPath = $resolved
            $shortcut.Save()
        }
        $results += @{ source = $source; target = $target; created = $created; success = $true }
    } catch {
        $results += @{ source = $source; success = $false; error = $_.Exception.Message }
    }
}

ConvertTo-Json -InputObject @{ items = @($results) } -Compress
"#;
        let script = SCRIPT.replace("SHORTCUT_PAYLOAD", &encoded);
        let encoded_script = script
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>();
        let encoded_script = base64_encode(&encoded_script);
        let output = std::process::Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-EncodedCommand",
                &encoded_script,
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .output();
        let mut report = OperationReport::default();
        match output {
            Ok(output) if output.status.success() => {
                let results: serde_json::Value = match serde_json::from_slice(&output.stdout) {
                    Ok(results) => results,
                    Err(error) => {
                        report.operation_error =
                            Some(format!("Shortcut tool returned invalid results: {error}"));
                        return report;
                    }
                };
                let Some(results) = results.get("items").and_then(serde_json::Value::as_array)
                else {
                    report.operation_error = Some("Shortcut tool returned no item results".into());
                    return report;
                };
                if results.len() != sources.len() {
                    report.operation_error = Some(format!(
                        "Shortcut tool reported {} result(s) for {} source(s)",
                        results.len(),
                        sources.len()
                    ));
                    return report;
                }
                for (expected_source, result) in sources.iter().zip(results) {
                    if result["source"].as_str() != Some(expected_source.to_string_lossy().as_ref())
                        || result["success"].as_bool().is_none()
                    {
                        report.operation_error = Some(
                            "Shortcut tool returned malformed or mismatched per-item results"
                                .into(),
                        );
                        report.completed = 0;
                        report.completed_items.clear();
                        report.failures.clear();
                        return report;
                    }
                    if result["success"].as_bool() == Some(true) {
                        report.completed += 1;
                        if result["created"].as_bool() == Some(true) {
                            if let Some(target) = result["target"].as_str() {
                                report
                                    .completed_items
                                    .push((expected_source.clone(), PathBuf::from(target)));
                            }
                        }
                    } else {
                        let source = result["source"].as_str().unwrap_or("item");
                        let error = result["error"]
                            .as_str()
                            .unwrap_or("Shortcut creation failed");
                        report.failures.push(format!("{source}: {error}"));
                        report.retry_paths.push(expected_source.clone());
                    }
                }
            }
            Ok(output) => {
                report.operation_error = Some(format!(
                    "PowerShell shortcut creation failed: {}",
                    String::from_utf8_lossy(&output.stderr).trim()
                ))
            }
            Err(error) => {
                report.operation_error = Some(format!("Could not start PowerShell: {error}"))
            }
        }
        report
    }
    #[cfg(not(windows))]
    {
        let _ = (sources, destination);
        let mut report = OperationReport::default();
        report.operation_error = Some("Shell shortcuts are available on Windows only".into());
        report
    }
}

/// Snapshot returned when a Drift Setup shortcut is applied. It can restore
/// the exact pre-operation link if a later setup step fails.
pub struct SetupShortcutChange {
    path: PathBuf,
    target: PathBuf,
    previous_data: Option<Vec<u8>>,
}

/// Ensure or remove the exact `Drift.lnk` setup entry. Existing links are
/// modified only when they already target this Drift executable.
pub fn set_setup_shortcut(
    executable: &Path,
    destination: &Path,
    enabled: bool,
) -> Result<SetupShortcutChange, FsError> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

        let path = destination.join("Drift.lnk");
        let previous_data = match std::fs::read(&path) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => {
                return Err(format!("Could not snapshot {}: {error}", path.display()).into())
            }
        };
        let payload = serde_json::json!({
            "path": path,
            "target": shortcut_target_path(executable),
            "enabled": enabled,
        });
        let encoded = base64_encode(&serde_json::to_vec(&payload).map_err(|e| e.to_string())?);
        let script = r#"
$ErrorActionPreference='Stop'
[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false)
$d=[Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('SETUP_PAYLOAD')) | ConvertFrom-Json
try {
  $ws=New-Object -ComObject WScript.Shell
  $p=[string]$d.path
  $target=[string]$d.target
  $exists=Test-Path -LiteralPath $p
  $owned=$false
  if($exists) {
    $existing=$ws.CreateShortcut($p)
    $owned=[string]::Equals($existing.TargetPath,$target,[StringComparison]::OrdinalIgnoreCase)
    if(!$owned) { throw 'Drift.lnk exists and does not target this Drift executable' }
  }
  if([bool]$d.enabled) {
    $s=$ws.CreateShortcut($p); $s.TargetPath=$target; $s.Save(); $outcome='installed'
  } elseif($owned) {
    Remove-Item -LiteralPath $p -Force; $outcome='removed'
  } else { $outcome='absent' }
  [Console]::Write((ConvertTo-Json -Compress @{ success=$true; outcome=$outcome }))
} catch {
  [Console]::Write((ConvertTo-Json -Compress @{ success=$false; error=$_.Exception.Message }))
  exit 2
}
"#
        .replace("SETUP_PAYLOAD", &encoded);
        let output = run_setup_powershell(&script, CREATE_NO_WINDOW)?;
        let result: serde_json::Value = serde_json::from_slice(&output.stdout)
            .map_err(|error| format!("Setup shortcut returned invalid results: {error}"))?;
        if result["success"].as_bool() != Some(true) {
            return Err(result["error"]
                .as_str()
                .unwrap_or("Shortcut update failed")
                .to_string()
                .into());
        }
        Ok(SetupShortcutChange {
            path,
            target: executable.to_path_buf(),
            previous_data,
        })
    }
    #[cfg(not(windows))]
    {
        let _ = (executable, destination, enabled);
        Err("Drift Setup shortcuts are available on Windows only".into())
    }
}

/// Restore the exact shortcut bytes captured by `set_setup_shortcut`, while
/// checking that a new, unrelated target has not claimed the path.
pub fn rollback_setup_shortcut(change: SetupShortcutChange) -> Result<(), FsError> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

        let previous = change.previous_data.map(|bytes| base64_encode(&bytes));
        let payload = serde_json::json!({
            "path": change.path,
            "target": shortcut_target_path(&change.target),
            "previous": previous,
        });
        let encoded = base64_encode(&serde_json::to_vec(&payload).map_err(|e| e.to_string())?);
        let script = r#"
$ErrorActionPreference='Stop'
[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false)
$d=[Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('SETUP_PAYLOAD')) | ConvertFrom-Json
try {
  $p=[string]$d.path
  $exists=Test-Path -LiteralPath $p
  if($exists) {
    $ws=New-Object -ComObject WScript.Shell
    $s=$ws.CreateShortcut($p)
    if(![string]::Equals($s.TargetPath,[string]$d.target,[StringComparison]::OrdinalIgnoreCase)) {
      throw 'A different shortcut now owns Drift.lnk; rollback left it unchanged'
    }
  }
  if($null -eq $d.previous) {
    if($exists) { Remove-Item -LiteralPath $p -Force }
  } else {
    $bytes=[Convert]::FromBase64String([string]$d.previous)
    if($exists) { [IO.File]::WriteAllBytes($p,$bytes) }
    else { $stream=[IO.File]::Open($p,[IO.FileMode]::CreateNew,[IO.FileAccess]::Write); try { $stream.Write($bytes,0,$bytes.Length) } finally { $stream.Dispose() } }
  }
  [Console]::Write((ConvertTo-Json -Compress @{ success=$true }))
} catch {
  [Console]::Write((ConvertTo-Json -Compress @{ success=$false; error=$_.Exception.Message }))
  exit 2
}
"#
        .replace("SETUP_PAYLOAD", &encoded);
        let output = run_setup_powershell(&script, CREATE_NO_WINDOW)?;
        let result: serde_json::Value = serde_json::from_slice(&output.stdout)
            .map_err(|error| format!("Setup rollback returned invalid results: {error}"))?;
        if result["success"].as_bool() == Some(true) {
            Ok(())
        } else {
            Err(result["error"]
                .as_str()
                .unwrap_or("Shortcut rollback failed")
                .to_string()
                .into())
        }
    }
    #[cfg(not(windows))]
    {
        let _ = change;
        Err("Drift Setup shortcuts are available on Windows only".into())
    }
}

#[cfg(windows)]
pub(super) fn run_setup_powershell(
    script: &str,
    creation_flags: u32,
) -> Result<std::process::Output, FsError> {
    use std::os::windows::process::CommandExt;
    let encoded = base64_encode(
        &script
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>(),
    );
    let output = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-EncodedCommand", &encoded])
        .creation_flags(creation_flags)
        .output()
        .map_err(|error| format!("Could not start PowerShell: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "PowerShell setup operation failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )
        .into());
    }
    Ok(output)
}

/// Expand Windows 8.3 short-file-name components (`SAMPLE~1`) to their long
/// display form so breadcrumbs, window titles and recents show full folder
/// names. Paths without a `~` component, missing paths and non-Windows
/// platforms return the input unchanged.
pub fn long_path_for(path: &Path) -> PathBuf {
    #[cfg(not(windows))]
    {
        return path.to_path_buf();
    }
    #[cfg(windows)]
    {
        use std::ffi::OsString;
        use std::os::windows::ffi::{OsStrExt, OsStringExt};
        use windows_sys::Win32::Storage::FileSystem::GetLongPathNameW;

        if !path.as_os_str().to_string_lossy().contains('~') {
            return path.to_path_buf();
        }
        let input = windows_api_path(path)
            .unwrap_or_else(|_| path.as_os_str().encode_wide().chain(Some(0)).collect());
        // SAFETY: input is NUL-terminated on both branches. A null buffer with length 0 only asks for the required size.
        let required = unsafe { GetLongPathNameW(input.as_ptr(), std::ptr::null_mut(), 0) };
        if required == 0 {
            // A path inside an archive has no long form of its own, but the
            // archive file does.
            if let Some(location) = crate::archives::locate(path) {
                let archive = long_path_for(&location.archive);
                if archive != location.archive {
                    return location
                        .inner
                        .iter()
                        .fold(archive, |path, part| path.join(part));
                }
            }
            // Missing paths have no long form; keep them navigable as-is.
            return path.to_path_buf();
        }
        let mut buffer = vec![0; required as usize];
        let length =
            // SAFETY: buffer was sized by the query above and its length is passed, so the API writes within it.
            unsafe { GetLongPathNameW(input.as_ptr(), buffer.as_mut_ptr(), buffer.len() as u32) };
        if length == 0 || length >= buffer.len() as u32 {
            return path.to_path_buf();
        }
        let target = OsString::from_wide(&buffer[..length as usize])
            .to_string_lossy()
            .into_owned();

        let unprefixed = if let Some(unc) = target.strip_prefix(r"\\?\UNC\") {
            format!(r"\\{unc}")
        } else {
            target.strip_prefix(r"\\?\").unwrap_or(&target).to_string()
        };
        PathBuf::from(unprefixed)
    }
}

#[cfg(windows)]
pub(super) fn shortcut_target_path(path: &Path) -> String {
    long_path_for(path).to_string_lossy().into_owned()
}

#[cfg(all(test, windows))]
pub(super) mod shortcut_fixture_tests {
    use super::{base64_encode, create_shortcuts, rollback_setup_shortcut, set_setup_shortcut};
    use std::os::windows::process::CommandExt;
    use std::process::Command;
    use std::time::{SystemTime, UNIX_EPOCH};
    use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

    #[test]
    fn shortcut_creation_preserves_unicode_targets_and_is_idempotent() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = crate::test_support::TestPath::new(
            std::env::temp_dir().join(format!("drift-shortcut-fixture-{stamp}")),
        );
        let destination = root.join("links");
        std::fs::create_dir_all(&destination).unwrap();
        let source = root.join("résumé & 文件.txt");
        std::fs::write(&source, "fixture").unwrap();

        let first = create_shortcuts(std::slice::from_ref(&source), &destination);
        assert_eq!(first.completed, 1, "{}", first.message("Shortcut"));
        assert!(first.failures.is_empty());
        assert!(first.operation_error.is_none());
        let link = destination.join("résumé & 文件.lnk");
        assert!(link.is_file());
        assert!(
            source.is_file(),
            "creating a shortcut must preserve its source"
        );

        let payload = base64_encode(&serde_json::to_vec(&link).unwrap());
        let script = format!(
            r#"[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false); $p=[Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('{}')) | ConvertFrom-Json; $ws=New-Object -ComObject WScript.Shell; [Console]::Write($ws.CreateShortcut([string]$p).TargetPath)"#,
            payload
        );
        let encoded_script = base64_encode(
            &script
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<_>>(),
        );
        let output = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-EncodedCommand",
                &encoded_script,
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .unwrap();
        assert!(output.status.success());
        let target = std::path::PathBuf::from(String::from_utf8(output.stdout).unwrap());
        assert_eq!(
            std::fs::canonicalize(target).unwrap(),
            std::fs::canonicalize(&source).unwrap()
        );

        let second = create_shortcuts(std::slice::from_ref(&source), &destination);
        assert_eq!(second.completed, 1, "{}", second.message("Shortcut"));
        assert!(second.failures.is_empty());
        let shortcuts = std::fs::read_dir(&destination)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .path()
                    .extension()
                    .is_some_and(|ext| ext.to_string_lossy().eq_ignore_ascii_case("lnk"))
            })
            .count();
        assert_eq!(shortcuts, 1, "repeat setup must update its owned shortcut");
    }

    #[test]
    fn setup_shortcut_choices_and_rollback_are_scoped_to_exact_owned_link() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = crate::test_support::TestPath::new(
            std::env::temp_dir().join(format!("drift-setup-shortcut-{stamp}")),
        );
        let destination = root.join("links");
        std::fs::create_dir_all(&destination).unwrap();
        let source = root.join("drift-fixture.exe");
        std::fs::write(&source, "fixture executable").unwrap();
        let link = destination.join("Drift.lnk");

        let install = set_setup_shortcut(&source, &destination, true).unwrap();
        assert!(link.is_file());
        rollback_setup_shortcut(install).unwrap();
        assert!(
            !link.exists(),
            "rollback removes only the created setup link"
        );

        let install = set_setup_shortcut(&source, &destination, true).unwrap();
        let original = std::fs::read(&link).unwrap();
        let remove = set_setup_shortcut(&source, &destination, false).unwrap();
        assert!(!link.exists(), "No removes an already owned setup link");
        rollback_setup_shortcut(remove).unwrap();
        assert_eq!(std::fs::read(&link).unwrap(), original);
        rollback_setup_shortcut(install).unwrap();

        let foreign_target = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        let foreign_target = std::path::PathBuf::from(foreign_target)
            .join("System32")
            .join("cmd.exe");
        let foreign = create_shortcuts(&[foreign_target], &destination);
        assert_eq!(foreign.completed, 1, "{}", foreign.message("Shortcut"));
        let foreign_link = destination.join("cmd.lnk");
        let foreign_bytes = std::fs::read(&foreign_link).unwrap();
        std::fs::rename(&foreign_link, &link).unwrap();
        assert!(set_setup_shortcut(&source, &destination, true).is_err());
        assert_eq!(
            std::fs::read(&link).unwrap(),
            foreign_bytes,
            "setup must leave an unrelated shortcut untouched"
        );
    }
}

#[cfg(all(test, windows))]
pub(super) mod long_path_fixture_tests {
    use super::{read_directory_snapshot, rename_no_replace, transfer_paths, TransferMode};
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn std_filesystem_rename_and_shell_copy_work_beyond_legacy_max_path() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = crate::test_support::TestPath::new(
            std::env::temp_dir().join(format!("drift-long-path-fixture-{stamp}")),
        );
        let mut deep = root.to_path_buf();
        for index in 0..5 {
            deep.push(format!("level-{index}-{}", "x".repeat(58)));
        }
        assert!(deep.to_string_lossy().encode_utf16().count() > 325);
        std::fs::create_dir_all(&deep).unwrap();

        let source = deep.join("source.txt");
        std::fs::write(&source, "long path fixture").unwrap();
        assert_eq!(std::fs::read(&source).unwrap(), b"long path fixture");
        assert!(read_directory_snapshot(&deep, true, true)
            .rows
            .iter()
            .any(|entry| entry.view.name.as_ref() == "source.txt"));

        let renamed = deep.join("renamed.txt");
        rename_no_replace(&source, &renamed).unwrap();
        assert_eq!(std::fs::read(&renamed).unwrap(), b"long path fixture");

        let case_renamed = deep.join("Renamed.txt");
        rename_no_replace(&renamed, &case_renamed).unwrap();
        assert_eq!(std::fs::read(&case_renamed).unwrap(), b"long path fixture");

        let destination = root.join("copies");
        std::fs::create_dir_all(&destination).unwrap();
        let report = transfer_paths(
            std::slice::from_ref(&case_renamed),
            &destination,
            TransferMode::Copy,
        );
        assert_eq!(report.completed, 1, "{}", report.message("Copy"));
        assert!(report.failures.is_empty());
        assert!(report.operation_error.is_none());
        assert_eq!(
            std::fs::read(destination.join("renamed.txt")).unwrap(),
            b"long path fixture"
        );
        assert!(case_renamed.exists(), "copy must leave the source in place");
    }
}

#[cfg(all(test, windows))]
pub(super) mod short_name_expansion_tests {
    use super::long_path_for;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn short_name_for(path: &std::path::Path) -> String {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;

        let input: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut buffer = vec![0u16; 32768];
        let length =
            // SAFETY: input is NUL-terminated and buffer is 32768 units with its length passed, so the call writes within it.
            unsafe { GetShortPathNameW(input.as_ptr(), buffer.as_mut_ptr(), buffer.len() as u32) };
        assert!(length > 0 && (length as usize) < buffer.len());
        String::from_utf16_lossy(&buffer[..length as usize])
    }

    #[test]
    fn short_components_expand_to_long_display_names() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = crate::test_support::TestPath::new(
            std::env::temp_dir().join(format!("drift-short-name-fixture-{stamp}")),
        );
        let long = root.join("Long Folder Name With Spaces");
        std::fs::create_dir_all(&long).unwrap();

        // `%TEMP%` itself can carry a short home component (`SAMPLE~1`), so the
        // expectation must go through the same expansion.
        let expected = long_path_for(&long);
        assert!(
            !expected.to_string_lossy().contains('~'),
            "fixture still short: {}",
            expected.display()
        );

        let short = short_name_for(&long);
        assert!(short.contains('~'), "{short}");
        assert_eq!(long_path_for(std::path::Path::new(&short)), expected);

        // Missing paths stay navigable as-is.
        let missing = long.join("does-not-exist~1");
        assert_eq!(long_path_for(&missing), missing);
    }
}

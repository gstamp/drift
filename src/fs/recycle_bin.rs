//! The Windows Recycle Bin as a source of listings and restores, plus its
//! item count and emptying. Deleting into the bin shares the shell delete
//! path with permanent delete, so it stays in `fs.rs`.

use super::{base64_encode, FsError, OperationReport};
use std::path::{Path, PathBuf};

/// A Windows Recycle Bin item with its stable shell path and original location.
#[derive(Clone, Debug)]
pub struct RecycleBinItem {
    pub id: PathBuf,
    pub name: String,
    pub original_location: String,
    pub deleted: String,
    pub deleted_secs: Option<u64>,
    pub is_folder: bool,
}

pub const RECYCLE_BIN_PATH: &str = "::{645FF040-5081-101B-9F08-00AA002F954E}";

pub fn is_recycle_bin_path(path: &Path) -> bool {
    path.to_string_lossy()
        .eq_ignore_ascii_case(RECYCLE_BIN_PATH)
}

/// Enumerate deleted items through the Windows Shell namespace. This is called
/// by the directory-read worker and never from list rendering.
pub fn read_recycle_bin() -> Result<Vec<RecycleBinItem>, FsError> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
        let script = r#"$ErrorActionPreference='Stop'; [Console]::OutputEncoding=[Text.UTF8Encoding]::new($false); $shell=New-Object -ComObject Shell.Application; $bin=$shell.Namespace(10); if(!$bin) { throw 'Recycle Bin namespace is unavailable' }; $items=@(foreach($item in $bin.Items()) { $date=$item.ExtendedProperty('System.Recycle.DateDeleted'); $ticks=$null; try { if($date) { $ticks=([DateTimeOffset]$date).ToUnixTimeSeconds() } } catch {}; [pscustomobject]@{ id=[string]$item.Path; name=[string]$item.Name; original=[string]$item.ExtendedProperty('System.Recycle.DeletedFrom'); deleted=[string]$date; deleted_secs=$ticks; folder=[bool]$item.IsFolder } }); ConvertTo-Json -InputObject @{items=@($items)} -Compress"#;
        let encoded = script
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>();
        let encoded = base64_encode(&encoded);
        let output = std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-EncodedCommand", &encoded])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|error| FsError::failed(format!("Could not inspect Recycle Bin: {error}")))?;
        if !output.status.success() {
            return Err(FsError::failed(format!(
                "Could not inspect Recycle Bin: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        let items: serde_json::Value = serde_json::from_slice(&output.stdout).map_err(|error| {
            FsError::invalid_data(format!("Recycle Bin returned invalid item data: {error}"))
        })?;
        let Some(items) = items.get("items").and_then(serde_json::Value::as_array) else {
            return Err(FsError::invalid_data(
                "Recycle Bin returned an invalid item list",
            ));
        };
        Ok(items
            .iter()
            .filter_map(|item| {
                Some(RecycleBinItem {
                    id: PathBuf::from(item["id"].as_str()?),
                    name: item["name"].as_str()?.to_string(),
                    original_location: item["original"].as_str().unwrap_or_default().to_string(),
                    deleted: item["deleted"].as_str().unwrap_or_default().to_string(),
                    deleted_secs: item["deleted_secs"]
                        .as_i64()
                        .and_then(|value| u64::try_from(value).ok()),
                    is_folder: item["folder"].as_bool().unwrap_or(false),
                })
            })
            .collect())
    }
    #[cfg(not(windows))]
    {
        Err(FsError::failed(
            "Recycle Bin browsing is currently available on Windows only",
        ))
    }
}

fn restore_result_report(ids: &[PathBuf], output: &[u8]) -> OperationReport {
    let mut report = OperationReport::default();
    let results: serde_json::Value = match serde_json::from_slice(output) {
        Ok(results) => results,
        Err(error) => {
            report.operation_error = Some(format!("Restore returned invalid results: {error}"));
            return report;
        }
    };
    let Some(results) = results.get("items").and_then(serde_json::Value::as_array) else {
        report.operation_error = Some("Restore returned no item results".into());
        return report;
    };
    if results.len() != ids.len() {
        report.operation_error = Some(format!(
            "Restore returned {} result(s) for {} item(s)",
            results.len(),
            ids.len()
        ));
        return report;
    }
    for (expected_id, result) in ids.iter().zip(results) {
        if result["id"].as_str() != Some(expected_id.to_string_lossy().as_ref())
            || result["success"].as_bool().is_none()
        {
            report.operation_error =
                Some("Restore returned malformed or mismatched per-item results".into());
            report.completed = 0;
            report.completed_items.clear();
            report.failures.clear();
            return report;
        }
        if result["success"].as_bool() == Some(true) {
            report.completed += 1;
            if let (Some(original), Some(name)) =
                (result["original"].as_str(), result["name"].as_str())
            {
                report
                    .completed_items
                    .push((expected_id.clone(), PathBuf::from(original).join(name)));
            }
        } else {
            let path = result["id"].as_str().unwrap_or("item");
            let error = result["error"].as_str().unwrap_or("Restore failed");
            report.failures.push(format!("{path}: {error}"));
        }
    }
    report
}

/// Restore selected shell item IDs to their original locations. Each result is
/// counted only after the shell removes the item from the Recycle Bin.
pub fn restore_recycle_bin_items(ids: &[PathBuf]) -> OperationReport {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
        let payload = serde_json::json!({"ids": ids});
        let payload = serde_json::to_vec(&payload).unwrap_or_default();
        let payload = base64_encode(&payload);
        let script = format!(
            r#"$ErrorActionPreference='Stop'; [Console]::OutputEncoding=[Text.UTF8Encoding]::new($false); $d=[Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('{}')) | ConvertFrom-Json; $bin=(New-Object -ComObject Shell.Application).Namespace(10); $r=@(); foreach($id in $d.ids) {{ try {{ $item=$bin.Items() | Where-Object {{ [string]$_.Path -ceq [string]$id }} | Select-Object -First 1; if(!$item) {{ throw 'Item is no longer in the Recycle Bin' }}; $original=[string]$item.ExtendedProperty('System.Recycle.DeletedFrom'); $name=[string]$item.Name; $item.InvokeVerb('undelete'); $deadline=[DateTime]::UtcNow.AddSeconds(30); do {{ Start-Sleep -Milliseconds 100; $still=$bin.Items() | Where-Object {{ [string]$_.Path -ceq [string]$id }} | Select-Object -First 1 }} while($still -and [DateTime]::UtcNow -lt $deadline); if($still) {{ throw 'Restore was canceled, blocked by a conflict, or did not finish within 30 seconds' }}; $r += @{{ id=[string]$id; success=$true; original=$original; name=$name }} }} catch {{ $r += @{{ id=[string]$id; success=$false; error=$_.Exception.Message }} }} }}; ConvertTo-Json -InputObject @{{items=@($r)}} -Compress"#,
            payload
        );
        let encoded = script
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>();
        let encoded = base64_encode(&encoded);
        let mut report = OperationReport::default();
        let output = std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-EncodedCommand", &encoded])
            .creation_flags(CREATE_NO_WINDOW)
            .output();
        match output {
            Ok(output) if output.status.success() => {
                return restore_result_report(ids, &output.stdout)
            }
            Ok(output) => {
                report.operation_error = Some(format!(
                    "Restore operation failed: {}",
                    String::from_utf8_lossy(&output.stderr).trim()
                ))
            }
            Err(error) => {
                report.operation_error = Some(format!(
                    "Could not start Windows restore operation: {error}"
                ))
            }
        }
        report
    }
    #[cfg(not(windows))]
    {
        let _ = ids;
        let mut report = OperationReport::default();
        report.operation_error =
            Some("Recycle Bin restore is currently available on Windows only".into());
        report
    }
}

/// Return the number of items in the current user's Recycle Bin, if Windows
/// can query it. None means the platform or shell could not provide a count.
#[cfg(windows)]
pub fn recycle_bin_item_count() -> Option<u32> {
    use windows_sys::Win32::UI::Shell::{SHQueryRecycleBinW, SHQUERYRBINFO};
    let mut info = SHQUERYRBINFO {
        cbSize: std::mem::size_of::<SHQUERYRBINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: A null root asks for every drive. cbSize is set and info outlives the call, which writes into it.
    let result = unsafe { SHQueryRecycleBinW(std::ptr::null(), &mut info) };
    (result >= 0).then_some(info.i64NumItems.min(u32::MAX as i64) as u32)
}

#[cfg(not(windows))]
pub fn recycle_bin_item_count() -> Option<u32> {
    None
}

/// Permanently remove every item in the current user's Windows Recycle Bin.
/// The caller must obtain explicit confirmation before invoking this.
#[cfg(windows)]
pub fn empty_recycle_bin() -> Result<(), FsError> {
    use windows_sys::Win32::UI::Shell::SHEmptyRecycleBinW;
    // SAFETY: A null window and a null path ask for every drive. The caller must have confirmed the empty action, as the doc above says.
    let result = unsafe { SHEmptyRecycleBinW(std::ptr::null_mut(), std::ptr::null(), 0) };
    if result >= 0 {
        Ok(())
    } else {
        Err(FsError::failed(format!(
            "Windows could not empty the Recycle Bin (0x{:08X})",
            result as u32
        )))
    }
}

#[cfg(not(windows))]
pub fn empty_recycle_bin() -> Result<(), FsError> {
    Err(FsError::failed(
        "Emptying the Recycle Bin is currently available on Windows only",
    ))
}

#[cfg(test)]
mod recycle_bin_result_tests {
    use super::restore_result_report;
    use std::path::PathBuf;

    #[test]
    fn restore_reports_require_matching_per_item_results() {
        let ids = vec![
            PathBuf::from(r"C:\$Recycle.Bin\$R001"),
            PathBuf::from(r"C:\$Recycle.Bin\$R002"),
        ];
        let complete = serde_json::json!({
            "items": [
                {"id": ids[0].to_string_lossy(), "success": true},
                {"id": ids[1].to_string_lossy(), "success": false, "error": "Restore canceled"}
            ]
        });
        let report = restore_result_report(&ids, &serde_json::to_vec(&complete).unwrap());
        assert_eq!(report.completed, 1);
        assert_eq!(report.failures.len(), 1);
        assert!(report.operation_error.is_none());

        let mismatched = serde_json::json!({
            "items": [{"id": ids[1].to_string_lossy(), "success": true}]
        });
        let report = restore_result_report(&ids, &serde_json::to_vec(&mismatched).unwrap());
        assert_eq!(report.completed, 0);
        assert!(report.operation_error.is_some());

        let malformed = restore_result_report(&ids, b"{");
        assert_eq!(malformed.completed, 0);
        assert!(malformed.operation_error.is_some());
    }
}

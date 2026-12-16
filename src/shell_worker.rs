//! Process isolation for third-party Windows shell extension enumeration.
use crate::fs;
use std::path::{Path, PathBuf};
#[cfg(windows)]
use std::process::Command;

#[cfg(windows)]
#[derive(serde::Serialize, serde::Deserialize)]
struct ShellContextMenuWorkerRequest {
    paths: Vec<PathBuf>,
    background: Option<PathBuf>,
}

#[cfg(windows)]
pub(crate) fn list_shell_actions(
    paths: &[PathBuf],
    background: Option<&Path>,
) -> Result<Vec<fs::ShellContextCommand>, fs::FsError> {
    use std::io::Write;
    use std::process::Stdio;

    let request = ShellContextMenuWorkerRequest {
        paths: paths.to_vec(),
        background: background.map(Path::to_path_buf),
    };
    let request_json = serde_json::to_vec(&request)
        .map_err(|error| format!("Could not prepare the Windows shell query: {error}"))?;
    let executable = std::env::current_exe()
        .map_err(|error| format!("Could not locate Drift for the Windows shell query: {error}"))?;
    let mut child = Command::new(executable)
        .arg("--shell-context-menu-worker")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("Could not start the Windows shell query: {error}"))?;

    let write_result = match child.stdin.take() {
        Some(mut stdin) => stdin.write_all(&request_json),
        None => Err(std::io::Error::new(
            std::io::ErrorKind::BrokenPipe,
            "worker stdin was not available",
        )),
    };
    let output = child
        .wait_with_output()
        .map_err(|error| format!("Could not collect the Windows shell query: {error}"))?;
    if let Err(error) = write_result {
        return Err(format!("Could not send the Windows shell query: {error}").into());
    }

    log_worker_stderr(&output.stderr);
    if !output.status.success() {
        return Err(format!("Windows shell query exited with status {}", output.status).into());
    }
    serde_json::from_slice::<Result<Vec<fs::ShellContextCommand>, String>>(&output.stdout)
        .map_err(|error| {
            fs::FsError::failed(format!(
                "Could not read the Windows shell query response: {error}"
            ))
        })?
        .map_err(fs::FsError::failed)
}

#[cfg(windows)]
fn log_worker_stderr(stderr: &[u8]) {
    // The concise DriveFS warning is a user override of the review's raw-stderr
    // preference. See docs/shell-worker-diagnostics.md before changing policy.
    let stderr = String::from_utf8_lossy(stderr);
    if stderr.trim().is_empty() {
        return;
    }

    let is_drive_pipe_warning = stderr.contains("GoogleDriveFSPipe")
        || stderr.contains("drive.ds.Status='UNAVAILABLE_RESOURCE'");
    if is_drive_pipe_warning {
        eprintln!("[WARN] Google Drive's shell extension could not reach DriveFS while Drift loaded shell actions.");
    }

    let remaining = if is_drive_pipe_warning {
        stderr
            .lines()
            .filter(|line| {
                !line.contains("GoogleDriveFSPipe")
                    && !line.contains("drive.ds.Status='UNAVAILABLE_RESOURCE'")
                    && !line.contains("apps/drive/fs/ipc/")
                    && !line.starts_with("=== Source Location Trace:")
                    && !line.starts_with("WARNING: Logging before InitGoogle()")
            })
            .collect::<Vec<_>>()
            .join("\n")
    } else {
        stderr.into_owned()
    };
    if !remaining.trim().is_empty() {
        eprintln!("{remaining}");
    }
}

#[cfg(not(windows))]
pub(crate) fn list_shell_actions(
    paths: &[PathBuf],
    background: Option<&Path>,
) -> Result<Vec<fs::ShellContextCommand>, fs::FsError> {
    if let Some(folder) = background {
        fs::list_shell_background_commands(folder)
    } else {
        fs::list_shell_context_commands(paths)
    }
}

#[cfg(windows)]
pub(crate) fn run_shell_context_menu_worker() {
    use std::io::Read;
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};

    struct ComApartment;
    impl Drop for ComApartment {
        fn drop(&mut self) {
            // SAFETY: ComApartment is built only after CoInitializeEx succeeded in the Ok arm, so this CoUninitialize balances a successful CoInitializeEx on the same thread.
            unsafe { CoUninitialize() };
        }
    }

    // SAFETY: CoInitializeEx takes no pointers. The HRESULT is checked with .ok(), and the matching CoUninitialize runs in ComApartment's Drop only when it succeeded.
    let result = match unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok() {
        Err(error) => Err(fs::FsError::failed(format!(
            "Could not initialize the Windows shell query: {error}"
        ))),
        Ok(()) => {
            let _apartment = ComApartment;
            (|| {
                let mut input = Vec::new();
                std::io::stdin()
                    .read_to_end(&mut input)
                    .map_err(|error| format!("Could not read the Windows shell query: {error}"))?;
                let request: ShellContextMenuWorkerRequest = serde_json::from_slice(&input)
                    .map_err(|error| format!("Could not parse the Windows shell query: {error}"))?;
                if let Some(folder) = request.background {
                    fs::list_shell_background_commands(&folder)
                } else {
                    fs::list_shell_context_commands(&request.paths)
                }
            })()
        }
    };

    // The wire format stays a string result, so the parent reads the same JSON as before.
    let result = result.map_err(|error| error.to_string());
    if serde_json::to_writer(std::io::stdout().lock(), &result).is_err() {
        std::process::exit(1);
    }
}

#[cfg(not(windows))]
pub(crate) fn run_shell_context_menu_worker() {}

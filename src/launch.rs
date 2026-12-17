use crate::config::ClosedTab;
use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum LaunchTarget {
    #[default]
    Current,
    NewTab,
    NewWindow,
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct LaunchRequest {
    pub paths: Vec<PathBuf>,
    pub target: LaunchTarget,
    /// Full tab state transferred to a newly launched window.
    #[serde(default)]
    pub initial_tab: Option<ClosedTab>,
    /// Set by Windows shell verbs. With no path, opens Drift's This PC view.
    pub shell_open: bool,
    #[serde(default)]
    pub tab_transfer_window: bool,
    #[serde(default)]
    pub tab_window_bounds: Option<crate::tab_workspace::Rect>,
}

impl LaunchRequest {
    /// A launch with nothing to hand to a running instance: the ordinary
    /// taskbar, Start-menu, or desktop-icon click with no arguments. Each of
    /// these should get its own window, including when Drift is already
    /// running on another virtual desktop.
    pub fn is_bare_launch(&self) -> bool {
        self.paths.is_empty()
            && !self.shell_open
            && self.initial_tab.is_none()
            && !self.tab_transfer_window
    }
}

/// Whether a launch should be handed to the running instance instead of
/// opening a fresh window. Only launches carrying a destination are forwarded;
/// bare launches and explicit new-window launches always open their own window.
pub fn should_forward_to_running_instance(request: &LaunchRequest) -> bool {
    request.target != LaunchTarget::NewWindow && !request.is_bare_launch()
}

/// Write a tab snapshot to a one-shot temp file for a spawned Drift process.
pub fn write_tab_state(snapshot: &ClosedTab) -> io::Result<PathBuf> {
    let contents = serde_json::to_vec(snapshot)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    let directory = std::env::temp_dir();

    for attempt in 0..16 {
        // The name is the process, the time and the attempt. `create_new`
        // refuses a name that exists, so a clash just moves on to the next
        // attempt with a fresh timestamp.
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = directory.join(format!(
            "drift-tab-state-{}-{timestamp}-{attempt}.json",
            std::process::id()
        ));
        let mut file = match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        };
        if let Err(error) = file.write_all(&contents) {
            let _ = fs::remove_file(&path);
            return Err(error);
        }
        return Ok(path);
    }

    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not reserve a tab-state handoff file",
    ))
}

fn read_tab_state(path: &Path) -> Option<ClosedTab> {
    let filename = path.file_name()?.to_str()?;
    if !path.is_absolute()
        || path.parent()? != std::env::temp_dir()
        || !filename.starts_with("drift-tab-state-")
        || !filename.ends_with(".json")
    {
        return None;
    }
    let result = fs::read(path)
        .ok()
        .and_then(|contents| serde_json::from_slice(&contents).ok());
    let _ = fs::remove_file(path);
    result
}

pub fn parse_launch_args(args: impl IntoIterator<Item = OsString>) -> LaunchRequest {
    let mut request = LaunchRequest::default();
    let mut positional_only = false;
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        if !positional_only {
            match arg.to_str() {
                Some("--") => {
                    positional_only = true;
                    continue;
                }
                Some("--new-tab") => {
                    request.target = LaunchTarget::NewTab;
                    continue;
                }
                Some("--new-window") => {
                    request.target = LaunchTarget::NewWindow;
                    continue;
                }
                Some("--new-window-state") => {
                    request.target = LaunchTarget::NewWindow;
                    if let Some(path) = args.next() {
                        request.initial_tab = read_tab_state(Path::new(&path));
                    }
                    continue;
                }
                Some("--tab-transfer-window") => {
                    request.target = LaunchTarget::NewWindow;
                    request.tab_transfer_window = true;
                    continue;
                }
                Some("--tab-window-bounds") => {
                    request.tab_window_bounds = args
                        .next()
                        .and_then(|v| v.to_str().and_then(|v| serde_json::from_str(v).ok()));
                    continue;
                }
                Some("--shell-open") => {
                    request.shell_open = true;
                    continue;
                }
                _ => {}
            }
        }
        request
            .paths
            .push(absolute_launch_path(repair_quoted_root(arg)));
    }
    request
}

/// Shell verbs pass `"%1"`. For a drive root that expands to `"C:\"`, and the
/// command-line rules read `\"` as an escaped quote, so Drift receives `C:"`.
/// No Windows path contains a quote, so a trailing one is that artifact.
fn repair_quoted_root(arg: OsString) -> PathBuf {
    let Some(text) = arg.to_str() else {
        return PathBuf::from(arg);
    };
    let Some(trimmed) = text.strip_suffix('"') else {
        return PathBuf::from(arg);
    };
    let bytes = trimmed.as_bytes();
    if bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        PathBuf::from(format!("{trimmed}\\"))
    } else {
        PathBuf::from(trimmed)
    }
}

/// Resolve a launch argument against the directory that launched Drift. A
/// forwarded request is handled by another process, whose working directory
/// may differ, so relative paths such as `.` must not survive parsing.
fn absolute_launch_path(path: PathBuf) -> PathBuf {
    std::path::absolute(&path).unwrap_or(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(args: &[&str]) -> LaunchRequest {
        parse_launch_args(args.iter().map(|arg| std::ffi::OsString::from(*arg)))
    }

    #[test]
    fn only_folder_and_tab_launches_forward_to_the_running_instance() {
        let bare = request(&[]);
        assert!(bare.is_bare_launch());
        assert!(!should_forward_to_running_instance(&bare));

        let folder = request(&[r"C:\Downloads"]);
        assert!(!folder.is_bare_launch());
        assert!(should_forward_to_running_instance(&folder));

        let tab = request(&["--new-tab", "--shell-open", r"C:\Downloads"]);
        assert!(should_forward_to_running_instance(&tab));

        let new_window = request(&["--new-window", "--shell-open"]);
        assert!(!should_forward_to_running_instance(&new_window));

        let transfer = request(&["--tab-transfer-window"]);
        assert!(!should_forward_to_running_instance(&transfer));
    }

    #[test]
    fn a_drive_root_quoted_by_a_shell_verb_opens_the_drive() {
        // `"C:\"` from a `"%1"` verb reaches Drift as `C:"`.
        let drive = request(&["--new-tab", "--shell-open", "C:\""]);
        assert_eq!(drive.paths, vec![PathBuf::from(r"C:\")]);

        let folder = request(&["--shell-open", r#"D:\Media""#]);
        assert_eq!(folder.paths, vec![PathBuf::from(r"D:\Media")]);
    }

    #[test]
    fn relative_launch_paths_resolve_against_the_launch_directory() {
        let cwd = std::env::current_dir().expect("current directory");
        let dot = request(&["."]);
        assert_eq!(dot.paths, vec![cwd.clone()]);

        let child = request(&["sub"]);
        assert_eq!(child.paths, vec![cwd.join("sub")]);

        let parent = request(&[".."]);
        assert_eq!(
            parent.paths,
            vec![cwd.parent().expect("parent").to_path_buf()]
        );

        let absolute = request(&[r"C:\Downloads"]);
        assert_eq!(absolute.paths, vec![PathBuf::from(r"C:\Downloads")]);
    }
}

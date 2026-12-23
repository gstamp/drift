//! Shell operations: open, drop targets, terminal, properties, reveal, known
//! folders, and place resolution.

use super::FsError;
use super::*;

pub(super) fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut output = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let a = chunk[0];
        let b = *chunk.get(1).unwrap_or(&0);
        let c = *chunk.get(2).unwrap_or(&0);
        output.push(TABLE[(a >> 2) as usize] as char);
        output.push(TABLE[(((a & 3) << 4) | (b >> 4)) as usize] as char);
        output.push(if chunk.len() > 1 {
            TABLE[(((b & 15) << 2) | (c >> 6)) as usize] as char
        } else {
            '='
        });
        output.push(if chunk.len() > 2 {
            TABLE[(c & 63) as usize] as char
        } else {
            '='
        });
    }
    output
}

/// Open a file or folder with its registered Windows application.
pub fn open_with_default_app(path: &Path) -> Result<(), FsError> {
    // Apps cannot read inside an archive; they get a cached extracted copy.
    if crate::archives::is_member(path) {
        let extracted = crate::archives::materialize(path)?;
        return open_with_default_app(&extracted);
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
        let verb: Vec<u16> = "open".encode_utf16().chain(Some(0)).collect();
        let target = windows_api_path(path).map_err(|error| error.to_string())?;
        // SAFETY: verb and target are NUL-terminated and live for the call. ShellExecuteW does not keep them.
        let result = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                verb.as_ptr(),
                target.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            )
        };
        if result as isize > 32 {
            Ok(())
        } else {
            Err(shell_action_failure("open", path).into())
        }
    }
    #[cfg(not(windows))]
    {
        let opener = if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        };
        Command::new(opener)
            .arg(path)
            .spawn()
            .map(|_| ())
            .map_err(|e| FsError::failed(e.to_string()))
    }
}

pub fn supports_drop_target(target: &Path) -> bool {
    let extension = target
        .extension()
        .map(|extension| extension.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    matches!(
        extension.as_str(),
        "exe" | "com" | "bat" | "cmd" | "ps1" | "vbs" | "js" | "wsf" | "py"
    )
}

/// Open an executable or registered script with dropped paths as its arguments.
pub fn open_drop_target(target: &Path, paths: &[PathBuf]) -> Result<(), FsError> {
    if !supports_drop_target(target) {
        return Err(format!(
            "{} is not an executable or supported script",
            target.display()
        )
        .into());
    }
    if !target.is_file() {
        return Err(format!("Drop target no longer exists: {}", target.display()).into());
    }
    if paths.is_empty() {
        return Ok(());
    }

    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};

        let verb: Vec<u16> = "open".encode_utf16().chain(Some(0)).collect();
        let target_path = target;
        let target = windows_api_path(target_path).map_err(|error| error.to_string())?;
        let parameters = windows_argument_list(paths);
        // SAFETY: verb, target and parameters are NUL-terminated and live for the call. ShellExecuteW does not keep them.
        let result = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                verb.as_ptr(),
                target.as_ptr(),
                parameters.as_ptr(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            )
        };
        if result as isize > 32 {
            Ok(())
        } else {
            Err(shell_action_failure("run", target_path).into())
        }
    }
    #[cfg(not(windows))]
    {
        Command::new(target)
            .args(paths)
            .spawn()
            .map(|_| ())
            .map_err(|error| error.to_string())
    }
}

#[cfg(windows)]
pub(super) fn windows_argument_list(paths: &[PathBuf]) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;

    let mut result = Vec::new();
    for (index, path) in paths.iter().enumerate() {
        if index > 0 {
            result.push(b' ' as u16);
        }
        let argument: Vec<u16> = path.as_os_str().encode_wide().collect();
        result.push(b'"' as u16);
        let mut backslashes = 0usize;
        for unit in argument {
            if unit == b'\\' as u16 {
                backslashes += 1;
            } else if unit == b'"' as u16 {
                result.extend(std::iter::repeat_n(b'\\' as u16, backslashes * 2 + 1));
                result.push(unit);
                backslashes = 0;
            } else {
                result.extend(std::iter::repeat_n(b'\\' as u16, backslashes));
                result.push(unit);
                backslashes = 0;
            }
        }
        result.extend(std::iter::repeat_n(b'\\' as u16, backslashes * 2));
        result.push(b'"' as u16);
    }
    result.push(0);
    result
}

/// Locate Windows Terminal through its app execution alias.
///
/// Resolving `wt.exe` through `PATH` can launch an unrelated program with
/// the same name (for example worktrunk's `wt.exe`), which accepts the spawn
/// and exits without opening a terminal.
#[cfg(windows)]
fn windows_terminal_program(local_app_data: Option<&Path>) -> Option<PathBuf> {
    let alias = local_app_data?
        .join("Microsoft")
        .join("WindowsApps")
        .join("wt.exe");
    alias.exists().then_some(alias)
}

/// Open a folder in the selected shell profile.
pub fn open_terminal(path: &Path, profile: &str, custom_program: &str) -> Result<(), FsError> {
    // A terminal cannot start inside an archive; use the folder that holds it.
    if let Some(location) = crate::archives::locate(path) {
        let folder = location.archive.parent().unwrap_or(&location.archive);
        return open_terminal(folder, profile, custom_program);
    }
    #[cfg(windows)]
    {
        match profile {
            "powershell" => {
                if Command::new("pwsh.exe")
                    .arg("-NoExit")
                    .current_dir(path)
                    .spawn()
                    .is_ok()
                {
                    return Ok(());
                }
                Command::new("powershell.exe")
                    .arg("-NoExit")
                    .current_dir(path)
                    .spawn()
                    .map(|_| ())
                    .map_err(|e| FsError::failed(e.to_string()))
            }
            "cmd" => Command::new("cmd.exe")
                .args(["/K", "cd", "/d"])
                .arg(path)
                .spawn()
                .map(|_| ())
                .map_err(|e| FsError::failed(e.to_string())),
            "custom" => {
                if custom_program.trim().is_empty() {
                    return Err("Choose a custom terminal program in Options first".into());
                }
                Command::new(custom_program)
                    .current_dir(path)
                    .spawn()
                    .map(|_| ())
                    .map_err(|e| FsError::failed(e.to_string()))
            }
            _ => {
                let local_app_data = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
                if let Some(program) = windows_terminal_program(local_app_data.as_deref()) {
                    if Command::new(program).arg("-d").arg(path).spawn().is_ok() {
                        return Ok(());
                    }
                }
                Command::new("cmd.exe")
                    .args(["/K", "cd", "/d"])
                    .arg(path)
                    .spawn()
                    .map(|_| ())
                    .map_err(|e| FsError::failed(e.to_string()))
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (profile, custom_program);
        Command::new("x-terminal-emulator")
            .arg("--working-directory")
            .arg(path)
            .spawn()
            .map(|_| ())
            .map_err(|e| FsError::failed(e.to_string()))
    }
}

/// Open the Windows shell's Properties dialog for a file or folder.
pub fn show_properties(path: &Path) -> Result<(), FsError> {
    if let Some(location) = crate::archives::locate(path).filter(|location| !location.is_root()) {
        return show_properties(&location.archive);
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::Shell::{SHObjectProperties, SHOP_FILEPATH};
        // The "properties" verb is not registered for most file types, so ShellExecuteW
        // fails with SE_ERR_NOASSOC (31). SHObjectProperties opens the shell's dialog for any path.
        let target = windows_api_path(path).map_err(|error| error.to_string())?;
        // SAFETY: target is NUL-terminated and lives for the call. A null owner and page are optional, and SHObjectProperties does not keep the path.
        let shown = unsafe {
            SHObjectProperties(
                std::ptr::null_mut(),
                SHOP_FILEPATH as u32,
                target.as_ptr(),
                std::ptr::null(),
            )
        };
        if shown != 0 {
            Ok(())
        } else {
            Err(shell_action_failure("open Properties for", path).into())
        }
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Err("Properties dialogs are currently available on Windows only".to_string())
    }
}

/// Show the Windows shell context menu for one or more items.
///
/// The shell supplies the available commands, including commands registered by
/// installed applications and shell extensions. `Ok(false)` means the user
/// dismissed the menu without choosing a command.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct ShellContextCommand {
    /// Text shown by the shell, without the Windows accelerator marker.
    pub label: String,
    /// Optional keyboard shortcut displayed by the Windows menu.
    pub shortcut: Option<String>,
    /// Shell-provided canonical verb, when the extension exposes one.
    pub verb: Option<String>,
    /// Menu command offset used only to rebuild and identify this live action.
    pub command_offset: u32,
    /// Parent submenu labels, from the root menu down to the direct parent.
    pub category: String,
    /// `Some` identifies a submenu, including an empty or unavailable submenu.
    pub children: Option<Vec<ShellContextCommand>>,
    pub enabled: bool,
    pub checked: bool,
    pub separator_before: bool,
    /// The icon Windows drew for this item, as PNG. Stored as base64 in the worker's JSON.
    #[serde(default, skip_serializing_if = "Option::is_none", with = "base64_png")]
    pub icon_png: Option<Vec<u8>>,
}

/// Serializes an optional PNG as a base64 string, which is much smaller than a JSON byte array.
mod base64_png {
    use base64::Engine;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(
        bytes: &Option<Vec<u8>>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match bytes {
            Some(bytes) => {
                serializer.serialize_str(&base64::engine::general_purpose::STANDARD.encode(bytes))
            }
            None => serializer.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<Vec<u8>>, D::Error> {
        let encoded = Option::<String>::deserialize(deserializer)?;
        encoded
            .map(|encoded| {
                base64::engine::general_purpose::STANDARD
                    .decode(encoded)
                    .map_err(serde::de::Error::custom)
            })
            .transpose()
    }
}

impl ShellContextCommand {
    /// Executable leaves in shell order, shared by pinning and invocation matching.
    pub(crate) fn enabled_leaves(commands: &[Self]) -> Vec<&Self> {
        fn append<'a>(
            commands: &'a [ShellContextCommand],
            leaves: &mut Vec<&'a ShellContextCommand>,
        ) {
            for command in commands {
                if !command.enabled {
                    continue;
                }
                if let Some(children) = &command.children {
                    append(children, leaves);
                } else {
                    leaves.push(command);
                }
            }
        }
        let mut leaves = Vec::new();
        append(commands, &mut leaves);
        leaves
    }
}

pub fn show_shell_context_menu(paths: &[PathBuf]) -> Result<bool, FsError> {
    // The Windows zip handler would offer commands that modify the archive.
    if paths.iter().any(|path| crate::archives::is_member(path)) {
        return Ok(false);
    }
    #[cfg(windows)]
    {
        shell_context_menu::show(paths)
    }
    #[cfg(not(windows))]
    {
        let _ = paths;
        Err("The Windows shell context menu is available on Windows only".to_string())
    }
}

/// Enumerate searchable shell and shell-extension actions for a file selection.
pub fn list_shell_context_commands(paths: &[PathBuf]) -> Result<Vec<ShellContextCommand>, FsError> {
    if paths.iter().any(|path| crate::archives::is_member(path)) {
        return Ok(Vec::new());
    }
    #[cfg(windows)]
    {
        shell_context_menu::list(paths)
    }
    #[cfg(not(windows))]
    {
        let _ = paths;
        Ok(Vec::new())
    }
}

/// Rebuild the shell menu for the same selection and invoke the matching action.
/// Canonical verbs are preferred because command offsets may change as extensions
/// update their menus. Labels and submenu paths provide a fallback for extensions
/// that do not expose canonical verbs.
pub fn invoke_shell_context_command(
    paths: &[PathBuf],
    requested: &ShellContextCommand,
) -> Result<(), FsError> {
    #[cfg(windows)]
    {
        shell_context_menu::invoke(paths, requested)
    }
    #[cfg(not(windows))]
    {
        let _ = (paths, requested);
        Err("Windows shell actions are available on Windows only".to_string())
    }
}

/// Enumerate Windows shell actions for the background of a folder.
pub fn list_shell_background_commands(folder: &Path) -> Result<Vec<ShellContextCommand>, FsError> {
    if crate::archives::is_location(folder) {
        return Ok(Vec::new());
    }
    #[cfg(windows)]
    {
        shell_context_menu::list_background(folder)
    }
    #[cfg(not(windows))]
    {
        let _ = folder;
        Ok(Vec::new())
    }
}

/// Rebuild and invoke an action from the background menu of a folder.
pub fn invoke_shell_background_command(
    folder: &Path,
    requested: &ShellContextCommand,
) -> Result<(), FsError> {
    #[cfg(windows)]
    {
        shell_context_menu::invoke_background(folder, requested)
    }
    #[cfg(not(windows))]
    {
        let _ = (folder, requested);
        Err("Windows shell actions are available on Windows only".to_string())
    }
}

/// Show the original Windows shell background menu for a folder.
pub fn show_shell_background_context_menu(folder: &Path) -> Result<bool, FsError> {
    if crate::archives::is_location(folder) {
        return Ok(false);
    }
    #[cfg(windows)]
    {
        shell_context_menu::show_background(folder)
    }
    #[cfg(not(windows))]
    {
        let _ = folder;
        Err("The Windows shell context menu is available on Windows only".to_string())
    }
}

/// Reveal an item in Windows Explorer, selecting files when possible.
pub fn reveal_in_explorer(path: &Path) -> Result<(), FsError> {
    // Explorer cannot select an item inside a zip; reveal the archive instead.
    if let Some(location) = crate::archives::locate(path).filter(|location| !location.is_root()) {
        return reveal_in_explorer(&location.archive);
    }
    #[cfg(windows)]
    {
        let normalized = windows_api_path(path).map_err(|error| error.to_string())?;
        let normalized =
            String::from_utf16_lossy(&normalized[..normalized.len().saturating_sub(1)]);
        let arg = if path.is_dir() {
            normalized
        } else {
            format!("/select,{normalized}")
        };
        Command::new("explorer.exe")
            .arg(arg)
            .spawn()
            .map(|_| ())
            .map_err(|error| format!("{}: {error}", shell_action_failure("reveal", path)).into())
    }
    #[cfg(not(windows))]
    {
        let parent = if path.is_dir() {
            path
        } else {
            path.parent().unwrap_or(path)
        };
        open_with_default_app(parent)
    }
}

#[cfg(windows)]
pub(super) fn known_folder(folder_id: &windows_sys::core::GUID) -> Option<PathBuf> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::SHGetKnownFolderPath;

    let mut raw_path = std::ptr::null_mut();
    // SAFETY: folder_id is a KNOWNFOLDERID passed by reference, and raw_path is a live out-parameter. On success the string is freed below with CoTaskMemFree.
    let result = unsafe { SHGetKnownFolderPath(folder_id, 0, std::ptr::null_mut(), &mut raw_path) };
    if result < 0 || raw_path.is_null() {
        return None;
    }

    // SAFETY: raw_path is the NUL-terminated string that SHGetKnownFolderPath allocated. It is non-null here, and it is read up to its terminator before it is freed.
    let path = unsafe {
        let mut length = 0;
        while *raw_path.add(length) != 0 {
            length += 1;
        }
        PathBuf::from(OsString::from_wide(std::slice::from_raw_parts(
            raw_path, length,
        )))
    };
    // SAFETY: raw_path came from SHGetKnownFolderPath, which allocates it with the COM task allocator. It is freed exactly once, after the path was copied out.
    unsafe { CoTaskMemFree(raw_path.cast()) };
    Some(path)
}

#[cfg(not(windows))]
pub(super) fn profile_dir() -> Option<PathBuf> {
    std::env::var("USERPROFILE")
        .ok()
        .map(PathBuf::from)
        .or_else(|| std::env::var("HOME").ok().map(PathBuf::from))
}

#[cfg(windows)]
pub(super) fn profile_dir() -> Option<PathBuf> {
    use windows_sys::Win32::UI::Shell::FOLDERID_Profile;
    known_folder(&FOLDERID_Profile)
}

pub(super) fn special_folder(name: &str) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::Shell::{
            FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Favorites,
            FOLDERID_Music, FOLDERID_Pictures, FOLDERID_Programs, FOLDERID_Videos,
        };
        let folder_id = match name {
            "Desktop" => &FOLDERID_Desktop,
            "Start Menu" => &FOLDERID_Programs,
            "Downloads" => &FOLDERID_Downloads,
            "Documents" => &FOLDERID_Documents,
            "Music" => &FOLDERID_Music,
            "Pictures" => &FOLDERID_Pictures,
            "Videos" => &FOLDERID_Videos,
            "Favorites" => &FOLDERID_Favorites,
            _ => return None,
        };
        known_folder(folder_id).or_else(|| profile_dir().map(|profile| profile.join(name)))
    }
    #[cfg(not(windows))]
    {
        profile_dir().map(|profile| profile.join(name))
    }
}

/// The word shown for a Places entry. The Recycle Bin is keyed by its on-disk
/// folder name, which is not a name people use.
pub fn place_label(name: &str) -> &str {
    if name == "$Recycle.Bin" {
        "Recycle Bin"
    } else {
        name
    }
}

/// Map a sidebar label to a real folder. None means a virtual list.
pub fn resolve_place(name: &str) -> Option<PathBuf> {
    if let Some(letter) = name
        .rsplit_once('(')
        .and_then(|(_, suffix)| suffix.strip_suffix(")"))
        .and_then(|suffix| suffix.strip_suffix(':'))
        .filter(|letter| letter.len() == 1)
        .and_then(|letter| letter.chars().next())
        .filter(char::is_ascii_alphabetic)
    {
        return Some(PathBuf::from(format!("{letter}:\\")));
    }
    match name {
        "Home" => profile_dir(),
        "Primary Disk (C:)" => Some(PathBuf::from("C:\\")),
        "SecondaryDisk (E:)" => Some(PathBuf::from("E:\\")),
        "Local Disk (F:)" => Some(PathBuf::from("F:\\")),
        s if s.starts_with("shared (") => {
            let server = s.strip_prefix("shared (")?.strip_suffix(')')?.trim();
            (!server.is_empty()).then(|| PathBuf::from(format!("\\\\{server}")))
        }
        "Desktop" | "Start Menu" | "Downloads" | "Documents" | "Music" | "Pictures" | "Videos"
        | "Favorites" => special_folder(name),
        "$Recycle.Bin" | "Recycle Bin" => Some(PathBuf::from(RECYCLE_BIN_PATH)),
        _ => None,
    }
}

#[cfg(test)]
pub(super) mod path_copy_tests {
    use super::smart_path_text;
    use std::path::{Path, PathBuf};

    #[test]
    fn smart_path_copy_quotes_only_paths_that_need_it_and_uses_directory_fallback() {
        let paths = vec![
            PathBuf::from(r"C:\plain\file.txt"),
            PathBuf::from(r"C:\My Files\report.txt"),
        ];
        assert_eq!(
            smart_path_text(&paths, None),
            "C:\\plain\\file.txt\n\"C:\\My Files\\report.txt\""
        );
        assert_eq!(
            smart_path_text(&[], Some(Path::new(r"D:\Work Area"))),
            "\"D:\\Work Area\""
        );
        assert_eq!(smart_path_text(&[], None), "");
    }

    #[cfg(windows)]
    #[test]
    fn windows_terminal_uses_the_app_alias_not_a_path_shadow() {
        let root = crate::test_support::TestPath::new(
            std::env::temp_dir().join(format!("drift-terminal-{}", std::process::id())),
        );
        let local_app_data = root.join("local-app-data");
        assert_eq!(
            super::windows_terminal_program(Some(&local_app_data)),
            None,
            "a missing alias must fall back instead of searching PATH for wt.exe"
        );

        let alias = local_app_data.join("Microsoft/WindowsApps/wt.exe");
        std::fs::create_dir_all(alias.parent().unwrap()).unwrap();
        std::fs::write(&alias, "").unwrap();
        assert_eq!(
            super::windows_terminal_program(Some(&local_app_data)),
            Some(alias)
        );
        assert_eq!(super::windows_terminal_program(None), None);
    }

    /// Before the fix, `show_properties` used the "properties" verb, which most file types
    /// do not register, so it returned an error and no dialog appeared.
    #[cfg(windows)]
    #[test]
    fn show_properties_opens_the_shell_dialog_for_a_file() {
        use windows_sys::Win32::Foundation::{HWND, LPARAM};
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            EnumWindows, GetWindowTextW, IsWindowVisible, PostMessageW, WM_CLOSE,
        };

        unsafe extern "system" fn close_properties_windows(hwnd: HWND, found: LPARAM) -> i32 {
            let mut buffer = [0u16; 512];
            // SAFETY: buffer is a live 512-element buffer, and its length is passed.
            let length = unsafe { GetWindowTextW(hwnd, buffer.as_mut_ptr(), buffer.len() as i32) };
            let title = String::from_utf16_lossy(&buffer[..length.max(0) as usize]);
            // SAFETY: hwnd came from EnumWindows, and the visibility check and close message take no pointers.
            if title.ends_with(" Properties") && unsafe { IsWindowVisible(hwnd) } != 0 {
                // SAFETY: as above; WM_CLOSE only asks the dialog to close.
                unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) };
                // SAFETY: found points to a counter owned by the test that is live for the enumeration.
                unsafe { *(found as *mut usize) += 1 };
            }
            1
        }

        let root = crate::test_support::TestPath::new(
            std::env::temp_dir().join(format!("drift-properties-{}", std::process::id())),
        );
        std::fs::create_dir_all(&root).unwrap();
        let file = root.join("properties sample.txt");
        std::fs::write(&file, "fixture").unwrap();

        super::show_properties(&file).expect("the shell opens a Properties dialog for a text file");
        let mut seen = 0usize;
        for _ in 0..50 {
            std::thread::sleep(std::time::Duration::from_millis(100));
            // SAFETY: the callback only reads the window title and writes the counter through the pointer passed here, which lives for the call.
            unsafe {
                EnumWindows(
                    Some(close_properties_windows),
                    &mut seen as *mut usize as isize,
                )
            };
            if seen > 0 {
                break;
            }
        }
        assert!(seen > 0, "no visible Properties window appeared");
    }
}

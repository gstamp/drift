//! Per-user Windows shell registrations owned by Drift.
//!
//! Every value is snapshotted before it is changed. Disabling a hook restores
//! a snapshot only while the current value still matches Drift's last write.

use crate::config::WindowsShellSettings;

#[derive(Clone, Copy, Debug)]
pub enum Hook {
    WinE,
    OpenFolders,
    ContextMenu,
    AddToPath,
}

/// Set by the verification instance so it never edits the user's shell or
/// Explorer integration. Read by `integration_skipped`.
static SKIP_INTEGRATION: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Turn off shell integration changes for this process. Only the debug-only
/// verification instance calls this.
#[cfg(debug_assertions)]
pub(crate) fn skip_integration() {
    SKIP_INTEGRATION.store(true, std::sync::atomic::Ordering::Relaxed);
}

fn integration_skipped() -> bool {
    SKIP_INTEGRATION.load(std::sync::atomic::Ordering::Relaxed)
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum RegistryValueSnapshot {
    Missing,
    Present { value_type: u32, bytes: Vec<u8> },
}

fn registry_value_is_still_owned(
    current: &RegistryValueSnapshot,
    installed: Option<&RegistryValueSnapshot>,
) -> bool {
    installed.is_some_and(|installed| installed == current)
}

/// Why Windows shell integration failed. The message is the text the UI shows, kept as written.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct ShellError {
    pub kind: ShellErrorKind,
    message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ShellErrorKind {
    /// The operation failed, or the platform or a helper reported an error.
    Failed,
}

impl ShellError {
    pub fn new(kind: ShellErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    pub fn failed(message: impl Into<String>) -> Self {
        Self::new(ShellErrorKind::Failed, message)
    }
}

impl From<String> for ShellError {
    fn from(message: String) -> Self {
        Self::failed(message)
    }
}

impl From<&str> for ShellError {
    fn from(message: &str) -> Self {
        Self::failed(message)
    }
}

pub fn apply_all(settings: &WindowsShellSettings) -> Result<(), ShellError> {
    if integration_skipped() {
        return Ok(());
    }
    let hooks = [
        (Hook::WinE, settings.win_e),
        (Hook::OpenFolders, settings.open_folders),
        (Hook::ContextMenu, settings.context_menu),
        (Hook::AddToPath, settings.add_to_path),
    ];
    let mut first_error = None;
    for (hook, enabled) in hooks {
        if let Err(error) = set_hook(hook, enabled) {
            first_error.get_or_insert(error);
        }
    }
    first_error.map_or(Ok(()), Err)
}

pub fn set_hook(hook: Hook, enabled: bool) -> Result<(), ShellError> {
    if integration_skipped() {
        return Err("Windows shell integration is disabled for this verification instance".into());
    }
    #[cfg(windows)]
    {
        windows_registry::set_hook(hook, enabled)
    }
    #[cfg(not(windows))]
    {
        let _ = (hook, enabled);
        Err("Windows shell integration is available on Windows only".into())
    }
}

pub fn run_win_e_listener() -> Result<(), ShellError> {
    #[cfg(windows)]
    {
        windows_registry::run_win_e_listener()
    }
    #[cfg(not(windows))]
    {
        Ok(())
    }
}

#[cfg(windows)]
mod windows_registry {
    use super::{registry_value_is_still_owned, Hook, RegistryValueSnapshot, ShellError};
    use std::ffi::OsStr;
    use std::path::Path;
    use std::sync::atomic::{AtomicBool, Ordering};
    use winreg::enums::RegType;
    use winreg::enums::{
        HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_BINARY, REG_DWORD, REG_DWORD_BIG_ENDIAN,
        REG_EXPAND_SZ, REG_FULL_RESOURCE_DESCRIPTOR, REG_LINK, REG_MULTI_SZ, REG_NONE, REG_QWORD,
        REG_RESOURCE_LIST, REG_RESOURCE_REQUIREMENTS_LIST, REG_SZ,
    };
    use winreg::{RegKey, RegValue};

    const BACKUP_ROOT: &str = "Software\\Drift\\ShellIntegration\\Backups";
    const LISTENER_STOP_EVENT: &str = "Local\\Drift.WinE.Stop";
    const LISTENER_MUTEX: &str = "Local\\Drift.WinE.Listener";
    static WIN_E_PRESSED: AtomicBool = AtomicBool::new(false);

    fn hook_key(hook: Hook) -> &'static str {
        match hook {
            Hook::WinE => "win-e",
            Hook::OpenFolders => "open-folders",
            Hook::ContextMenu => "context-menu",
            Hook::AddToPath => "path",
        }
    }

    fn root() -> RegKey {
        RegKey::predef(HKEY_CURRENT_USER)
    }

    fn string_value(text: &str, vtype: RegType) -> RegValue {
        let bytes = text
            .encode_utf16()
            .chain(std::iter::once(0))
            .flat_map(u16::to_le_bytes)
            .collect();
        RegValue { vtype, bytes }
    }

    fn reg_type(value: u32) -> Result<RegType, ShellError> {
        match value {
            0 => Ok(REG_NONE),
            1 => Ok(REG_SZ),
            2 => Ok(REG_EXPAND_SZ),
            3 => Ok(REG_BINARY),
            4 => Ok(REG_DWORD),
            5 => Ok(REG_DWORD_BIG_ENDIAN),
            6 => Ok(REG_LINK),
            7 => Ok(REG_MULTI_SZ),
            8 => Ok(REG_RESOURCE_LIST),
            9 => Ok(REG_FULL_RESOURCE_DESCRIPTOR),
            10 => Ok(REG_RESOURCE_REQUIREMENTS_LIST),
            11 => Ok(REG_QWORD),
            _ => Err(ShellError::failed(format!(
                "Unknown Windows registry value type: {value}"
            ))),
        }
    }

    fn value_text(value: &RegValue) -> String {
        let words: Vec<u16> = value
            .bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]))
            .take_while(|word| *word != 0)
            .collect();
        String::from_utf16_lossy(&words)
    }

    /// Compares PATH entries the way Windows reads them: case-insensitively,
    /// ignoring surrounding spaces and trailing separators, with `%VAR%`
    /// references expanded. `%LOCALAPPDATA%\Programs\Drift\` and
    /// `C:\Users\me\AppData\Local\Programs\Drift` are the same entry.
    fn same_path_entry(a: &str, b: &str) -> bool {
        normalize_path_entry(a).eq_ignore_ascii_case(&normalize_path_entry(b))
    }

    fn normalize_path_entry(entry: &str) -> String {
        expand_env_references(entry.trim())
            .trim()
            .trim_end_matches(['\\', '/'])
            .to_string()
    }

    fn expand_env_references(text: &str) -> String {
        let mut out = String::new();
        let mut rest = text;
        while let Some(start) = rest.find('%') {
            let after = &rest[start + 1..];
            let Some(end) = after.find('%') else {
                break;
            };
            let name = &after[..end];
            match std::env::var(name) {
                Ok(value) if !name.is_empty() => {
                    out.push_str(&rest[..start]);
                    out.push_str(&value);
                }
                _ => out.push_str(&rest[..start + end + 2]),
            }
            rest = &after[end + 1..];
        }
        out.push_str(rest);
        out
    }

    fn path_with_entry(current: &str, entry: &Path) -> Result<String, ShellError> {
        let mut entries = std::env::split_paths(OsStr::new(current)).collect::<Vec<_>>();
        let entry_text = entry.to_string_lossy();
        if !entries
            .iter()
            .any(|current| same_path_entry(&current.to_string_lossy(), &entry_text))
        {
            entries.push(entry.to_path_buf());
        }
        std::env::join_paths(entries)
            .map(|joined| joined.to_string_lossy().into_owned())
            .map_err(|error| ShellError::failed(error.to_string()))
    }

    fn path_without_entry(current: &str, entry: &Path) -> Result<String, ShellError> {
        let entry_text = entry.to_string_lossy();
        let entries = std::env::split_paths(OsStr::new(current))
            .filter(|current| !same_path_entry(&current.to_string_lossy(), &entry_text));
        std::env::join_paths(entries)
            .map(|joined| joined.to_string_lossy().into_owned())
            .map_err(|error| ShellError::failed(error.to_string()))
    }

    fn snapshot_value(value: Option<&RegValue>) -> RegistryValueSnapshot {
        match value {
            Some(value) => RegistryValueSnapshot::Present {
                value_type: value.vtype.clone() as u32,
                bytes: value.bytes.clone(),
            },
            None => RegistryValueSnapshot::Missing,
        }
    }

    fn snapshot_reg_value(snapshot: &RegistryValueSnapshot) -> Option<RegValue> {
        match snapshot {
            RegistryValueSnapshot::Missing => None,
            RegistryValueSnapshot::Present { value_type, bytes } => Some(RegValue {
                vtype: reg_type(*value_type).ok()?,
                bytes: bytes.clone(),
            }),
        }
    }

    fn read_backup_snapshot(
        backup: &RegKey,
        present_name: &str,
        type_name: &str,
        bytes_name: &str,
    ) -> Result<Option<RegistryValueSnapshot>, ShellError> {
        let present = match backup.get_value::<u32, _>(present_name) {
            Ok(present) => present,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(registry_error(error)),
        };
        if present == 0 {
            return Ok(Some(RegistryValueSnapshot::Missing));
        }
        let value_type: u32 = backup.get_value(type_name).map_err(registry_error)?;
        let encoded: String = backup.get_value(bytes_name).map_err(registry_error)?;
        let bytes = serde_json::from_str(&encoded)
            .map_err(|error| ShellError::failed(error.to_string()))?;
        Ok(Some(RegistryValueSnapshot::Present { value_type, bytes }))
    }

    fn save_backup_snapshot(
        backup: &RegKey,
        present_name: &str,
        type_name: &str,
        bytes_name: &str,
        snapshot: &RegistryValueSnapshot,
    ) -> Result<(), ShellError> {
        match snapshot {
            RegistryValueSnapshot::Missing => {
                backup
                    .set_value(present_name, &0u32)
                    .map_err(registry_error)?;
            }
            RegistryValueSnapshot::Present { value_type, bytes } => {
                let encoded = serde_json::to_string(bytes)
                    .map_err(|error| ShellError::failed(error.to_string()))?;
                backup
                    .set_value(type_name, value_type)
                    .map_err(registry_error)?;
                backup
                    .set_value(bytes_name, &encoded)
                    .map_err(registry_error)?;
                backup
                    .set_value(present_name, &1u32)
                    .map_err(registry_error)?;
            }
        }
        Ok(())
    }

    fn read_registry_snapshot(
        key_path: &str,
        name: &str,
    ) -> Result<RegistryValueSnapshot, ShellError> {
        let key = match root().open_subkey_with_flags(key_path, KEY_READ) {
            Ok(key) => key,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(RegistryValueSnapshot::Missing)
            }
            Err(error) => return Err(registry_error(error)),
        };
        match key.get_raw_value(name) {
            Ok(value) => Ok(snapshot_value(Some(&value))),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Ok(RegistryValueSnapshot::Missing)
            }
            Err(error) => Err(registry_error(error)),
        }
    }

    fn write_registry_snapshot(
        key_path: &str,
        name: &str,
        snapshot: &RegistryValueSnapshot,
    ) -> Result<(), ShellError> {
        match snapshot {
            RegistryValueSnapshot::Missing => {
                let key = match root().open_subkey_with_flags(key_path, KEY_WRITE) {
                    Ok(key) => key,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                    Err(error) => return Err(registry_error(error)),
                };
                match key.delete_value(name) {
                    Ok(()) => Ok(()),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
                    Err(error) => Err(registry_error(error)),
                }
            }
            RegistryValueSnapshot::Present { value_type, bytes } => {
                let (key, _) = root()
                    .create_subkey_with_flags(key_path, KEY_READ | KEY_WRITE)
                    .map_err(registry_error)?;
                key.set_raw_value(
                    name,
                    &RegValue {
                        vtype: reg_type(*value_type)?,
                        bytes: bytes.clone(),
                    },
                )
                .map_err(registry_error)
            }
        }
    }

    fn ensure_backup(
        hook: Hook,
        slot: &str,
        key_path: &str,
        name: &str,
    ) -> Result<bool, ShellError> {
        let backup_path = format!("{BACKUP_ROOT}\\{}\\{slot}", hook_key(hook));
        match root().open_subkey_with_flags(&backup_path, KEY_READ) {
            Ok(_) => return Ok(false),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(registry_error(error)),
        }
        let current = read_registry_snapshot(key_path, name)?;
        let (backup, _) = root()
            .create_subkey_with_flags(&backup_path, KEY_READ | KEY_WRITE)
            .map_err(registry_error)?;
        backup
            .set_value("TargetKey", &key_path)
            .map_err(registry_error)?;
        backup
            .set_value("ValueName", &name)
            .map_err(registry_error)?;
        save_backup_snapshot(&backup, "Present", "ValueType", "ValueBytes", &current)?;
        Ok(true)
    }

    fn set_owned(
        hook: Hook,
        slot: &str,
        key_path: &str,
        name: &str,
        value: Option<RegValue>,
    ) -> Result<(), ShellError> {
        set_owned_with_external_path_update(hook, slot, key_path, name, false, |_| Ok(value))
    }

    fn set_owned_with_external_path_update<F>(
        hook: Hook,
        slot: &str,
        key_path: &str,
        name: &str,
        adopt_external_update: bool,
        build_value: F,
    ) -> Result<(), ShellError>
    where
        F: FnOnce(&RegistryValueSnapshot) -> Result<Option<RegValue>, ShellError>,
    {
        let created_backup = ensure_backup(hook, slot, key_path, name)?;
        let backup_path = format!("{BACKUP_ROOT}\\{}\\{slot}", hook_key(hook));
        let backup = root()
            .open_subkey_with_flags(&backup_path, KEY_READ | KEY_WRITE)
            .map_err(registry_error)?;
        let current = read_registry_snapshot(key_path, name)?;
        if created_backup {
            let original = read_backup_snapshot(&backup, "Present", "ValueType", "ValueBytes")?
                .ok_or_else(|| "Shell integration backup is incomplete".to_string())?;
            if current != original {
                if adopt_external_update {
                    save_backup_snapshot(&backup, "Present", "ValueType", "ValueBytes", &current)?;
                } else {
                    return Err(ShellError::failed(format!(
                        "Windows shell value {key_path}\\{name} changed while Drift prepared its backup; it was left unchanged"
                    )));
                }
            }
        } else {
            let installed = read_backup_snapshot(
                &backup,
                "InstalledPresent",
                "InstalledType",
                "InstalledBytes",
            )?;
            if !registry_value_is_still_owned(&current, installed.as_ref()) {
                if adopt_external_update {
                    save_backup_snapshot(&backup, "Present", "ValueType", "ValueBytes", &current)?;
                } else {
                    let original =
                        read_backup_snapshot(&backup, "Present", "ValueType", "ValueBytes")?
                            .ok_or_else(|| "Shell integration backup is incomplete".to_string())?;
                    if installed.is_some() || current != original {
                        return Err(ShellError::failed(format!(
                            "Windows shell value {key_path}\\{name} changed outside Drift; it was left unchanged"
                        )));
                    }
                }
            }
        }

        let value = build_value(&current)?;
        match value.as_ref() {
            Some(value) => {
                let (key, _) = root()
                    .create_subkey_with_flags(key_path, KEY_READ | KEY_WRITE)
                    .map_err(registry_error)?;
                key.set_raw_value(name, value).map_err(registry_error)?;
            }
            None => {
                let key = match root().open_subkey_with_flags(key_path, KEY_WRITE) {
                    Ok(key) => key,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                        save_backup_snapshot(
                            &backup,
                            "InstalledPresent",
                            "InstalledType",
                            "InstalledBytes",
                            &RegistryValueSnapshot::Missing,
                        )?;
                        return Ok(());
                    }
                    Err(error) => return Err(registry_error(error)),
                };
                match key.delete_value(name) {
                    Ok(()) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => return Err(registry_error(error)),
                }
            }
        }
        save_backup_snapshot(
            &backup,
            "InstalledPresent",
            "InstalledType",
            "InstalledBytes",
            &snapshot_value(value.as_ref()),
        )
    }

    fn restore(hook: Hook) -> Result<(), ShellError> {
        let backup_path = format!("{BACKUP_ROOT}\\{}", hook_key(hook));
        let backup_root = match root().open_subkey_with_flags(&backup_path, KEY_READ | KEY_WRITE) {
            Ok(key) => key,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(registry_error(error)),
        };
        let slots = backup_root
            .enum_keys()
            .collect::<Result<Vec<_>, _>>()
            .map_err(registry_error)?;
        for slot in slots {
            let backup = backup_root
                .open_subkey_with_flags(&slot, KEY_READ)
                .map_err(registry_error)?;
            let key_path: String = backup.get_value("TargetKey").map_err(registry_error)?;
            let name: String = backup.get_value("ValueName").map_err(registry_error)?;
            let current = read_registry_snapshot(&key_path, &name)?;
            let installed = read_backup_snapshot(
                &backup,
                "InstalledPresent",
                "InstalledType",
                "InstalledBytes",
            )?;
            if registry_value_is_still_owned(&current, installed.as_ref()) {
                let original = read_backup_snapshot(&backup, "Present", "ValueType", "ValueBytes")?
                    .ok_or_else(|| "Shell integration backup is incomplete".to_string())?;
                write_registry_snapshot(&key_path, &name, &original)?;
            } else if matches!(hook, Hook::AddToPath) && slot == "path" {
                let original = read_backup_snapshot(&backup, "Present", "ValueType", "ValueBytes")?
                    .ok_or_else(|| "Shell integration backup is incomplete".to_string())?;
                let current_value = snapshot_reg_value(&current);
                let original_value = snapshot_reg_value(&original);
                let current_text = current_value.as_ref().map(value_text);
                let original_text = original_value.as_ref().map(value_text).unwrap_or_default();
                if let Some(exe_dir) = exe_path()?.parent() {
                    let dir_text = exe_dir.to_string_lossy();
                    let was_present_before = std::env::split_paths(OsStr::new(&original_text))
                        .any(|item| item.to_string_lossy().eq_ignore_ascii_case(&dir_text));
                    let was_installed = installed
                        .as_ref()
                        .and_then(snapshot_reg_value)
                        .is_some_and(|value| {
                            std::env::split_paths(OsStr::new(&value_text(&value)))
                                .any(|item| item.to_string_lossy().eq_ignore_ascii_case(&dir_text))
                        });
                    if !was_present_before && was_installed {
                        let Some(current_text) = current_text.as_deref() else {
                            continue;
                        };
                        let updated = path_without_entry(current_text, exe_dir)?;
                        if updated == current_text {
                            continue;
                        }
                        let value_type = current_value
                            .as_ref()
                            .map_or(REG_EXPAND_SZ, |value| value.vtype.clone());
                        write_registry_snapshot(
                            &key_path,
                            &name,
                            &snapshot_value(Some(&string_value(&updated, value_type))),
                        )?;
                    }
                }
            }
        }
        drop(backup_root);
        root()
            .delete_subkey_all(&backup_path)
            .map_err(registry_error)?;
        if matches!(hook, Hook::WinE) {
            remove_empty_key(
                "Software\\Classes\\CLSID\\{52205fd8-5dfb-447d-801a-d0b52f2e83e1}\\shell\\opennewwindow\\command",
            );
        } else if matches!(hook, Hook::OpenFolders) {
            remove_empty_key("Software\\Classes\\Folder\\shell\\open\\command");
        } else if matches!(hook, Hook::ContextMenu) {
            remove_empty_key("Software\\Classes\\Directory\\shell\\Drift.Open\\command");
            remove_empty_key("Software\\Classes\\Directory\\shell\\Drift.Open");
            remove_empty_key(
                "Software\\Classes\\Directory\\Background\\shell\\Drift.Open\\command",
            );
            remove_empty_key("Software\\Classes\\Directory\\Background\\shell\\Drift.Open");
            remove_empty_key("Software\\Classes\\Drive\\shell\\Drift.Open\\command");
            remove_empty_key("Software\\Classes\\Drive\\shell\\Drift.Open");
        }
        notify_shell();
        Ok(())
    }

    fn remove_empty_key(path: &str) {
        let Ok(key) = root().open_subkey_with_flags(path, KEY_READ) else {
            return;
        };
        let empty = key.enum_values().next().is_none() && key.enum_keys().next().is_none();
        drop(key);
        if empty {
            if let Some((parent, leaf)) = path.rsplit_once('\\') {
                if let Ok(parent) = root().open_subkey_with_flags(parent, KEY_WRITE) {
                    let _ = parent.delete_subkey(leaf);
                }
            }
        }
    }

    fn set_command(
        hook: Hook,
        slot: &str,
        key_path: &str,
        command: &str,
    ) -> Result<(), ShellError> {
        set_owned(
            hook,
            slot,
            key_path,
            "",
            Some(string_value(command, REG_SZ)),
        )
    }

    fn exe_path() -> Result<std::path::PathBuf, ShellError> {
        std::env::current_exe().map_err(registry_error)
    }

    fn quote_exe(exe: &Path) -> String {
        format!("\"{}\"", exe.display())
    }

    pub(super) fn set_hook(hook: Hook, enabled: bool) -> Result<(), ShellError> {
        if !enabled {
            if matches!(hook, Hook::WinE) {
                stop_win_e_listener();
            }
            return restore(hook);
        }
        let exe = exe_path()?;
        match hook {
            Hook::WinE => {
                let key = "Software\\Classes\\CLSID\\{52205fd8-5dfb-447d-801a-d0b52f2e83e1}\\shell\\opennewwindow\\command";
                set_command(
                    hook,
                    "command",
                    key,
                    &format!("{} --new-window --shell-open", quote_exe(&exe)),
                )?;
                set_owned(
                    hook,
                    "delegate",
                    key,
                    "DelegateExecute",
                    Some(string_value("", REG_SZ)),
                )?;
                set_owned(
                    hook,
                    "run",
                    "Software\\Microsoft\\Windows\\CurrentVersion\\Run",
                    "DriftWinE",
                    Some(string_value(
                        &format!("{} --win-e-listener", quote_exe(&exe)),
                        REG_SZ,
                    )),
                )?;
            }
            Hook::OpenFolders => {
                let key = "Software\\Classes\\Folder\\shell\\open\\command";
                set_command(
                    hook,
                    "command",
                    key,
                    &format!("{} --new-tab --shell-open \"%1\"", quote_exe(&exe)),
                )?;
                set_owned(hook, "delegate", key, "DelegateExecute", None)?;
            }
            Hook::ContextMenu => {
                let entries = [
                    ("Directory", "%1"),
                    ("Directory\\Background", "%V"),
                    ("Drive", "%1"),
                ];
                for (index, (class, target)) in entries.into_iter().enumerate() {
                    let verb = format!("Software\\Classes\\{class}\\shell\\Drift.Open");
                    let command_key = format!("{verb}\\command");
                    set_owned(
                        hook,
                        &format!("{index}-label"),
                        &verb,
                        "MUIVerb",
                        Some(string_value("Open in Drift", REG_SZ)),
                    )?;
                    set_owned(
                        hook,
                        &format!("{index}-icon"),
                        &verb,
                        "Icon",
                        Some(string_value(&exe.to_string_lossy(), REG_SZ)),
                    )?;
                    set_command(
                        hook,
                        &format!("{index}-command"),
                        &command_key,
                        &format!("{} --new-tab --shell-open \"{target}\"", quote_exe(&exe)),
                    )?;
                }
            }
            Hook::AddToPath => {
                let exe_dir = exe
                    .parent()
                    .ok_or_else(|| "Drift executable has no parent folder".to_string())?;
                let key_path = "Environment";
                let slot = "path";
                ensure_backup(hook, slot, key_path, "Path")?;
                let original = load_backup(hook, slot)?;
                let fallback_type = original
                    .as_ref()
                    .map_or(REG_EXPAND_SZ, |value| value.vtype.clone());
                set_owned_with_external_path_update(
                    hook,
                    slot,
                    key_path,
                    "Path",
                    true,
                    |current| {
                        let current_value = match current {
                            RegistryValueSnapshot::Missing => None,
                            RegistryValueSnapshot::Present { value_type, bytes } => {
                                Some(RegValue {
                                    vtype: reg_type(*value_type)?,
                                    bytes: bytes.clone(),
                                })
                            }
                        };
                        let current_text =
                            current_value.as_ref().map(value_text).unwrap_or_default();
                        let text = path_with_entry(&current_text, exe_dir)?;
                        let value_type = current_value
                            .as_ref()
                            .map_or(fallback_type, |value| value.vtype.clone());
                        Ok(Some(string_value(&text, value_type)))
                    },
                )?;
                notify_shell();
            }
        }
        if matches!(hook, Hook::WinE) {
            if let Err(error) = start_win_e_listener(&exe) {
                stop_win_e_listener();
                let _ = restore(hook);
                return Err(error);
            }
        }
        notify_shell();
        Ok(())
    }

    pub(super) fn run_win_e_listener() -> Result<(), ShellError> {
        use windows_sys::Win32::Foundation::{
            CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, WAIT_OBJECT_0,
        };
        use windows_sys::Win32::System::Threading::{CreateEventW, CreateMutexW};
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            DispatchMessageW, MsgWaitForMultipleObjects, PeekMessageW, SetWindowsHookExW,
            TranslateMessage, UnhookWindowsHookEx, MSG, PM_REMOVE, QS_ALLINPUT, WH_KEYBOARD_LL,
        };

        let event_name: Vec<u16> = LISTENER_STOP_EVENT.encode_utf16().chain(Some(0)).collect();
        let mutex_name: Vec<u16> = LISTENER_MUTEX.encode_utf16().chain(Some(0)).collect();
        // SAFETY: event_name is NUL-terminated and lives for the call. A null result is checked below before the handle is used.
        let stop_event = unsafe { CreateEventW(std::ptr::null(), 1, 0, event_name.as_ptr()) };
        if stop_event.is_null() {
            return Err("Could not create the Win+E listener stop event".into());
        }
        // SAFETY: mutex_name is NUL-terminated and lives for the call. A null result is checked below, and the stop event above is then closed on that failure path.
        let mutex = unsafe { CreateMutexW(std::ptr::null(), 0, mutex_name.as_ptr()) };
        if mutex.is_null() {
            // SAFETY: stop_event is the handle CreateEventW returned above. It is closed once on this failure path, because the mutex could not be created.
            unsafe { CloseHandle(stop_event) };
            return Err("Could not create the Win+E listener mutex".into());
        }
        // SAFETY: GetLastError is read straight after CreateMutexW on this thread, which reports whether the listener was already running.
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            // SAFETY: mutex and stop_event are the handles created above. The listener already runs elsewhere, so both copies are closed once here.
            unsafe {
                CloseHandle(mutex);
                CloseHandle(stop_event);
            }
            return Ok(());
        }
        // SAFETY: win_e_keyboard_hook is an unsafe extern system function with the hook signature. A null module asks for the current process, and the hook is unhooked below.
        let hook = unsafe {
            SetWindowsHookExW(
                WH_KEYBOARD_LL,
                Some(win_e_keyboard_hook),
                std::ptr::null_mut(),
                0,
            )
        };
        if hook.is_null() {
            // SAFETY: hook is the handle SetWindowsHookExW returned. It is checked for null before use, and the mutex and stop event are closed once on this failure path.
            unsafe {
                CloseHandle(mutex);
                CloseHandle(stop_event);
            }
            return Err("Windows refused the Win+E keyboard hook".into());
        }
        loop {
            let result =
                // SAFETY: stop_event is a live event handle. The array is one handle, and the timeout is infinite, so the call only returns when an object signals.
                unsafe { MsgWaitForMultipleObjects(1, &stop_event, 0, u32::MAX, QS_ALLINPUT) };
            if result == WAIT_OBJECT_0 {
                break;
            }
            if result != WAIT_OBJECT_0 + 1 {
                break;
            }
            let mut message = MSG::default();
            // SAFETY: message is a live MSG out-parameter. PeekMessageW writes only into it.
            while unsafe { PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, PM_REMOVE) } != 0
            {
                // SAFETY: message was filled by PeekMessageW above, and the translate and dispatch calls only read it.
                unsafe {
                    TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
        }
        // SAFETY: hook is the handle from SetWindowsHookExW and is unhooked once here. mutex is the handle from CreateMutexW and is closed once here.
        unsafe {
            UnhookWindowsHookEx(hook);
            CloseHandle(mutex);
            CloseHandle(stop_event);
        }
        Ok(())
    }

    unsafe extern "system" fn win_e_keyboard_hook(code: i32, message: usize, data: isize) -> isize {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
            GetAsyncKeyState, VK_E, VK_LWIN, VK_RWIN,
        };
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            KBDLLHOOKSTRUCT, LLKHF_INJECTED, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
        };
        if code >= 0 && data != 0 {
            // SAFETY: data is the lParam the low-level keyboard hook receives. For WH_KEYBOARD_LL, it points to a KBDLLHOOKSTRUCT that is valid for the duration of this callback.
            let key = unsafe { &*(data as *const KBDLLHOOKSTRUCT) };
            if (message as u32 == WM_KEYUP || message as u32 == WM_SYSKEYUP)
                && key.vkCode == VK_E as u32
            {
                WIN_E_PRESSED.store(false, Ordering::Relaxed);
            } else if (message as u32 == WM_KEYDOWN || message as u32 == WM_SYSKEYDOWN)
                && key.vkCode == VK_E as u32
                && key.flags & LLKHF_INJECTED == 0
                // SAFETY: GetAsyncKeyState takes a virtual key code and reads the current key state, with no pointers.
                && (unsafe { GetAsyncKeyState(VK_LWIN as i32) } < 0
                    // SAFETY: GetAsyncKeyState takes a virtual key code and reads the current key state, with no pointers.
                    || unsafe { GetAsyncKeyState(VK_RWIN as i32) } < 0)
                && !WIN_E_PRESSED.swap(true, Ordering::Relaxed)
            {
                std::thread::spawn(|| {
                    use std::os::windows::process::CommandExt;
                    let Ok(exe) = std::env::current_exe() else {
                        return;
                    };
                    let _ = std::process::Command::new(exe)
                        .args(["--new-window", "--shell-open"])
                        .creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW)
                        .spawn();
                });
                return 1;
            }
        }
        // SAFETY: CallNextHookEx passes the hook arguments through unchanged. A null hook handle is accepted by this call.
        unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::CallNextHookEx(
                std::ptr::null_mut(),
                code,
                message,
                data,
            )
        }
    }

    fn start_win_e_listener(exe: &Path) -> Result<(), ShellError> {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{CreateEventW, ResetEvent, CREATE_NO_WINDOW};
        let event_name: Vec<u16> = LISTENER_STOP_EVENT.encode_utf16().chain(Some(0)).collect();
        // SAFETY: event_name is NUL-terminated and lives for the call. A null result is checked below before use.
        let event = unsafe { CreateEventW(std::ptr::null(), 1, 0, event_name.as_ptr()) };
        if event.is_null() {
            return Err("Could not prepare the Win+E listener stop event".into());
        }
        // SAFETY: event is the handle from CreateEventW checked above. It is reset and closed once here.
        unsafe {
            ResetEvent(event);
            CloseHandle(event);
        }
        std::process::Command::new(exe)
            .arg("--win-e-listener")
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map(|_| ())
            .map_err(registry_error)
    }

    fn stop_win_e_listener() {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{OpenEventW, SetEvent, EVENT_MODIFY_STATE};
        let event_name: Vec<u16> = LISTENER_STOP_EVENT.encode_utf16().chain(Some(0)).collect();
        // SAFETY: event_name is NUL-terminated and lives for the call. A null result is checked below before use.
        let event = unsafe { OpenEventW(EVENT_MODIFY_STATE, 0, event_name.as_ptr()) };
        if !event.is_null() {
            // SAFETY: event is the handle from OpenEventW checked above. It is signalled and closed once here.
            unsafe {
                SetEvent(event);
                CloseHandle(event);
            }
        }
    }

    fn load_backup(hook: Hook, slot: &str) -> Result<Option<RegValue>, ShellError> {
        let path = format!("{BACKUP_ROOT}\\{}\\{slot}", hook_key(hook));
        let backup = root()
            .open_subkey_with_flags(&path, KEY_READ)
            .map_err(registry_error)?;
        let present: u32 = backup.get_value("Present").map_err(registry_error)?;
        if present == 0 {
            return Ok(None);
        }
        let vtype: u32 = backup.get_value("ValueType").map_err(registry_error)?;
        let encoded: String = backup.get_value("ValueBytes").map_err(registry_error)?;
        let bytes =
            serde_json::from_str(&encoded).map_err(|e| ShellError::failed(e.to_string()))?;
        Ok(Some(RegValue {
            vtype: reg_type(vtype)?,
            bytes,
        }))
    }

    fn registry_error(error: impl std::fmt::Display) -> ShellError {
        ShellError::failed(format!("Windows shell integration failed: {error}"))
    }

    fn notify_shell() {
        use windows_sys::Win32::UI::Shell::{SHChangeNotify, SHCNE_ASSOCCHANGED, SHCNF_IDLIST};
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            SendMessageTimeoutW, HWND_BROADCAST, SMTO_ABORTIFHUNG,
        };
        let environment: Vec<u16> = "Environment".encode_utf16().chain(Some(0)).collect();
        let mut result = 0usize;
        // SAFETY: environment is a NUL-terminated buffer that lives for the call, and its address is passed as the lParam. The timeout bounds the broadcast.
        unsafe {
            SendMessageTimeoutW(
                HWND_BROADCAST,
                0x001A,
                0,
                environment.as_ptr() as isize,
                SMTO_ABORTIFHUNG,
                1000,
                &mut result,
            );
            SHChangeNotify(
                SHCNE_ASSOCCHANGED as i32,
                SHCNF_IDLIST,
                std::ptr::null(),
                std::ptr::null(),
            );
        }
    }

    #[cfg(test)]
    mod path_merge_tests {
        use super::{path_with_entry, path_without_entry};
        use std::path::{Path, PathBuf};

        fn entries(updated: &str) -> Vec<PathBuf> {
            std::env::split_paths(std::ffi::OsStr::new(updated)).collect()
        }

        #[test]
        fn path_additions_keep_external_entries_and_never_duplicate_drift() {
            let updated = path_with_entry(r"C:\Tools;C:\Vendor", Path::new(r"C:\Drift")).unwrap();
            assert_eq!(
                entries(&updated),
                vec![
                    PathBuf::from(r"C:\Tools"),
                    PathBuf::from(r"C:\Vendor"),
                    PathBuf::from(r"C:\Drift"),
                ]
            );

            let updated = path_with_entry(r"C:\Tools;C:\DrIfT", Path::new(r"C:\Drift")).unwrap();
            let got = entries(&updated);
            assert_eq!(got.len(), 2);
            assert_eq!(got[1], PathBuf::from(r"C:\DrIfT"));

            let updated = path_with_entry(r"C:\Tools; C:\Drift\ ", Path::new(r"C:\Drift")).unwrap();
            assert_eq!(entries(&updated).len(), 2);

            let profile = std::env::var("USERPROFILE").expect("USERPROFILE is set on Windows");
            let current = r"C:\Tools;%USERPROFILE%\Drift-test";
            let entry = PathBuf::from(format!(r"{profile}\Drift-test"));
            let updated = path_with_entry(current, &entry).unwrap();
            assert_eq!(
                entries(&updated).len(),
                2,
                "Drift folder was added twice: {updated}"
            );
        }

        #[test]
        fn path_removal_keeps_external_edits_and_removes_only_drift() {
            let profile = std::env::var("USERPROFILE").expect("USERPROFILE is set on Windows");
            let entry = PathBuf::from(format!(r"{profile}\Drift-test"));
            let updated =
                path_without_entry(r"C:\Tools;%USERPROFILE%\Drift-test\", &entry).unwrap();
            assert_eq!(updated, r"C:\Tools");

            let updated = path_without_entry(
                r"C:\Tools;C:\Vendor;C:\dRiFt;C:\NewTool",
                Path::new(r"C:\Drift"),
            )
            .unwrap();
            assert_eq!(
                entries(&updated),
                vec![
                    PathBuf::from(r"C:\Tools"),
                    PathBuf::from(r"C:\Vendor"),
                    PathBuf::from(r"C:\NewTool"),
                ]
            );
        }
    }
}

#[cfg(test)]
mod ownership_tests {
    use super::{registry_value_is_still_owned, RegistryValueSnapshot};

    #[test]
    fn registry_restore_requires_exact_installed_value_and_known_ownership() {
        let installed = RegistryValueSnapshot::Present {
            value_type: 1,
            bytes: vec![b'D', 0, b'r', 0],
        };
        assert!(registry_value_is_still_owned(&installed, Some(&installed)));

        let changed_bytes = RegistryValueSnapshot::Present {
            value_type: 1,
            bytes: vec![b'O', 0, b't', 0],
        };
        assert!(!registry_value_is_still_owned(
            &changed_bytes,
            Some(&installed)
        ));
        let changed_type = RegistryValueSnapshot::Present {
            value_type: 2,
            bytes: vec![b'D', 0, b'r', 0],
        };
        assert!(!registry_value_is_still_owned(
            &changed_type,
            Some(&installed)
        ));
        assert!(!registry_value_is_still_owned(
            &RegistryValueSnapshot::Missing,
            Some(&installed)
        ));
        assert!(registry_value_is_still_owned(
            &RegistryValueSnapshot::Missing,
            Some(&RegistryValueSnapshot::Missing)
        ));

        // Old backups have no installed-value snapshot, so their ownership is
        // unknown and their current value must be preserved.
        assert!(!registry_value_is_still_owned(&installed, None));
        assert!(!registry_value_is_still_owned(
            &RegistryValueSnapshot::Missing,
            None
        ));
    }
}

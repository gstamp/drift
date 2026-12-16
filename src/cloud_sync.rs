//! Read-only metadata for Windows cloud-file providers.
//!
//! File availability is derived from Cloud Files metadata already present in
//! directory enumeration records. Sync roots are enumerated separately on a
//! worker thread; neither operation reads file contents or contacts a provider.

use std::path::{Path, PathBuf};

// Keep the Windows bit values available to the platform-independent mapper
// and its tests without making the Windows API crate a cross-platform dependency.
const CF_PLACEHOLDER_STATE_INVALID: u32 = u32::MAX;
const CF_PLACEHOLDER_STATE_PLACEHOLDER: u32 = 0x0000_0001;
const CF_PLACEHOLDER_STATE_IN_SYNC: u32 = 0x0000_0008;
pub use crate::model::{CloudAvailability, CloudFileStatus, CloudSyncState};

const CF_PLACEHOLDER_STATE_PARTIAL: u32 = 0x0000_0010;
const CF_PLACEHOLDER_STATE_PARTIALLY_ON_DISK: u32 = 0x0000_0020;
const FILE_ATTRIBUTE_PINNED: u32 = 0x0008_0000;
const FILE_ATTRIBUTE_UNPINNED: u32 = 0x0010_0000;
const FILE_ATTRIBUTE_OFFLINE: u32 = 0x0000_1000;
const FILE_ATTRIBUTE_RECALL_ON_OPEN: u32 = 0x0004_0000;
const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;

/// Opt the process into seeing Cloud Files reparse-point metadata.
///
/// Windows hides these reparse points from ordinary applications for
/// compatibility. Drift handles reparse points explicitly, so exposing them
/// lets the directory reader identify provider placeholders and their state.
#[cfg(windows)]
pub fn expose_placeholder_metadata() -> bool {
    use std::sync::OnceLock;
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};

    type SetModeFunction = unsafe extern "system" fn(i8) -> i8;
    static ENABLED: OnceLock<bool> = OnceLock::new();

    // SAFETY: GetModuleHandleW takes a NUL-terminated name that lives for the call. ntdll is always loaded, and the module handle is not freed.
    *ENABLED.get_or_init(|| unsafe {
        let module_name: Vec<u16> = "ntdll.dll".encode_utf16().chain(Some(0)).collect();
        let module = GetModuleHandleW(module_name.as_ptr());
        if module.is_null() {
            return false;
        }
        let function_name = b"RtlSetProcessPlaceholderCompatibilityMode\0";
        let Some(set_mode) = GetProcAddress(module, function_name.as_ptr()) else {
            return false;
        };
        let set_mode =
            std::mem::transmute::<unsafe extern "system" fn() -> isize, SetModeFunction>(set_mode);
        // PHCM_EXPOSE_PLACEHOLDERS. Negative returns are documented errors;
        // nonnegative returns report the previous compatibility mode.
        set_mode(2) >= 0
    })
}

#[cfg(not(windows))]
pub fn expose_placeholder_metadata() -> bool {
    false
}

impl CloudFileStatus {
    pub const fn unknown() -> Self {
        Self {
            availability: CloudAvailability::Unknown,
            sync: CloudSyncState::Unknown,
            pinned: false,
        }
    }

    pub const fn is_cloud_file(self) -> bool {
        !matches!(self.availability, CloudAvailability::NotCloudFile)
    }

    pub fn description(self) -> Option<String> {
        use CloudAvailability as Availability;
        use CloudSyncState as Sync;

        let availability = match self.availability {
            Availability::NotCloudFile => return None,
            Availability::OnlineOnly => "available online only",
            Availability::PartiallyAvailable => "partially available",
            Availability::AvailableLocally => "available on this device",
            Availability::Unknown => "availability unknown",
        };
        let sync = match self.sync {
            Sync::NotApplicable | Sync::Unknown => "sync state unknown",
            Sync::InSync => "in sync",
            Sync::NotInSync => "not marked in sync",
        };
        let pinned = if self.pinned {
            "Pinned for offline use; "
        } else {
            ""
        };
        Some(format!("{pinned}{availability}; {sync}"))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CloudStorageRoot {
    pub path: PathBuf,
    pub label: String,
    pub provider: CloudProvider,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CloudProvider {
    OneDrive,
    Dropbox,
    GoogleDrive,
    PhoneLink,
    Other(String),
}

impl CloudProvider {
    pub fn from_sync_root_id(id: &str) -> Self {
        let lower = id.to_ascii_lowercase();
        if lower.contains("onedrive") {
            Self::OneDrive
        } else if lower.contains("dropbox") {
            Self::Dropbox
        } else if lower.contains("googledrive") || lower.contains("drivefs") {
            Self::GoogleDrive
        } else if lower.contains("crossdevice") {
            Self::PhoneLink
        } else {
            let name = id
                .split(['!', '|'])
                .next()
                .filter(|name| !name.is_empty())
                .unwrap_or("Cloud storage");
            Self::Other(name.to_string())
        }
    }

    pub fn display_name(&self) -> &str {
        match self {
            Self::OneDrive => "OneDrive",
            Self::Dropbox => "Dropbox",
            Self::GoogleDrive => "Google Drive",
            Self::PhoneLink => "Phone Link",
            Self::Other(name) => name,
        }
    }
}

/// Roots reported by the Windows Storage Provider API. Call from a background
/// thread because this is a WinRT activation and must not run during rendering.
#[cfg(windows)]
#[cfg_attr(test, allow(dead_code))]
pub fn discover_sync_roots() -> Vec<CloudStorageRoot> {
    use windows::core::Interface;
    use windows::Storage::IStorageItem;
    use windows::Storage::Provider::StorageProviderSyncRootManager;
    use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};

    // SAFETY: RoInitialize takes no pointers. The guard below is created only when this succeeds, so its RoUninitialize balances this call.
    if unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.is_err() {
        return Vec::new();
    }
    let _uninitialize = WinRtUninitialize;

    let Ok(roots) = StorageProviderSyncRootManager::GetCurrentSyncRoots() else {
        return Vec::new();
    };
    let Ok(count) = roots.Size() else {
        return Vec::new();
    };

    let mut discovered = Vec::with_capacity(count as usize);
    for index in 0..count {
        let Ok(root) = roots.GetAt(index) else {
            continue;
        };
        let Ok(folder) = root.Path() else {
            continue;
        };
        let Ok(storage_item) = folder.cast::<IStorageItem>() else {
            continue;
        };
        let Ok(path) = storage_item.Path() else {
            continue;
        };
        let path = PathBuf::from(path.to_string());
        if !path.is_absolute() {
            continue;
        }
        let id = root.Id().map(|id| id.to_string()).unwrap_or_default();
        let provider = CloudProvider::from_sync_root_id(&id);
        let label = root_label(&path, &provider);
        discovered.push(CloudStorageRoot {
            path,
            label,
            provider,
        });
    }

    discovered.sort_by(|left, right| {
        left.provider
            .display_name()
            .cmp(right.provider.display_name())
            .then_with(|| left.label.cmp(&right.label))
            .then_with(|| left.path.cmp(&right.path))
    });
    discovered.dedup_by(|left, right| path_equal(&left.path, &right.path));
    discovered
}

#[cfg(not(windows))]
#[cfg_attr(test, allow(dead_code))]
pub fn discover_sync_roots() -> Vec<CloudStorageRoot> {
    Vec::new()
}

#[cfg(windows)]
#[cfg_attr(test, allow(dead_code))]
struct WinRtUninitialize;

#[cfg(windows)]
impl Drop for WinRtUninitialize {
    fn drop(&mut self) {
        // SAFETY: RoUninitialize balances the RoInitialize call that created this guard.
        unsafe { windows::Win32::System::WinRT::RoUninitialize() };
    }
}

#[cfg(windows)]
#[cfg_attr(test, allow(dead_code))]
fn root_label(path: &Path, provider: &CloudProvider) -> String {
    let folder = path
        .file_name()
        .filter(|name| !name.is_empty())
        .map(|name| name.to_string_lossy().into_owned());
    match (provider, folder) {
        (CloudProvider::OneDrive, Some(folder))
            if folder.to_ascii_lowercase().contains("onedrive") =>
        {
            folder
        }
        (CloudProvider::Dropbox, Some(folder))
            if folder.to_ascii_lowercase().contains("dropbox") =>
        {
            folder
        }
        (CloudProvider::GoogleDrive, Some(folder))
            if folder.to_ascii_lowercase().contains("google") =>
        {
            folder
        }
        (
            CloudProvider::OneDrive | CloudProvider::Dropbox | CloudProvider::GoogleDrive,
            Some(folder),
        ) => {
            format!("{} — {folder}", provider.display_name())
        }
        (CloudProvider::PhoneLink | CloudProvider::Other(_), Some(folder)) => folder,
        (_, None) => provider.display_name().to_string(),
    }
}

/// Whether `path` is equal to or below `root`, using Windows path comparison
/// rules even when this helper is exercised by a non-Windows test build.
pub fn path_is_within(path: &Path, root: &Path) -> bool {
    let fold = |path: &Path| {
        path.to_string_lossy()
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_lowercase()
    };
    let path = fold(path);
    let root = fold(root);
    path == root
        || path
            .strip_prefix(&root)
            .is_some_and(|rest| rest.starts_with('\\'))
}

pub fn path_equal(left: &Path, right: &Path) -> bool {
    left.to_string_lossy()
        .replace('/', "\\")
        .eq_ignore_ascii_case(&right.to_string_lossy().replace('/', "\\"))
}

/// Interpret the platform state bits without assigning provider-specific
/// meanings to undocumented values.
fn from_cf_state(attributes: u32, state: u32) -> CloudFileStatus {
    if state == CF_PLACEHOLDER_STATE_INVALID {
        // CfGetPlaceholderStateFromAttributeTag returns INVALID for ordinary
        // files. A containing registered sync root can still identify a
        // provider-managed item later and upgrade this to Unknown.
        return CloudFileStatus::default();
    }
    if state & CF_PLACEHOLDER_STATE_PLACEHOLDER == 0 {
        return CloudFileStatus::default();
    }

    let availability =
        if state & (CF_PLACEHOLDER_STATE_PARTIAL | CF_PLACEHOLDER_STATE_PARTIALLY_ON_DISK) != 0 {
            CloudAvailability::PartiallyAvailable
        } else if attributes
            & (FILE_ATTRIBUTE_OFFLINE
                | FILE_ATTRIBUTE_RECALL_ON_OPEN
                | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS
                | FILE_ATTRIBUTE_UNPINNED)
            != 0
        {
            CloudAvailability::OnlineOnly
        } else {
            // Cloud Files marks content that is fully hydrated and ready to use by
            // omitting PARTIAL. Providers keep the placeholder tag for that file.
            CloudAvailability::AvailableLocally
        };
    let sync = if state & CF_PLACEHOLDER_STATE_IN_SYNC != 0 {
        CloudSyncState::InSync
    } else {
        CloudSyncState::NotInSync
    };
    CloudFileStatus {
        availability,
        sync,
        pinned: attributes & FILE_ATTRIBUTE_PINNED != 0,
    }
}

/// Derive metadata from the two fields already returned by FindFirst/Next.
/// Dynamic lookup keeps pre-Cloud-Files Windows releases supported. If the
/// API is unavailable, the registered-root check can still mark entries as
/// unknown without incorrectly adding cloud badges to ordinary files.
#[cfg(windows)]
pub fn status_from_attributes(attributes: u32, reparse_tag: u32) -> CloudFileStatus {
    use std::sync::OnceLock;
    use windows_sys::Win32::System::LibraryLoader::{
        GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32,
    };

    type StateFunction = unsafe extern "system" fn(u32, u32) -> u32;
    static GET_STATE: OnceLock<Option<StateFunction>> = OnceLock::new();

    // SAFETY: CldApi.dll is loaded from the system directory and the handle is never freed, so the function pointer stays valid for the process. The export is cast to its documented signature.
    let get_state = GET_STATE.get_or_init(|| unsafe {
        let library_name: Vec<u16> = "CldApi.dll".encode_utf16().chain(Some(0)).collect();
        let module = LoadLibraryExW(
            library_name.as_ptr(),
            std::ptr::null_mut(),
            LOAD_LIBRARY_SEARCH_SYSTEM32,
        );
        if module.is_null() {
            return None;
        }
        let function_name = b"CfGetPlaceholderStateFromAttributeTag\0";
        let function = GetProcAddress(module, function_name.as_ptr());
        function.map(|function| std::mem::transmute::<_, StateFunction>(function))
    });

    get_state.map_or_else(CloudFileStatus::default, |get_state| {
        // SAFETY: get_state is the function pointer from the cached lookup above, which has the documented signature. attributes and reparse_tag are plain values.
        let state = unsafe { get_state(attributes, reparse_tag) };
        from_cf_state(attributes, state)
    })
}

#[cfg(not(windows))]
pub fn status_from_attributes(_: u32, _: u32) -> CloudFileStatus {
    CloudFileStatus::default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_known_sync_root_ids_and_keeps_other_provider_names() {
        assert_eq!(
            CloudProvider::from_sync_root_id("OneDrive!Personal"),
            CloudProvider::OneDrive
        );
        assert_eq!(
            CloudProvider::from_sync_root_id("Dropbox!Account"),
            CloudProvider::Dropbox
        );
        assert_eq!(
            CloudProvider::from_sync_root_id("GoogleDriveFS!Account"),
            CloudProvider::GoogleDrive
        );
        assert_eq!(
            CloudProvider::from_sync_root_id("DriveFS!Account"),
            CloudProvider::GoogleDrive
        );
        assert_eq!(
            CloudProvider::from_sync_root_id("CrossDevice!!S-1-5-21-1000!CrossDeviceRoot123"),
            CloudProvider::PhoneLink
        );
        assert_eq!(
            CloudProvider::from_sync_root_id("OtherProvider!Account"),
            CloudProvider::Other("OtherProvider".into())
        );
    }

    #[test]
    fn maps_cloud_files_bits_without_claiming_provider_errors() {
        assert_eq!(
            from_cf_state(
                0,
                CF_PLACEHOLDER_STATE_PLACEHOLDER | CF_PLACEHOLDER_STATE_IN_SYNC
            ),
            CloudFileStatus {
                availability: CloudAvailability::AvailableLocally,
                sync: CloudSyncState::InSync,
                pinned: false,
            }
        );
        assert_eq!(
            from_cf_state(0, CF_PLACEHOLDER_STATE_PLACEHOLDER),
            CloudFileStatus {
                availability: CloudAvailability::AvailableLocally,
                sync: CloudSyncState::NotInSync,
                pinned: false,
            }
        );
        assert_eq!(
            from_cf_state(
                FILE_ATTRIBUTE_PINNED,
                CF_PLACEHOLDER_STATE_PLACEHOLDER | CF_PLACEHOLDER_STATE_IN_SYNC,
            ),
            CloudFileStatus {
                availability: CloudAvailability::AvailableLocally,
                sync: CloudSyncState::InSync,
                pinned: true,
            }
        );
        assert_eq!(
            from_cf_state(
                0,
                CF_PLACEHOLDER_STATE_PLACEHOLDER
                    | CF_PLACEHOLDER_STATE_PARTIAL
                    | CF_PLACEHOLDER_STATE_IN_SYNC,
            )
            .availability,
            CloudAvailability::PartiallyAvailable
        );
        assert_eq!(
            from_cf_state(
                FILE_ATTRIBUTE_OFFLINE,
                CF_PLACEHOLDER_STATE_PLACEHOLDER | CF_PLACEHOLDER_STATE_IN_SYNC,
            )
            .availability,
            CloudAvailability::OnlineOnly
        );
        assert_eq!(
            from_cf_state(
                FILE_ATTRIBUTE_UNPINNED,
                CF_PLACEHOLDER_STATE_PLACEHOLDER | CF_PLACEHOLDER_STATE_IN_SYNC,
            )
            .availability,
            CloudAvailability::OnlineOnly
        );
        assert_eq!(from_cf_state(0, 0), CloudFileStatus::default());
        assert_eq!(from_cf_state(0, u32::MAX), CloudFileStatus::default());
    }

    #[test]
    fn matches_cloud_roots_case_insensitively_at_component_boundaries() {
        assert!(path_is_within(
            Path::new(r"C:\Cloud\Docs\a.txt"),
            Path::new(r"c:\cloud")
        ));
        assert!(path_is_within(
            Path::new(r"C:\Cloud"),
            Path::new(r"c:\cloud\")
        ));
        assert!(!path_is_within(
            Path::new(r"C:\Cloudish\a.txt"),
            Path::new(r"C:\Cloud")
        ));
    }

    #[test]
    fn status_descriptions_keep_pin_availability_and_sync_facts() {
        let pinned_pending = CloudFileStatus {
            availability: CloudAvailability::AvailableLocally,
            sync: CloudSyncState::NotInSync,
            pinned: true,
        };
        assert_eq!(
            pinned_pending.description().as_deref(),
            Some("Pinned for offline use; available on this device; not marked in sync")
        );
        assert_eq!(
            CloudFileStatus::unknown().description().as_deref(),
            Some("availability unknown; sync state unknown")
        );
        assert_eq!(CloudFileStatus::default().description(), None);
    }

    #[cfg(windows)]
    #[test]
    fn reads_dropbox_cloud_files_placeholder_state_from_find_data() {
        let status = status_from_attributes(0x0000_0400, 0x9000_601A);

        assert_eq!(status.availability, CloudAvailability::AvailableLocally);
        assert_eq!(status.sync, CloudSyncState::InSync);
    }
}

//! Drive and network inventory, mapped drives, network share enumeration, and
//! volume usage.

use super::*;
use crate::EntryView;

/// Logical drives assigned to this machine, including mapped letters that are
/// currently disconnected. Opening an offline network drive will then surface
/// the normal directory error instead of hiding the drive from navigation.
#[derive(Clone, Debug)]
pub struct NetworkDriveInfo {
    pub letter: char,
    pub label: String,
    pub remote_path: Option<PathBuf>,
    pub usage: Option<(u64, u64)>,
    pub filesystem: Option<String>,
}

/// How much of the network a browse walks. `Fast` reads only connected and
/// remembered shares. `Full` also walks `RESOURCE_GLOBALNET`, whose
/// `NetServerEnum` can block in the kernel for tens of seconds. A process
/// cannot finish exiting while that call is pending, so only the walk the
/// user asks for (This PC, Refresh) may run it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetworkScan {
    Fast,
    Full,
}

#[derive(Default)]
pub struct NetworkInventory {
    pub drives: DriveInventory,
    pub shares: Vec<FileEntry>,
    pub mapped_drives: Vec<NetworkDriveInfo>,
}

#[derive(Default)]
pub struct DriveInventory {
    pub entries: Vec<FileEntry>,
    pub usage_by_letter: HashMap<char, (u64, u64)>,
}

/// A server is a Windows network namespace, not an ordinary filesystem folder.
pub fn unc_server_path(path: &Path) -> Option<PathBuf> {
    let normalized = path.to_string_lossy().replace('/', "\\");
    let server = normalized.strip_prefix(r"\\")?.trim_end_matches('\\');
    if server.is_empty()
        || matches!(server, "." | "..")
        || server
            .chars()
            .any(|c| c.is_control() || "\\:*?\"<>|".contains(c))
    {
        return None;
    }
    Some(PathBuf::from(format!(r"\\{server}")))
}

/// UNC share roots have a server parent that `Path::parent` cannot represent.
pub fn navigation_parent(path: &Path) -> Option<PathBuf> {
    if unc_server_path(path).is_some() {
        return None;
    }
    if let Some((root, _)) = network_share_target(&path.to_string_lossy()) {
        let normalized = path.to_string_lossy().replace('/', "\\");
        if normalized
            .trim_end_matches('\\')
            .eq_ignore_ascii_case(&root.to_string_lossy())
        {
            return root
                .to_string_lossy()
                .rsplit_once('\\')
                .map(|(server, _)| PathBuf::from(server));
        }
    }
    path.parent().map(Path::to_path_buf)
}

#[cfg(windows)]
pub(super) fn read_server_shares(server: &Path, show_hidden: bool) -> DirectoryReadResult {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::ERROR_MORE_DATA;
    use windows_sys::Win32::NetworkManagement::NetManagement::NetApiBufferFree;
    use windows_sys::Win32::Storage::FileSystem::{
        NetShareEnum, SHARE_INFO_1, STYPE_DISKTREE, STYPE_MASK,
    };

    struct ShareBuffer(*mut u8);
    impl Drop for ShareBuffer {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: self.0 was returned by NetShareEnum, is non-null here, and is freed exactly once by this Drop.
                unsafe {
                    NetApiBufferFree(self.0.cast());
                }
            }
        }
    }
    let name: Vec<u16> = server.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut rows = Vec::new();
    let mut resume = 0;
    loop {
        let mut buffer = ShareBuffer(std::ptr::null_mut());
        let mut count = 0;
        let mut total = 0;
        let previous_resume = resume;
        // SAFETY: name is NUL-terminated and buffer is a live out-parameter. NetShareEnum allocates into it, and ShareBuffer frees it.
        let status = unsafe {
            NetShareEnum(
                name.as_ptr(),
                1,
                &mut buffer.0,
                64 * 1024,
                &mut count,
                &mut total,
                &mut resume,
            )
        };
        if status != 0 && status != ERROR_MORE_DATA {
            return DirectoryReadResult {
                rows,
                error: Some(io::Error::from_raw_os_error(status as i32).to_string()),
            };
        }
        if !buffer.0.is_null() {
            // SAFETY: buffer holds count SHARE_INFO_1 entries that NetShareEnum wrote, and the buffer stays alive until ShareBuffer drops.
            let shares = unsafe {
                std::slice::from_raw_parts(buffer.0.cast::<SHARE_INFO_1>(), count as usize)
            };
            for share in shares {
                if share.shi1_type & STYPE_MASK != STYPE_DISKTREE || share.shi1_netname.is_null() {
                    continue;
                }
                // NetShareEnum owns this null-terminated string until the buffer is freed.
                let mut length = 0;
                // SAFETY: shi1_netname is a NUL-terminated string that NetShareEnum owns until the buffer is freed, so the scan stays inside it.
                unsafe {
                    while *share.shi1_netname.add(length) != 0 {
                        length += 1;
                    }
                }
                // SAFETY: share.shi1_netname points to length UTF-16 units before the terminator found above, inside the NetShareEnum buffer.
                let share_name = String::from_utf16_lossy(unsafe {
                    std::slice::from_raw_parts(share.shi1_netname, length)
                });
                if !show_hidden && share_name.ends_with('$') {
                    continue;
                }
                if share_name.is_empty() || share_name.contains(['\\', '/']) {
                    continue;
                }
                let Some(mut entry) =
                    network_share_entry(&format!(r"{}\{share_name}", server.display()))
                else {
                    continue;
                };
                entry.view.name = share_name.into();
                rows.push(entry);
            }
        }
        if status == 0 {
            break;
        }
        if count == 0 || resume == previous_resume {
            return DirectoryReadResult {
                rows,
                error: Some("The server did not finish enumerating its shares".into()),
            };
        }
    }
    rows.sort_by(|a, b| crate::listing_sort::natural_name_cmp(&a.view.name, &b.view.name));
    DirectoryReadResult { rows, error: None }
}

#[cfg(not(windows))]
pub(super) fn read_server_shares(_server: &Path, _show_hidden: bool) -> DirectoryReadResult {
    DirectoryReadResult {
        rows: Vec::new(),
        error: Some("Browsing UNC servers is available on Windows only".into()),
    }
}

pub fn network_share_target(remote: &str) -> Option<(PathBuf, String)> {
    let normalized = remote.replace('/', "\\");
    let path = if normalized
        .get(..8)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(r"\\?\UNC\"))
    {
        &normalized[8..]
    } else {
        normalized.strip_prefix(r"\\")?
    };
    let mut parts = path.split('\\').filter(|part| !part.is_empty());
    let server = parts.next()?;
    let share = parts.next()?;
    if [server, share]
        .iter()
        .any(|part| matches!(*part, "." | ".." | "?"))
    {
        return None;
    }
    Some((
        PathBuf::from(format!(r"\\{server}\{share}")),
        format!(r"{share} (\\{server})"),
    ))
}

pub fn network_share_entry(remote: &str) -> Option<FileEntry> {
    let (path, label) = network_share_target(remote)?;
    let mut entry = entry_for_parts(
        &label,
        true,
        0,
        None,
        None,
        None,
        crate::cloud_sync::CloudFileStatus::default(),
    );
    entry.path = Some(path);
    entry.view.kind = "Network Share".into();
    Some(entry)
}

pub fn merge_network_shares(mut shares: Vec<FileEntry>, remembered: &[String]) -> Vec<FileEntry> {
    let mut seen = HashSet::new();
    shares.retain(|entry| {
        entry.path.as_ref().is_some_and(|path| {
            seen.insert(path.to_string_lossy().trim_end_matches('\\').to_lowercase())
        })
    });
    for path in remembered {
        if let Some(entry) = network_share_entry(path) {
            let Some(key) = entry
                .path
                .as_ref()
                .map(|path| path.to_string_lossy().to_lowercase())
            else {
                continue;
            };
            if seen.insert(key) {
                shares.push(entry);
            }
        }
    }
    shares.sort_by(|a, b| crate::listing_sort::natural_name_cmp(&a.view.name, &b.view.name));
    shares
}

/// The share list after a browse finishes. A full result replaces the list.
/// A fast result that follows an applied full result is added to the list
/// instead, so a share that only the full walk found stays until the next full
/// walk. Before any full result, a fast result replaces the list as before.
pub fn shares_after_scan(
    current: Vec<FileEntry>,
    incoming: Vec<FileEntry>,
    scan: NetworkScan,
    full_applied: bool,
    remembered: &[String],
) -> Vec<FileEntry> {
    if scan == NetworkScan::Full || !full_applied {
        return merge_network_shares(incoming, remembered);
    }
    let mut shares = current;
    shares.extend(incoming);
    merge_network_shares(shares, remembered)
}

#[cfg(test)]
pub(super) mod remembered_network_share_tests {
    use super::*;

    #[test]
    fn server_locations_and_share_parents_are_distinct_from_filesystem_paths() {
        for server in [r"\\archlinux", r"\\archlinux\", "//archlinux/", r"\\服务器"] {
            let normalized = unc_server_path(Path::new(server)).unwrap();
            assert!(navigation_parent(&normalized).is_none());
            assert!(!normalized.to_string_lossy().ends_with('\\'));
        }
        for invalid in [
            r"C:\",
            r"\\",
            r"\\.",
            r"\\..",
            r"\\?\C:\",
            r"\\archlinux\homeshare",
        ] {
            assert!(unc_server_path(Path::new(invalid)).is_none(), "{invalid}");
        }
        assert_eq!(
            navigation_parent(Path::new(r"\\archlinux\homeshare")),
            Some(PathBuf::from(r"\\archlinux"))
        );
        assert_eq!(
            navigation_parent(Path::new(r"\\archlinux\homeshare\")),
            Some(PathBuf::from(r"\\archlinux"))
        );
        assert_eq!(
            navigation_parent(Path::new(r"\\archlinux\homeshare\Documents")),
            Some(PathBuf::from(r"\\archlinux\homeshare\"))
        );
    }

    #[test]
    fn roots_normalize_unc_variants_and_merge_without_losing_usage_or_offline_shares() {
        for path in [
            r"\\server\Share\Nested",
            r"\\?\UNC\server\Share\Nested",
            "//server/Share/Nested",
        ] {
            let (root, label) = network_share_target(path).unwrap();
            assert_eq!(root, PathBuf::from(r"\\server\Share"));
            assert_eq!(label, r"Share (\\server)");
        }
        for invalid in [
            r"C:\Folder",
            r"\\server",
            r"\\?\C:\Folder",
            r"\\.\pipe\name",
        ] {
            assert!(network_share_target(invalid).is_none(), "{invalid}");
        }
        let mut online = network_share_entry(r"\\server\Share").unwrap();
        online.volume_bytes = Some((100, 25));
        let merged = merge_network_shares(
            vec![online],
            &[
                r"\\SERVER\share".into(),
                r"\\offline\Backups\Subfolder".into(),
            ],
        );
        assert_eq!(merged.len(), 2);
        assert_eq!(
            merged[0].path.as_deref(),
            Some(Path::new(r"\\offline\Backups"))
        );
        assert_eq!(merged[1].volume_bytes, Some((100, 25)));
    }

    /// Sorted, lowercased share paths, so a test does not depend on list order.
    fn share_paths(shares: &[FileEntry]) -> Vec<String> {
        let mut paths: Vec<String> = shares
            .iter()
            .map(|entry| {
                entry
                    .path
                    .as_ref()
                    .unwrap()
                    .to_string_lossy()
                    .to_lowercase()
            })
            .collect();
        paths.sort();
        paths
    }

    #[test]
    fn fast_result_after_full_keeps_full_shares_and_adds_new_ones() {
        let full = vec![
            network_share_entry(r"\\alpha\one").unwrap(),
            network_share_entry(r"\\beta\two").unwrap(),
        ];
        let fast = vec![
            network_share_entry(r"\\beta\two").unwrap(),
            network_share_entry(r"\\gamma\three").unwrap(),
        ];
        let merged = shares_after_scan(full, fast, NetworkScan::Fast, true, &[]);
        assert_eq!(
            share_paths(&merged),
            [r"\\alpha\one", r"\\beta\two", r"\\gamma\three"].map(str::to_lowercase)
        );
    }

    #[test]
    fn full_result_replaces_the_list() {
        let current = vec![
            network_share_entry(r"\\alpha\one").unwrap(),
            network_share_entry(r"\\beta\two").unwrap(),
        ];
        let full = vec![network_share_entry(r"\\gamma\three").unwrap()];
        let merged = shares_after_scan(current, full, NetworkScan::Full, true, &[]);
        assert_eq!(share_paths(&merged), [r"\\gamma\three".to_lowercase()]);
    }

    #[test]
    fn fast_result_before_any_full_result_replaces_the_list() {
        let current = vec![network_share_entry(r"\\alpha\one").unwrap()];
        let fast = vec![network_share_entry(r"\\gamma\three").unwrap()];
        let merged = shares_after_scan(current, fast, NetworkScan::Fast, false, &[]);
        assert_eq!(share_paths(&merged), [r"\\gamma\three".to_lowercase()]);
    }
}

pub fn logical_drives() -> Vec<FileEntry> {
    drive_inventory().entries
}

pub fn drive_inventory() -> DriveInventory {
    let mut rows = Vec::new();
    let mut usage_by_letter = HashMap::new();
    #[cfg(windows)]
    let letters: Vec<char> = {
        use windows_sys::Win32::Storage::FileSystem::GetLogicalDrives;
        // SAFETY: GetLogicalDrives takes no pointers and returns a bitmask.
        let mask = unsafe { GetLogicalDrives() };
        ('A'..='Z')
            .enumerate()
            .filter_map(|(index, letter)| (mask & (1 << index) != 0).then_some(letter))
            .collect()
    };
    #[cfg(not(windows))]
    let letters: Vec<char> = ('A'..='Z')
        .filter(|letter| PathBuf::from(format!("{letter}:\\")).exists())
        .collect();

    for letter in letters {
        #[cfg(windows)]
        let is_network = {
            use windows_sys::Win32::{
                Storage::FileSystem::GetDriveTypeW, System::WindowsProgramming::DRIVE_REMOTE,
            };
            let root: Vec<u16> = format!("{letter}:\\")
                .encode_utf16()
                .chain(Some(0))
                .collect();
            // SAFETY: root is NUL-terminated and lives for the call. GetDriveTypeW only reads it.
            unsafe { GetDriveTypeW(root.as_ptr()) == DRIVE_REMOTE }
        };
        #[cfg(not(windows))]
        let is_network = false;

        let volume_root = PathBuf::from(format!("{letter}:\\"));
        let volume_info = (!is_network)
            .then(|| volume_information(&volume_root))
            .flatten();
        let volume_label = volume_info
            .as_ref()
            .map(|(label, _)| label.as_str())
            .filter(|label| !label.is_empty());
        let name = if is_network {
            format!("Network Drive ({letter}:)")
        } else if letter == 'C' {
            "Primary Disk (C:)".to_string()
        } else if let Some(label) = volume_label {
            format!("{label} ({letter}:)")
        } else {
            format!("Local Disk ({letter}:)")
        };
        let usage = (!is_network).then(|| drive_usage(&volume_root)).flatten();
        if let Some(usage) = usage {
            usage_by_letter.insert(letter, usage);
        }
        let volume_usage = usage
            .and_then(|(total, free)| format_volume_usage(total, free))
            .unwrap_or_else(|| "--".to_string());
        let filesystem = if is_network {
            "--".to_string()
        } else {
            volume_info
                .map(|(_, filesystem)| filesystem)
                .filter(|filesystem| !filesystem.is_empty())
                .unwrap_or_else(|| "--".to_string())
        };
        let free_space =
            usage.map_or_else(|| "--".to_string(), |(_, free)| format_volume_size(free));
        let size = usage.map_or_else(|| "--".to_string(), |(total, _)| format_volume_size(total));
        rows.push(FileEntry {
            view: EntryView {
                name: name.into(),
                kind: if is_network {
                    "Network Drive".into()
                } else {
                    "Local Disk".into()
                },
                created: "--".into(),
                modified: "--".into(),
                accessed: "--".into(),
                deleted: "--".into(),
                original_location: "--".into(),
                folders: "--".into(),
                files: "--".into(),
                filesystem: filesystem.into(),
                free_space: free_space.into(),
                size: size.into(),
                volume_usage: volume_usage.into(),
                folder_usage: "--".into(),
            },
            path: Some(volume_root),
            portable_target: None,
            created_secs: None,
            accessed_secs: None,
            deleted_secs: None,
            mord: 0,
            modified_time: None,
            size_bytes: None,
            size_mb: -1.0,
            folder_totals: None,
            volume_bytes: usage,
            is_folder: true,
            cloud_status: crate::cloud_sync::CloudFileStatus::default(),
        });
    }
    DriveInventory {
        entries: rows,
        usage_by_letter,
    }
}

/// Apply background network metadata to drive rows without querying remote
/// capacity during rendering.
pub fn logical_drives_with_network(
    mut rows: Vec<FileEntry>,
    info: &[NetworkDriveInfo],
) -> Vec<FileEntry> {
    for row in &mut rows {
        if row.view.kind.as_ref() != "Network Drive" {
            continue;
        }
        let Some(letter) = row
            .path
            .as_ref()
            .and_then(|path| path.to_string_lossy().chars().next())
        else {
            continue;
        };
        let Some(network) = info.iter().find(|network| network.letter == letter) else {
            continue;
        };
        row.view.name = network.label.clone().into();
        row.volume_bytes = network.usage;
        row.view.filesystem = network.filesystem.as_deref().unwrap_or("--").into();
        row.view.free_space = network
            .usage
            .map_or_else(|| "--".into(), |(_, free)| format_volume_size(free))
            .into();
        row.view.size = network
            .usage
            .map_or_else(|| "--".into(), |(total, _)| format_volume_size(total))
            .into();
        row.view.volume_usage = network
            .usage
            .and_then(|(total, free)| format_network_volume_usage(total, free))
            .unwrap_or_else(|| "--".into())
            .into();
    }
    rows
}

/// Discover network shares and mapped-drive metadata through Windows network
/// providers. Call this from a worker because providers can take time to answer.
pub fn network_inventory(remembered: &[String], scan: NetworkScan) -> NetworkInventory {
    let mut inventory = discover_network_inventory(scan);
    inventory.shares = merge_network_shares(inventory.shares, remembered);
    for share in &mut inventory.shares {
        if let Some((total, free)) = share.path.as_deref().and_then(drive_usage) {
            share.volume_bytes = Some((total, free));
            share.size_bytes = Some(total);
            share.view.size = format_volume_size(total).into();
            share.view.free_space = format_volume_size(free).into();
            share.view.volume_usage = format_network_volume_usage(total, free)
                .unwrap_or_else(|| "--".into())
                .into();
        }
    }
    inventory
}

/// Labels and capacity for mapped network drives only. This asks each mapped
/// drive's server directly, so it answers long before the full network
/// browse in [`network_inventory`] finishes. Call it from a worker.
pub fn mapped_drive_inventory() -> Vec<NetworkDriveInfo> {
    #[cfg(windows)]
    {
        network_share_enumeration::mapped_drives(&drive_inventory().entries)
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

pub(super) fn discover_network_inventory(scan: NetworkScan) -> NetworkInventory {
    #[cfg(windows)]
    {
        network_share_enumeration::enumerate(scan)
    }
    #[cfg(not(windows))]
    {
        let _ = scan;
        NetworkInventory {
            drives: drive_inventory(),
            ..NetworkInventory::default()
        }
    }
}

#[cfg(windows)]
pub(super) mod network_share_enumeration {
    use super::*;
    use std::ffi::c_void;
    use std::mem::size_of;
    use std::slice;
    use windows_sys::Win32::Foundation::{ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS};
    use windows_sys::Win32::NetworkManagement::WNet::{
        WNetCloseEnum, WNetEnumResourceW, WNetGetConnectionW, WNetOpenEnumW, NETRESOURCEW,
        RESOURCETYPE_DISK, RESOURCEUSAGE_CONTAINER, RESOURCE_CONNECTED, RESOURCE_GLOBALNET,
        RESOURCE_REMEMBERED,
    };

    const MAX_DEPTH: usize = 6;
    const MAX_RESOURCES: usize = 2048;
    const MAX_BUFFER_BYTES: usize = 1024 * 1024;
    const RESOURCEDISPLAYTYPE_SHARE: u32 = 3;

    /// The WNet scopes one scan walks, in order. Only `Full` reaches
    /// `RESOURCE_GLOBALNET` (see [`NetworkScan`]).
    pub(super) fn scopes(scan: NetworkScan) -> &'static [u32] {
        match scan {
            NetworkScan::Fast => &[RESOURCE_CONNECTED, RESOURCE_REMEMBERED],
            NetworkScan::Full => &[RESOURCE_CONNECTED, RESOURCE_REMEMBERED, RESOURCE_GLOBALNET],
        }
    }

    pub(super) fn enumerate(scan: NetworkScan) -> NetworkInventory {
        let mut drives = drive_inventory();
        let mut shares = Vec::new();
        let mut seen = HashSet::new();
        let mut visited = 0;
        // SAFETY: enumerate_container is unsafe because it calls WNet APIs. Its buffers are sized from the byte counts the API reports, capped at MAX_BUFFER_BYTES.
        unsafe {
            for scope in scopes(scan) {
                let scope = *scope;
                enumerate_container(
                    scope,
                    std::ptr::null(),
                    0,
                    &mut visited,
                    &mut seen,
                    &mut shares,
                );
            }
        }
        let mapped_drives = mapped_drives(&drives.entries);
        for drive in &mapped_drives {
            if let Some(usage) = drive.usage {
                drives.usage_by_letter.insert(drive.letter, usage);
            }
        }
        let mapped_paths: HashSet<String> = mapped_drives
            .iter()
            .filter_map(|drive| drive.remote_path.as_ref())
            .map(|path| path.to_string_lossy().to_lowercase())
            .collect();
        shares.retain(|share| {
            share
                .path
                .as_ref()
                .is_none_or(|path| !mapped_paths.contains(&path.to_string_lossy().to_lowercase()))
        });
        shares.sort_by_key(|a| a.view.name.to_lowercase());
        NetworkInventory {
            drives,
            shares,
            mapped_drives,
        }
    }

    pub(super) fn mapped_drives(drives: &[FileEntry]) -> Vec<NetworkDriveInfo> {
        drives
            .iter()
            .filter(|&drive| drive.view.kind.as_ref() == "Network Drive")
            .cloned()
            .filter_map(|drive| {
                let path = drive.path?;
                let letter = path.to_string_lossy().chars().next()?;
                let remote_path = connection_name(letter).map(PathBuf::from);
                let label = remote_path
                    .as_deref()
                    .and_then(|remote| {
                        share_target(&remote.to_string_lossy()).map(|(_, label)| label)
                    })
                    .map_or_else(
                        || format!("Network Drive ({letter}:)"),
                        |label| format!("{label} ({letter}:)"),
                    );
                let usage = drive_usage(&path);
                let filesystem = volume_filesystem(&path);
                Some(NetworkDriveInfo {
                    letter,
                    label,
                    remote_path,
                    usage,
                    filesystem,
                })
            })
            .collect()
    }

    fn connection_name(letter: char) -> Option<String> {
        let local_name: Vec<u16> = format!("{letter}:").encode_utf16().chain(Some(0)).collect();
        let mut buffer = vec![0u16; 256];
        let mut length = buffer.len() as u32;
        let mut result =
            // SAFETY: local_name is NUL-terminated, and buffer and length are passed together so the API writes within the buffer.
            unsafe { WNetGetConnectionW(local_name.as_ptr(), buffer.as_mut_ptr(), &mut length) };
        if result == ERROR_MORE_DATA && (length as usize) <= MAX_BUFFER_BYTES / size_of::<u16>() {
            buffer.resize(length as usize, 0);
            length = buffer.len() as u32;
            // SAFETY: local_name is NUL-terminated, and buffer was resized to the length the API reported before this retry.
            result = unsafe {
                WNetGetConnectionW(local_name.as_ptr(), buffer.as_mut_ptr(), &mut length)
            };
        }
        if result != 0 {
            return None;
        }
        let used = buffer
            .iter()
            .position(|unit| *unit == 0)
            .unwrap_or((length as usize).min(buffer.len()));
        let remote = String::from_utf16_lossy(&buffer[..used]);
        (!remote.is_empty()).then_some(remote)
    }

    unsafe fn enumerate_container(
        scope: u32,
        container: *const NETRESOURCEW,
        depth: usize,
        visited: &mut usize,
        seen: &mut HashSet<String>,
        shares: &mut Vec<FileEntry>,
    ) {
        if depth > MAX_DEPTH || *visited >= MAX_RESOURCES {
            return;
        }
        let mut handle = std::ptr::null_mut();
        if WNetOpenEnumW(scope, RESOURCETYPE_DISK, 0, container, &mut handle) != 0 {
            return;
        }

        let mut buffer = vec![0usize; 16 * 1024 / size_of::<usize>()];
        loop {
            let mut count = u32::MAX;
            let mut byte_count = (buffer.len() * size_of::<usize>()) as u32;
            let result = WNetEnumResourceW(
                handle,
                &mut count,
                buffer.as_mut_ptr().cast::<c_void>(),
                &mut byte_count,
            );
            if result == ERROR_NO_MORE_ITEMS {
                break;
            }
            if result == ERROR_MORE_DATA {
                let required = byte_count as usize;
                if required == 0 || required > MAX_BUFFER_BYTES {
                    break;
                }
                buffer.resize(required.div_ceil(size_of::<usize>()), 0);
                continue;
            }
            if result != 0 || count == 0 {
                break;
            }

            let max_entries = buffer.len() * size_of::<usize>() / size_of::<NETRESOURCEW>();
            let entry_count = (count as usize).min(max_entries);
            let resources =
                slice::from_raw_parts(buffer.as_ptr().cast::<NETRESOURCEW>(), entry_count);
            for resource in resources {
                if *visited >= MAX_RESOURCES {
                    break;
                }
                *visited += 1;
                let remote = wide_ptr_to_string(resource.lpRemoteName, &buffer);
                let is_container = resource.dwUsage & RESOURCEUSAGE_CONTAINER != 0;
                let is_share = resource.dwType == RESOURCETYPE_DISK
                    && (resource.dwDisplayType == RESOURCEDISPLAYTYPE_SHARE
                        || (!is_container && remote.as_deref().is_some_and(is_unc_share_path)));
                if resource.dwType == RESOURCETYPE_DISK && is_share {
                    if let Some(remote) = remote.as_deref() {
                        if let Some((path, label)) = share_target(remote) {
                            let key = path.to_string_lossy().to_lowercase();
                            if seen.insert(key) {
                                shares.push(FileEntry {
                                    view: EntryView {
                                        name: label.into(),
                                        kind: "Network Share".into(),
                                        created: "--".into(),
                                        modified: "--".into(),
                                        accessed: "--".into(),
                                        deleted: "--".into(),
                                        original_location: "--".into(),
                                        folders: "--".into(),
                                        files: "--".into(),
                                        filesystem: "--".into(),
                                        free_space: "--".into(),
                                        size: "--".into(),
                                        volume_usage: "--".into(),
                                        folder_usage: "--".into(),
                                    },
                                    path: Some(path),
                                    portable_target: None,
                                    created_secs: None,
                                    accessed_secs: None,
                                    deleted_secs: None,
                                    mord: 0,
                                    modified_time: None,
                                    size_bytes: None,
                                    size_mb: -1.0,
                                    folder_totals: None,
                                    volume_bytes: None,
                                    is_folder: true,
                                    cloud_status: crate::cloud_sync::CloudFileStatus::default(),
                                });
                            }
                        }
                    }
                }

                if is_container && !is_share && depth < MAX_DEPTH {
                    enumerate_container(scope, resource, depth + 1, visited, seen, shares);
                }
            }
            if entry_count < count as usize {
                break;
            }
        }
        WNetCloseEnum(handle);
    }

    unsafe fn wide_ptr_to_string(pointer: *mut u16, buffer: &[usize]) -> Option<String> {
        if pointer.is_null() {
            return None;
        }
        let start = buffer.as_ptr() as usize;
        let end = start.checked_add(buffer.len().checked_mul(size_of::<usize>())?)?;
        let address = pointer as usize;
        if address < start || address >= end || !(address - start).is_multiple_of(size_of::<u16>())
        {
            return None;
        }
        let available = (end - address) / size_of::<u16>();
        let units = slice::from_raw_parts(pointer, available);
        let length = units.iter().position(|unit| *unit == 0)?;
        let value = String::from_utf16_lossy(&units[..length]);
        (!value.is_empty()).then_some(value)
    }

    fn unc_components(path: &str) -> Option<Vec<&str>> {
        let path = path.strip_prefix("\\\\")?;
        let components: Vec<_> = path
            .split(['\\', '/'])
            .filter(|component| !component.is_empty())
            .collect();
        (components.len() >= 2).then_some(components)
    }

    fn is_unc_share_path(path: &str) -> bool {
        unc_components(path).is_some()
    }

    fn share_target(remote: &str) -> Option<(PathBuf, String)> {
        let components = unc_components(remote)?;
        let server = components[0];
        let share = components[1];
        let path = PathBuf::from(format!("\\\\{server}\\{share}"));
        let label = format!("{share} (\\\\{server})");
        Some((path, label))
    }

    #[cfg(test)]
    mod scope_tests {
        use super::*;

        #[test]
        fn fast_scan_skips_the_global_network_walk() {
            let scopes = scopes(NetworkScan::Fast);
            assert!(scopes.contains(&RESOURCE_CONNECTED));
            assert!(scopes.contains(&RESOURCE_REMEMBERED));
            assert!(!scopes.contains(&RESOURCE_GLOBALNET));
        }

        #[test]
        fn full_scan_walks_all_three_scopes() {
            let scopes = scopes(NetworkScan::Full);
            assert!(scopes.contains(&RESOURCE_CONNECTED));
            assert!(scopes.contains(&RESOURCE_REMEMBERED));
            assert!(scopes.contains(&RESOURCE_GLOBALNET));
        }
    }
}

/// Total and free bytes for a mounted drive, when the platform exposes them.
pub fn drive_usage(path: &Path) -> Option<(u64, u64)> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
        let Ok(dir) = windows_api_path(path) else {
            return None;
        };
        let mut available = 0u64;
        let mut total = 0u64;
        let mut free = 0u64;
        let ok =
            // SAFETY: dir is NUL-terminated and the three out-parameters are live locals.
            unsafe { GetDiskFreeSpaceExW(dir.as_ptr(), &mut available, &mut total, &mut free) };
        (ok != 0).then_some((total, free))
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        None
    }
}

pub(super) fn format_volume_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    const TB: f64 = 1024.0 * 1024.0 * 1024.0 * 1024.0;
    if bytes < 1024 {
        format!("{bytes} B")
    } else if (bytes as f64) < MB {
        format_volume_unit(bytes as f64 / KB, "KB")
    } else if (bytes as f64) < GB {
        format_volume_unit(bytes as f64 / MB, "MB")
    } else if (bytes as f64) < TB {
        format_volume_unit(bytes as f64 / GB, "GB")
    } else {
        format_volume_unit(bytes as f64 / TB, "TB")
    }
}

pub(super) fn format_volume_unit(value: f64, unit: &str) -> String {
    let truncated = (value * 10.0).floor() / 10.0;
    if truncated.fract() == 0.0 {
        format!("{truncated:.0} {unit}")
    } else {
        format!("{truncated:.1} {unit}")
    }
}

pub(super) fn format_volume_usage(total: u64, free: u64) -> Option<String> {
    if total == 0 {
        return None;
    }
    let percent = (total.saturating_sub(free) as f64 * 100.0 / total as f64).clamp(0.0, 100.0);
    let rounded = (percent * 10.0).round() / 10.0;
    Some(if rounded.fract() == 0.0 {
        format!("{rounded:.0}%")
    } else {
        format!("{rounded:.1}%")
    })
}

pub(super) fn format_network_volume_usage(total: u64, free: u64) -> Option<String> {
    if total == 0 {
        return None;
    }
    let percent = (total.saturating_sub(free) as f64 * 100.0 / total as f64)
        .floor()
        .clamp(0.0, 100.0);
    Some(format!("{percent:.0}%"))
}

pub(super) fn volume_information(path: &Path) -> Option<(String, String)> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::GetVolumeInformationW;

        let root: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut volume_name = [0u16; 128];
        let mut filesystem_name = [0u16; 128];
        // SAFETY: root is NUL-terminated and the name buffers are passed with their lengths.
        let result = unsafe {
            GetVolumeInformationW(
                root.as_ptr(),
                volume_name.as_mut_ptr(),
                volume_name.len() as u32,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                filesystem_name.as_mut_ptr(),
                filesystem_name.len() as u32,
            )
        };
        if result == 0 {
            return None;
        }
        let volume_name_length = volume_name
            .iter()
            .position(|unit| *unit == 0)
            .unwrap_or(volume_name.len());
        let filesystem_length = filesystem_name
            .iter()
            .position(|unit| *unit == 0)
            .unwrap_or(filesystem_name.len());
        Some((
            String::from_utf16_lossy(&volume_name[..volume_name_length]),
            String::from_utf16_lossy(&filesystem_name[..filesystem_length]),
        ))
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        None
    }
}

pub(super) fn volume_filesystem(path: &Path) -> Option<String> {
    volume_information(path)
        .map(|(_, filesystem)| filesystem)
        .filter(|filesystem| !filesystem.is_empty())
}

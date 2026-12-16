//! Volume and location classification: network, fixed disk, and storage media.

#[cfg(windows)]
use super::native_path::windows_api_path;
#[cfg(windows)]
use super::unc_server_path;
use std::path::Path;

#[cfg(windows)]
pub fn is_network_location(path: &Path) -> bool {
    use std::path::{Component, Prefix};
    use windows_sys::Win32::{
        Storage::FileSystem::GetDriveTypeW, System::WindowsProgramming::DRIVE_REMOTE,
    };

    if unc_server_path(path).is_some() {
        return true;
    }
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return false;
    };
    match prefix.kind() {
        Prefix::UNC(..) | Prefix::VerbatimUNC(..) => true,
        Prefix::Disk(drive) | Prefix::VerbatimDisk(drive) => {
            let root = [drive as u16, b':' as u16, b'\\' as u16, 0];
            // SAFETY: root is a NUL-terminated drive path that lives for the call. GetDriveTypeW only reads it.
            unsafe { GetDriveTypeW(root.as_ptr()) == DRIVE_REMOTE }
        }
        _ => false,
    }
}

#[cfg(not(windows))]
pub fn is_network_location(_path: &Path) -> bool {
    false
}

/// Whether a path is on a Windows fixed local disk.
#[cfg(windows)]
pub fn is_local_disk_path(path: &Path) -> bool {
    use std::path::{Component, Prefix};
    use windows_sys::Win32::{
        Storage::FileSystem::GetDriveTypeW, System::WindowsProgramming::DRIVE_FIXED,
    };

    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return false;
    };
    let drive = match prefix.kind() {
        Prefix::Disk(drive) | Prefix::VerbatimDisk(drive) => drive,
        _ => return false,
    };
    let root = [drive as u16, b':' as u16, b'\\' as u16, 0];
    // SAFETY: root is a NUL-terminated drive path that lives for the call. GetDriveTypeW only reads it.
    unsafe { GetDriveTypeW(root.as_ptr()) == DRIVE_FIXED }
}

#[cfg(not(windows))]
pub fn is_local_disk_path(_path: &Path) -> bool {
    false
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DriveMedia {
    Ssd,
    Hdd,
    Unknown,
}

#[cfg(windows)]
pub(crate) fn drive_media(path: &Path) -> DriveMedia {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
        Storage::FileSystem::{
            CreateFileW, GetVolumeNameForVolumeMountPointW, GetVolumePathNameW, FILE_SHARE_READ,
            FILE_SHARE_WRITE, OPEN_EXISTING,
        },
        System::IO::DeviceIoControl,
    };

    #[repr(C)]
    struct StoragePropertyQuery {
        property_id: u32,
        query_type: u32,
        additional_parameters: [u8; 1],
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct DeviceSeekPenaltyDescriptor {
        version: u32,
        size: u32,
        incurs_seek_penalty: u8,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct DiskExtent {
        disk_number: u32,
        starting_offset: i64,
        extent_length: i64,
    }

    let Ok(path_wide) = windows_api_path(path) else {
        return DriveMedia::Unknown;
    };
    let mut volume_mount_point = vec![0u16; 32_768];
    // SAFETY: path_wide is NUL-terminated, and volume_mount_point is a 32768-element buffer whose length is passed to the API.
    if unsafe {
        GetVolumePathNameW(
            path_wide.as_ptr(),
            volume_mount_point.as_mut_ptr(),
            volume_mount_point.len() as u32,
        )
    } == 0
    {
        return DriveMedia::Unknown;
    }
    const IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS: u32 = 0x0056_0000;
    const IOCTL_STORAGE_QUERY_PROPERTY: u32 = 0x002d_1400;
    const STORAGE_DEVICE_SEEK_PENALTY_PROPERTY: u32 = 7;
    let mut volume_name = vec![0u16; 1_024];
    // SAFETY: volume_mount_point is NUL-terminated and volume_name is a 1024-element buffer whose length is passed to the API.
    if unsafe {
        GetVolumeNameForVolumeMountPointW(
            volume_mount_point.as_ptr(),
            volume_name.as_mut_ptr(),
            volume_name.len() as u32,
        )
    } == 0
    {
        return DriveMedia::Unknown;
    }
    let Some(volume_name_end) = volume_name.iter().position(|&unit| unit == 0) else {
        return DriveMedia::Unknown;
    };
    if volume_name_end == 0 || volume_name[volume_name_end - 1] != b'\\' as u16 {
        return DriveMedia::Unknown;
    }
    volume_name[volume_name_end - 1] = 0;
    // SAFETY: volume_name was trimmed to a NUL-terminated volume path above. The returned handle is checked against INVALID_HANDLE_VALUE before use.
    let volume = unsafe {
        CreateFileW(
            volume_name.as_ptr(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null(),
            OPEN_EXISTING,
            0,
            std::ptr::null_mut(),
        )
    };
    if volume == INVALID_HANDLE_VALUE {
        return DriveMedia::Unknown;
    }
    const EXTENT_BUFFER_BYTES: usize = 64 * 1024;
    let mut extent_bytes = vec![0u8; EXTENT_BUFFER_BYTES];
    let mut bytes_returned = 0u32;
    // SAFETY: volume is a valid handle (checked above). extent_bytes is a 64 KiB buffer whose size is passed, and bytes_returned is a valid out pointer.
    let extent_query = unsafe {
        DeviceIoControl(
            volume,
            IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS,
            std::ptr::null(),
            0,
            extent_bytes.as_mut_ptr().cast(),
            EXTENT_BUFFER_BYTES as u32,
            &mut bytes_returned,
            std::ptr::null_mut(),
        ) != 0
    };
    // SAFETY: volume is a handle from CreateFileW that this block closes exactly once.
    unsafe {
        CloseHandle(volume);
    }
    if !extent_query || bytes_returned < 8 {
        return DriveMedia::Unknown;
    }
    let Some(extent_count) = read_u32(&extent_bytes, 0) else {
        return DriveMedia::Unknown;
    };
    let extent_count = extent_count as usize;
    let extent_alignment = std::mem::align_of::<DiskExtent>();
    let extent_offset =
        (std::mem::size_of::<u32>() + extent_alignment - 1) & !(extent_alignment - 1);
    let extent_size = std::mem::size_of::<DiskExtent>();
    let Some(extent_end) = extent_count
        .checked_mul(extent_size)
        .and_then(|size| extent_offset.checked_add(size))
    else {
        return DriveMedia::Unknown;
    };
    if extent_count == 0 || extent_end > bytes_returned as usize {
        return DriveMedia::Unknown;
    }

    let mut has_hdd = false;
    let mut has_ssd = false;
    for index in 0..extent_count {
        let offset = extent_offset + index * extent_size;
        let Some(disk_number) = read_u32(&extent_bytes, offset) else {
            return DriveMedia::Unknown;
        };
        let disk_path: Vec<u16> = format!(r"\\.\PhysicalDrive{disk_number}")
            .encode_utf16()
            .chain(Some(0))
            .collect();
        // SAFETY: disk_path is NUL-terminated and lives for the call. The returned handle is checked before use.
        let disk = unsafe {
            CreateFileW(
                disk_path.as_ptr(),
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                std::ptr::null(),
                OPEN_EXISTING,
                0,
                std::ptr::null_mut(),
            )
        };
        if disk == INVALID_HANDLE_VALUE {
            return DriveMedia::Unknown;
        }
        let query = StoragePropertyQuery {
            property_id: STORAGE_DEVICE_SEEK_PENALTY_PROPERTY,
            query_type: 0,
            additional_parameters: [0],
        };
        let mut descriptor = DeviceSeekPenaltyDescriptor::default();
        bytes_returned = 0;
        // SAFETY: disk is a valid handle. The query struct and descriptor are live for the call and their sizes are passed.
        let queried = unsafe {
            DeviceIoControl(
                disk,
                IOCTL_STORAGE_QUERY_PROPERTY,
                (&query as *const StoragePropertyQuery).cast(),
                std::mem::size_of::<StoragePropertyQuery>() as u32,
                (&mut descriptor as *mut DeviceSeekPenaltyDescriptor).cast(),
                std::mem::size_of::<DeviceSeekPenaltyDescriptor>() as u32,
                &mut bytes_returned,
                std::ptr::null_mut(),
            ) != 0
        };
        // SAFETY: disk is the handle from CreateFileW above, closed exactly once.
        unsafe {
            CloseHandle(disk);
        }
        if !queried || bytes_returned < std::mem::size_of::<DeviceSeekPenaltyDescriptor>() as u32 {
            return DriveMedia::Unknown;
        }
        if descriptor.incurs_seek_penalty != 0 {
            has_hdd = true;
        } else {
            has_ssd = true;
        }
    }

    match (has_ssd, has_hdd) {
        (true, false) => DriveMedia::Ssd,
        (_, true) => DriveMedia::Hdd,
        _ => DriveMedia::Unknown,
    }
}

#[cfg(not(windows))]
pub(crate) fn drive_media(_path: &Path) -> DriveMedia {
    DriveMedia::Unknown
}

#[cfg(all(test, windows))]
mod volume_tests {
    use std::path::Path;

    #[test]
    fn location_classifiers_separate_unc_fixed_disk_and_relative_paths() {
        use super::{is_local_disk_path, is_network_location};
        let system_root = format!(
            r"{}\",
            std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into())
        );
        assert!(is_local_disk_path(Path::new(&system_root)));
        assert!(!is_network_location(Path::new(&system_root)));

        let unc = Path::new(r"\\server\share\folder");
        assert!(is_network_location(unc));
        assert!(!is_local_disk_path(unc));

        let relative = Path::new(r"relative\folder");
        assert!(!is_network_location(relative));
        assert!(!is_local_disk_path(relative));
    }
}

/// Reads a native-endian `u32` at `offset`, or `None` when the buffer is too short.
fn read_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let end = offset.checked_add(std::mem::size_of::<u32>())?;
    let array: [u8; 4] = bytes.get(offset..end)?.try_into().ok()?;
    Some(u32::from_ne_bytes(array))
}

#[cfg(test)]
mod short_buffer_tests {
    use super::read_u32;

    #[test]
    fn reads_only_whole_words_inside_the_buffer() {
        let bytes = 7u32.to_ne_bytes();
        assert_eq!(read_u32(&bytes, 0), Some(7));
        assert_eq!(read_u32(&bytes, 1), None);
        assert_eq!(read_u32(&bytes[..3], 0), None);
        assert_eq!(read_u32(&bytes, usize::MAX), None);
    }
}

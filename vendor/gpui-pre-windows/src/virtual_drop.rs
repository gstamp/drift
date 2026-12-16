use std::{
    fs::{self, File, FileTimes, OpenOptions},
    io::Write,
    path::{Component, PathBuf},
    ptr,
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::{anyhow, bail, Context, Result};
use windows::{
    Win32::{
        Foundation::{FILETIME, HGLOBAL},
        System::{
            Com::{
                IDataObject, IStream, FORMATETC, STGMEDIUM, DVASPECT_CONTENT, TYMED_HGLOBAL,
                TYMED_ISTREAM,
            },
            DataExchange::RegisterClipboardFormatW,
            Memory::{GlobalLock, GlobalSize, GlobalUnlock},
            Ole::ReleaseStgMedium,
        },
        UI::Shell::{
            CFSTR_FILECONTENTS, CFSTR_FILEDESCRIPTORW, FD_ATTRIBUTES, FD_FILESIZE, FD_WRITESTIME,
            FILEDESCRIPTORW,
        },
    },
    core::HRESULT,
};

const MAX_VIRTUAL_DROP_ENTRIES: usize = 8192;
const RETAIN_UNCLAIMED_FOR: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const STREAM_BUFFER_SIZE: usize = 64 * 1024;

static NEXT_SESSION_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Debug)]
struct StagedFile {
    path: PathBuf,
    stream_index: i32,
    is_directory: bool,
    expected_size: Option<u64>,
    modified: Option<SystemTime>,
}

/// Materialized paths supplied through CFSTR_FILEDESCRIPTORW/CFSTR_FILECONTENTS.
///
/// A successful native drop transfers ownership of cleanup to the caller. An
/// uncommitted session is removed when its drag leaves the window.
pub(crate) struct VirtualFileDropSession {
    root: PathBuf,
    files: Vec<StagedFile>,
    committed: bool,
}

impl VirtualFileDropSession {
    pub(crate) fn from_data_object(data: &IDataObject) -> Result<Option<Self>> {
        let format = unsafe { RegisterClipboardFormatW(CFSTR_FILEDESCRIPTORW) };
        if format == 0 {
            bail!("Windows could not register the virtual-file descriptor format");
        }
        let format = FORMATETC {
            cfFormat: format as u16,
            ptd: ptr::null_mut(),
            dwAspect: DVASPECT_CONTENT.0,
            lindex: -1,
            tymed: TYMED_HGLOBAL.0 as u32,
        };
        if unsafe { data.QueryGetData(&format) } != HRESULT(0) {
            return Ok(None);
        }

        let medium = unsafe { data.GetData(&format) }
            .context("could not read virtual-file descriptors")?;
        let medium = StgMediumGuard(medium);
        let handle = unsafe { medium.0.u.hGlobal };
        let size = unsafe { GlobalSize(handle) };
        if size < std::mem::size_of::<u32>() {
            bail!("virtual-file descriptor list is truncated");
        }
        let locked = unsafe { GlobalLock(handle) };
        if locked.is_null() {
            bail!("could not lock virtual-file descriptor list");
        }
        let _locked = GlobalLockGuard(handle);

        let item_count = unsafe { ptr::read_unaligned(locked.cast::<u32>()) } as usize;
        if item_count == 0 || item_count > MAX_VIRTUAL_DROP_ENTRIES {
            bail!("virtual-file drop contains an unsupported number of entries");
        }
        let descriptor_size = std::mem::size_of::<FILEDESCRIPTORW>();
        let required_size = std::mem::size_of::<u32>()
            .checked_add(item_count.checked_mul(descriptor_size).ok_or_else(|| {
                anyhow!("virtual-file descriptor list size overflowed")
            })?)
            .ok_or_else(|| anyhow!("virtual-file descriptor list size overflowed"))?;
        if required_size > size {
            bail!("virtual-file descriptor list is truncated");
        }

        let mut descriptors = Vec::with_capacity(item_count);
        for index in 0..item_count {
            let offset = std::mem::size_of::<u32>() + index * descriptor_size;
            let descriptor = unsafe {
                ptr::read_unaligned(locked.cast::<u8>().add(offset).cast::<FILEDESCRIPTORW>())
            };
            descriptors.push(descriptor_info(descriptor, index)?);
        }
        drop(_locked);
        drop(medium);

        let root = create_session_root()?;
        let descriptors = descriptors
            .into_iter()
            .map(|mut entry| {
                entry.path = root.join(entry.path);
                entry
            })
            .collect();
        let result = Self::create_staging_tree(root.clone(), descriptors);
        match result {
            Ok(session) => Ok(Some(session)),
            Err(error) => {
                let _ = fs::remove_dir_all(&root);
                Err(error)
            }
        }
    }

    fn create_staging_tree(root: PathBuf, descriptors: Vec<StagedFile>) -> Result<Self> {
        for entry in descriptors.iter().filter(|entry| entry.is_directory) {
            fs::create_dir_all(&entry.path)
                .with_context(|| format!("could not stage folder {}", entry.path.display()))?;
        }
        for entry in descriptors.iter().filter(|entry| !entry.is_directory) {
            if let Some(parent) = entry.path.parent() {
                fs::create_dir_all(parent)
                    .with_context(|| format!("could not stage folder {}", parent.display()))?;
            }
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&entry.path)
                .with_context(|| format!("could not stage file {}", entry.path.display()))?;
        }

        Ok(Self {
            root,
            files: descriptors,
            committed: false,
        })
    }

    pub(crate) fn paths(&self) -> impl Iterator<Item = &PathBuf> {
        self.files.iter().map(|file| &file.path)
    }

    pub(crate) fn materialize(&mut self, data: &IDataObject) -> Result<()> {
        let format = unsafe { RegisterClipboardFormatW(CFSTR_FILECONTENTS) };
        if format == 0 {
            bail!("Windows could not register the virtual-file content format");
        }
        for file in self.files.iter().filter(|file| !file.is_directory) {
            let format = FORMATETC {
                cfFormat: format as u16,
                ptd: ptr::null_mut(),
                dwAspect: DVASPECT_CONTENT.0,
                lindex: file.stream_index,
                tymed: (TYMED_ISTREAM.0 | TYMED_HGLOBAL.0) as u32,
            };
            let medium = unsafe { data.GetData(&format) }.with_context(|| {
                format!("could not read virtual-file contents for {}", file.path.display())
            })?;
            let medium = StgMediumGuard(medium);
            let mut output = OpenOptions::new()
                .write(true)
                .truncate(true)
                .open(&file.path)
                .with_context(|| format!("could not write staged file {}", file.path.display()))?;

            if medium.0.tymed == TYMED_ISTREAM.0 as u32 {
                let stream = unsafe {
                    (&*ptr::addr_of!(medium.0.u.pstm)).as_ref().cloned()
                }
                .ok_or_else(|| anyhow!("virtual-file content stream is empty"))?;
                copy_stream(&stream, &mut output, file.expected_size)?;
            } else if medium.0.tymed == TYMED_HGLOBAL.0 as u32 {
                let handle = unsafe { medium.0.u.hGlobal };
                let size = unsafe { GlobalSize(handle) } as u64;
                let count = if let Some(expected) = file.expected_size {
                    if size < expected {
                        bail!("virtual-file content block is shorter than its declared size");
                    }
                    expected
                } else {
                    size
                };
                if count > isize::MAX as u64 {
                    bail!("virtual-file content block is too large to address");
                }
                if count != 0 {
                    let locked = unsafe { GlobalLock(handle) };
                    if locked.is_null() {
                        bail!("could not lock virtual-file content");
                    }
                    let _locked = GlobalLockGuard(handle);
                    let bytes = unsafe {
                        std::slice::from_raw_parts(locked.cast::<u8>(), count as usize)
                    };
                    output.write_all(bytes)?;
                }
            } else {
                bail!("virtual-file provider returned an unsupported storage medium");
            }
            output.flush()?;
            drop(output);
            if let Some(modified) = file.modified {
                if let Ok(output) = OpenOptions::new().write(true).open(&file.path) {
                    let _ = output.set_times(FileTimes::new().set_modified(modified));
                }
            }
        }
        Ok(())
    }

    pub(crate) fn commit(&mut self) {
        self.committed = true;
    }

    pub(crate) fn cleanup_if_uncommitted(&self) {
        if !self.committed {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
}

pub(crate) fn cleanup_expired_sessions() {
    let root = cache_root();
    let Ok(entries) = fs::read_dir(&root) else {
        return;
    };
    let now = SystemTime::now();
    for entry in entries.flatten() {
        let Ok(metadata) = entry.file_type() else {
            continue;
        };
        if !metadata.is_dir() {
            continue;
        }
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        let expired = metadata
            .modified()
            .ok()
            .and_then(|modified| now.duration_since(modified).ok())
            .is_some_and(|age| age >= RETAIN_UNCLAIMED_FOR);
        if expired {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

fn descriptor_info(descriptor: FILEDESCRIPTORW, index: usize) -> Result<StagedFile> {
    let flags = unsafe { ptr::addr_of!(descriptor.dwFlags).read_unaligned() };
    let attributes = unsafe { ptr::addr_of!(descriptor.dwFileAttributes).read_unaligned() };
    let name = unsafe { ptr::addr_of!(descriptor.cFileName).read_unaligned() };
    let end = name.iter().position(|unit| *unit == 0).unwrap_or(name.len());
    let name = String::from_utf16_lossy(&name[..end]);
    let relative = safe_relative_path(&name)?;
    let is_directory = flags & FD_ATTRIBUTES.0 as u32 != 0 && attributes & 0x10 != 0;
    let size = if flags & FD_FILESIZE.0 as u32 != 0 {
        let high = unsafe { ptr::addr_of!(descriptor.nFileSizeHigh).read_unaligned() } as u64;
        let low = unsafe { ptr::addr_of!(descriptor.nFileSizeLow).read_unaligned() } as u64;
        Some((high << 32) | low)
    } else {
        None
    };
    let modified = if flags & FD_WRITESTIME.0 as u32 != 0 {
        let filetime = unsafe { ptr::addr_of!(descriptor.ftLastWriteTime).read_unaligned() };
        filetime_to_system_time(filetime)
    } else {
        None
    };
    Ok(StagedFile {
        path: relative,
        stream_index: i32::try_from(index).context("virtual-file index exceeded Windows limits")?,
        is_directory,
        expected_size: size,
        modified,
    })
}

fn safe_relative_path(name: &str) -> Result<PathBuf> {
    if name.is_empty() {
        bail!("virtual-file name is empty");
    }
    let normalized = name.replace('\\', "/");
    if normalized.starts_with('/') || normalized.as_bytes().contains(&0) {
        bail!("virtual-file name is absolute or invalid");
    }
    let mut relative = PathBuf::new();
    let components = normalized.split('/').collect::<Vec<_>>();
    for (index, component) in components.iter().enumerate() {
        if component.is_empty() && index + 1 == components.len() {
            continue;
        }
        if component.is_empty() || *component == "." || *component == ".." {
            bail!("virtual-file name contains an unsafe path component");
        }
        if component.contains(':') || component.chars().any(|ch| "<>\"|?*".contains(ch)) {
            bail!("virtual-file name contains a Windows-reserved character");
        }
        let component = component.trim_end_matches([' ', '.']);
        if component.is_empty() {
            bail!("virtual-file name contains an empty path component");
        }
        relative.push(component);
    }
    if relative.components().any(|component| {
        !matches!(component, Component::Normal(_))
    }) {
        bail!("virtual-file name escaped its staging directory");
    }
    Ok(relative)
}

fn create_session_root() -> Result<PathBuf> {
    let parent = cache_root();
    fs::create_dir_all(&parent)
        .with_context(|| format!("could not create virtual-file cache {}", parent.display()))?;
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    for _ in 0..16 {
        let sequence = NEXT_SESSION_ID.fetch_add(1, Ordering::Relaxed);
        let name = format!("{}-{timestamp}-{sequence}", std::process::id());
        let root = parent.join(name);
        match fs::create_dir(&root) {
            Ok(()) => return Ok(root),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(error).with_context(|| {
                    format!("could not create virtual-file staging directory {}", root.display())
                });
            }
        }
    }
    bail!("could not allocate a unique virtual-file staging directory")
}

fn cache_root() -> PathBuf {
    std::env::temp_dir()
        .join("Drift")
        .join("virtual-drop-cache")
}

fn copy_stream(stream: &IStream, output: &mut File, expected_size: Option<u64>) -> Result<()> {
    let mut buffer = vec![0u8; STREAM_BUFFER_SIZE];
    let mut copied = 0u64;
    loop {
        let mut read = 0u32;
        let result = unsafe {
            stream.Read(
                buffer.as_mut_ptr().cast(),
                buffer.len() as u32,
                Some(&mut read),
            )
        };
        result.ok().context("virtual-file stream read failed")?;
        if read == 0 {
            break;
        }
        copied = copied
            .checked_add(read as u64)
            .ok_or_else(|| anyhow!("virtual-file stream length overflowed"))?;
        if expected_size.is_some_and(|expected| copied > expected) {
            bail!("virtual-file stream exceeded its declared size");
        }
        output.write_all(&buffer[..read as usize])?;
    }
    if expected_size.is_some_and(|expected| copied != expected) {
        bail!("virtual-file stream ended before its declared size");
    }
    Ok(())
}

fn filetime_to_system_time(filetime: FILETIME) -> Option<SystemTime> {
    const TICKS_PER_SECOND: u64 = 10_000_000;
    const WINDOWS_TO_UNIX_EPOCH_TICKS: u64 = 116_444_736_000_000_000;
    let ticks = ((filetime.dwHighDateTime as u64) << 32) | filetime.dwLowDateTime as u64;
    let ticks = ticks.checked_sub(WINDOWS_TO_UNIX_EPOCH_TICKS)?;
    let duration = Duration::new(
        ticks / TICKS_PER_SECOND,
        ((ticks % TICKS_PER_SECOND) * 100) as u32,
    );
    UNIX_EPOCH.checked_add(duration)
}

struct GlobalLockGuard(HGLOBAL);

impl Drop for GlobalLockGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = GlobalUnlock(self.0);
        }
    }
}

struct StgMediumGuard(STGMEDIUM);

impl Drop for StgMediumGuard {
    fn drop(&mut self) {
        unsafe { ReleaseStgMedium(&mut self.0) };
    }
}

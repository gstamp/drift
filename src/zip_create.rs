//! Create a zip archive from files and folders.
//!
//! The archive is written to a hidden temporary file beside its final name
//! and renamed into place only once complete, so a cancel or a failure never
//! leaves a truncated zip behind.

use std::collections::HashSet;
use std::io::{self, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, ZipWriter};

/// Formats that are already compressed. Deflating them again costs time and
/// saves almost nothing, so they are stored as they are.
const STORED_EXTENSIONS: &[&str] = &[
    "7z", "aac", "apk", "avi", "avif", "br", "bz2", "cab", "docx", "epub", "flac", "gif", "gz",
    "heic", "jar", "jpeg", "jpg", "lz", "lzma", "m4a", "m4v", "mkv", "mov", "mp3", "mp4", "nupkg",
    "odp", "ods", "odt", "ogg", "opus", "png", "pptx", "rar", "tgz", "webm", "webp", "whl", "woff",
    "woff2", "xlsx", "xz", "zip", "zst",
];

const COPY_BUFFER: usize = 256 * 1024;

/// How a compression ended without producing an archive.
#[derive(Debug, PartialEq, Eq)]
pub enum ZipError {
    Cancelled,
    Failed(String),
}

/// A finished archive.
#[derive(Debug)]
pub struct ZipOutcome {
    /// Files written, not counting folder entries.
    pub files: usize,
    /// Links and junctions left out, since following them could leave the tree.
    pub skipped_links: usize,
}

struct Item {
    path: PathBuf,
    /// Entry name inside the zip, with `/` separators.
    name: String,
    is_dir: bool,
    len: u64,
    modified: Option<SystemTime>,
}

/// The archive name Windows users expect: one item gives `item.zip` (a file
/// drops its extension), several give the containing folder's name. An
/// existing name becomes `name (2).zip`.
pub fn archive_path_for(sources: &[PathBuf]) -> Option<PathBuf> {
    let first = sources.first()?;
    let folder = first.parent()?;
    let base = if let [only] = sources {
        let name = only.file_name()?.to_string_lossy().into_owned();
        if only.is_dir() {
            name
        } else {
            Path::new(&name)
                .file_stem()
                .map_or(name.clone(), |stem| stem.to_string_lossy().into_owned())
        }
    } else {
        folder.file_name().map_or_else(
            || "Archive".to_string(),
            |name| name.to_string_lossy().into_owned(),
        )
    };
    let base = if base.trim().is_empty() {
        "Archive".to_string()
    } else {
        base
    };
    let candidate = folder.join(format!("{base}.zip"));
    if std::fs::symlink_metadata(&candidate).is_err() {
        return Some(candidate);
    }
    (2u32..)
        .map(|index| folder.join(format!("{base} ({index}).zip")))
        .find(|candidate| std::fs::symlink_metadata(candidate).is_err())
}

/// Compress `sources` into a new zip at `target`. `cancelled` is polled
/// between reads; `progress` receives bytes read so far and the total.
pub fn compress(
    sources: &[PathBuf],
    target: &Path,
    cancelled: &dyn Fn() -> bool,
    progress: &dyn Fn(u64, u64),
) -> Result<ZipOutcome, ZipError> {
    let (items, total, skipped_links) = collect(sources, cancelled)?;
    if std::fs::symlink_metadata(target).is_ok() {
        return Err(ZipError::Failed(format!(
            "{} already exists",
            target.display()
        )));
    }
    let partial = partial_path(target);
    let result = write_archive(&items, total, &partial, cancelled, progress);
    let result = result.and_then(|files| {
        // Re-check: another program may have taken the name meanwhile.
        if std::fs::symlink_metadata(target).is_ok() {
            return Err(ZipError::Failed(format!(
                "{} already exists",
                target.display()
            )));
        }
        // The partial file is hidden; the archive must not inherit that.
        set_hidden(&partial, false);
        std::fs::rename(&partial, target)
            .map_err(|error| ZipError::Failed(format!("{}: {error}", target.display())))?;
        Ok(files)
    });
    match result {
        Ok(files) => Ok(ZipOutcome {
            files,
            skipped_links,
        }),
        Err(error) => {
            let _ = std::fs::remove_file(&partial);
            Err(error)
        }
    }
}

fn partial_path(target: &Path) -> PathBuf {
    let name = target
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    target.with_file_name(format!(".{name}.drift-partial"))
}

/// Gather every file and folder below `sources`, without following links.
fn collect(
    sources: &[PathBuf],
    cancelled: &dyn Fn() -> bool,
) -> Result<(Vec<Item>, u64, usize), ZipError> {
    let mut items = Vec::new();
    let mut total = 0u64;
    let mut skipped_links = 0usize;
    let mut top_names = HashSet::new();
    for source in sources {
        let metadata = std::fs::symlink_metadata(source)
            .map_err(|error| ZipError::Failed(format!("{}: {error}", source.display())))?;
        if is_link(&metadata) {
            skipped_links += 1;
            continue;
        }
        let name = source
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .ok_or_else(|| ZipError::Failed(format!("{} has no name", source.display())))?;
        let name = unique_top_name(&name, metadata.is_dir(), &mut top_names);
        let mut stack = vec![(source.clone(), name, metadata)];
        while let Some((path, name, metadata)) = stack.pop() {
            if cancelled() {
                return Err(ZipError::Cancelled);
            }
            if metadata.is_dir() {
                let entries = std::fs::read_dir(&path)
                    .map_err(|error| ZipError::Failed(format!("{}: {error}", path.display())))?;
                let mut children = Vec::new();
                for entry in entries {
                    let entry = entry.map_err(|error| {
                        ZipError::Failed(format!("{}: {error}", path.display()))
                    })?;
                    let child = entry.path();
                    let child_metadata = std::fs::symlink_metadata(&child).map_err(|error| {
                        ZipError::Failed(format!("{}: {error}", child.display()))
                    })?;
                    if is_link(&child_metadata) {
                        skipped_links += 1;
                        continue;
                    }
                    let child_name = format!("{name}/{}", entry.file_name().to_string_lossy());
                    children.push((child, child_name, child_metadata));
                }
                // Reverse so the stack pops children in directory order.
                children.sort_by(|a, b| b.1.cmp(&a.1));
                items.push(Item {
                    path,
                    name: format!("{name}/"),
                    is_dir: true,
                    len: 0,
                    modified: metadata.modified().ok(),
                });
                stack.extend(children);
            } else {
                total = total.saturating_add(metadata.len());
                items.push(Item {
                    path,
                    name,
                    is_dir: false,
                    len: metadata.len(),
                    modified: metadata.modified().ok(),
                });
            }
        }
    }
    Ok((items, total, skipped_links))
}

/// Two selected items can share a name when they come from different
/// folders (search results). The zip root keeps both.
fn unique_top_name(name: &str, is_dir: bool, used: &mut HashSet<String>) -> String {
    if used.insert(name.to_lowercase()) {
        return name.to_string();
    }
    let path = Path::new(name);
    let (stem, suffix) = match (is_dir, path.file_stem(), path.extension()) {
        (false, Some(stem), Some(extension)) => (
            stem.to_string_lossy().into_owned(),
            format!(".{}", extension.to_string_lossy()),
        ),
        _ => (name.to_string(), String::new()),
    };
    (2u32..)
        .map(|index| format!("{stem} ({index}){suffix}"))
        .find(|candidate| used.insert(candidate.to_lowercase()))
        .unwrap_or_else(|| name.to_string())
}

fn is_link(metadata: &std::fs::Metadata) -> bool {
    if metadata.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        // Cloud placeholders are reparse points too but are ordinary files
        // to read; only name surrogates (links, junctions) are skipped, and
        // `is_symlink` already reports those. Directory junctions are not
        // always reported, so treat a reparse-point folder as a link.
        if metadata.is_dir() && metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    false
}

fn write_archive(
    items: &[Item],
    total: u64,
    partial: &Path,
    cancelled: &dyn Fn() -> bool,
    progress: &dyn Fn(u64, u64),
) -> Result<usize, ZipError> {
    let failed = |path: &Path, error: &dyn std::fmt::Display| {
        ZipError::Failed(format!("{}: {error}", path.display()))
    };
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(partial)
        .map_err(|error| failed(partial, &error))?;
    set_hidden(partial, true);
    let mut zip = ZipWriter::new(BufWriter::with_capacity(1 << 20, file));
    let mut buffer = vec![0u8; COPY_BUFFER];
    let mut done = 0u64;
    let mut files = 0usize;
    progress(0, total);
    for item in items {
        if cancelled() {
            return Err(ZipError::Cancelled);
        }
        let options = SimpleFileOptions::default()
            .last_modified_time(dos_time(item.modified))
            .large_file(item.len >= u64::from(u32::MAX));
        if item.is_dir {
            zip.add_directory(item.name.as_str(), options)
                .map_err(|error| failed(&item.path, &error))?;
            continue;
        }
        let method = if is_precompressed(&item.name) || item.len == 0 {
            CompressionMethod::Stored
        } else {
            CompressionMethod::Deflated
        };
        let mut source =
            std::fs::File::open(&item.path).map_err(|error| failed(&item.path, &error))?;
        zip.start_file(item.name.as_str(), options.compression_method(method))
            .map_err(|error| failed(&item.path, &error))?;
        loop {
            if cancelled() {
                return Err(ZipError::Cancelled);
            }
            let read = match source.read(&mut buffer) {
                Ok(0) => break,
                Ok(read) => read,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(failed(&item.path, &error)),
            };
            zip.write_all(&buffer[..read])
                .map_err(|error| failed(partial, &error))?;
            done += read as u64;
            progress(done, total);
        }
        files += 1;
    }
    let mut writer = zip.finish().map_err(|error| failed(partial, &error))?;
    writer.flush().map_err(|error| failed(partial, &error))?;
    Ok(files)
}

pub(crate) fn is_precompressed(name: &str) -> bool {
    Path::new(name)
        .extension()
        .map(|extension| extension.to_string_lossy().to_ascii_lowercase())
        .is_some_and(|extension| STORED_EXTENSIONS.contains(&extension.as_str()))
}

#[cfg(windows)]
fn set_hidden(path: &Path, hidden: bool) {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileAttributesW, SetFileAttributesW, FILE_ATTRIBUTE_HIDDEN, INVALID_FILE_ATTRIBUTES,
    };
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: wide is NUL-terminated and lives for the call. The calls only read the path and the attribute value.
    unsafe {
        let attributes = GetFileAttributesW(wide.as_ptr());
        if attributes == INVALID_FILE_ATTRIBUTES {
            return;
        }
        let attributes = if hidden {
            attributes | FILE_ATTRIBUTE_HIDDEN
        } else {
            attributes & !FILE_ATTRIBUTE_HIDDEN
        };
        SetFileAttributesW(wide.as_ptr(), attributes);
    }
}

#[cfg(not(windows))]
fn set_hidden(_: &Path, _: bool) {}

/// Zip stores local wall-clock time, as Explorer does.
#[cfg(windows)]
pub(crate) fn dos_time(modified: Option<SystemTime>) -> DateTime {
    use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
    const UNIX_TO_FILETIME: u64 = 116_444_736_000_000_000;
    let Some(since_epoch) =
        modified.and_then(|time| time.duration_since(SystemTime::UNIX_EPOCH).ok())
    else {
        return DateTime::default_for_write();
    };
    let ticks = UNIX_TO_FILETIME + (since_epoch.as_nanos() / 100) as u64;
    let file_time = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    // SAFETY: SYSTEMTIME is plain C data, and an all-zero value is a valid starting point for the call that fills it.
    let mut utc: SYSTEMTIME = unsafe { std::mem::zeroed() };
    // SAFETY: SYSTEMTIME is plain C data, and an all-zero value is a valid starting point for the call that fills it.
    let mut local: SYSTEMTIME = unsafe { std::mem::zeroed() };
    // SAFETY: file_time is a live FILETIME. utc and local are live out-parameters, and the time-zone argument is null for the local zone.
    let converted = unsafe {
        FileTimeToSystemTime(&file_time, &mut utc) != 0
            && SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) != 0
    };
    if !converted {
        return DateTime::default_for_write();
    }
    DateTime::from_date_and_time(
        local.wYear,
        local.wMonth as u8,
        local.wDay as u8,
        local.wHour as u8,
        local.wMinute as u8,
        local.wSecond as u8,
    )
    .unwrap_or_else(|_| DateTime::default_for_write())
}

#[cfg(not(windows))]
pub(crate) fn dos_time(_: Option<SystemTime>) -> DateTime {
    DateTime::default_for_write()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> crate::test_support::TestPath {
        let dir = crate::test_support::TestPath::new(
            std::env::temp_dir().join(format!("drift-zip-create-{}-{name}", std::process::id())),
        );
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn entries(archive: &Path) -> Vec<(String, Vec<u8>)> {
        let mut zip = zip::ZipArchive::new(std::fs::File::open(archive).unwrap()).unwrap();
        (0..zip.len())
            .map(|index| {
                let mut file = zip.by_index(index).unwrap();
                let mut data = Vec::new();
                file.read_to_end(&mut data).unwrap();
                (file.name().to_string(), data)
            })
            .collect()
    }

    #[test]
    fn folders_and_files_round_trip_with_their_structure() {
        let dir = scratch("round-trip");
        let folder = dir.join("Photos");
        std::fs::create_dir_all(folder.join("empty")).unwrap();
        std::fs::create_dir_all(folder.join("nested")).unwrap();
        std::fs::write(
            folder.join("nested").join("note.txt"),
            "hello ".repeat(1000),
        )
        .unwrap();
        std::fs::write(folder.join("pic.jpg"), [0xFFu8, 0xD8, 1, 2, 3]).unwrap();
        std::fs::write(dir.join("readme.md"), "# héllo").unwrap();
        let sources = vec![folder.clone(), dir.join("readme.md")];
        let target = archive_path_for(&sources).unwrap();
        assert_eq!(
            target.file_name().unwrap().to_string_lossy(),
            format!("{}.zip", dir.file_name().unwrap().to_string_lossy())
        );
        let reported = std::cell::Cell::new((0, 0));
        let outcome = compress(&sources, &target, &|| false, &|done, total| {
            reported.set((done, total))
        })
        .unwrap();
        assert_eq!(outcome.files, 3);
        let (done, total) = reported.get();
        assert_eq!(done, total);
        assert_eq!(total, 6000 + 5 + "# héllo".len() as u64);

        let entries = entries(&target);
        let names: Vec<_> = entries.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(
            names,
            [
                "Photos/",
                "Photos/empty/",
                "Photos/nested/",
                "Photos/nested/note.txt",
                "Photos/pic.jpg",
                "readme.md"
            ]
        );
        assert_eq!(entries[3].1, "hello ".repeat(1000).into_bytes());
        assert_eq!(entries[5].1, "# héllo".as_bytes());
        // No partial file is left beside the archive.
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .ends_with(".drift-partial")
            })
            .collect();
        assert!(leftovers.is_empty());
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            let attributes = std::fs::metadata(&target).unwrap().file_attributes();
            assert_eq!(
                attributes & 0x2,
                0,
                "the archive is not hidden like its partial file"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn precompressed_files_are_stored_and_text_is_deflated() {
        let dir = scratch("methods");
        std::fs::write(dir.join("a.txt"), "x".repeat(10_000)).unwrap();
        std::fs::write(dir.join("b.PNG"), vec![7u8; 10_000]).unwrap();
        let target = dir.join("out.zip");
        compress(
            &[dir.join("a.txt"), dir.join("b.PNG")],
            &target,
            &|| false,
            &|_, _| {},
        )
        .unwrap();
        let mut zip = zip::ZipArchive::new(std::fs::File::open(&target).unwrap()).unwrap();
        assert_eq!(
            zip.by_name("a.txt").unwrap().compression(),
            CompressionMethod::Deflated
        );
        assert_eq!(
            zip.by_name("b.PNG").unwrap().compression(),
            CompressionMethod::Stored
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn single_items_name_the_archive_and_existing_names_are_kept() {
        let dir = scratch("naming");
        std::fs::write(dir.join("report.pdf"), "pdf").unwrap();
        std::fs::create_dir(dir.join("Holiday.2024")).unwrap();
        assert_eq!(
            archive_path_for(&[dir.join("report.pdf")]).unwrap(),
            dir.join("report.zip")
        );
        // A folder keeps its dotted name whole.
        assert_eq!(
            archive_path_for(&[dir.join("Holiday.2024")]).unwrap(),
            dir.join("Holiday.2024.zip")
        );
        std::fs::write(dir.join("report.zip"), "").unwrap();
        std::fs::write(dir.join("report (2).zip"), "").unwrap();
        assert_eq!(
            archive_path_for(&[dir.join("report.pdf")]).unwrap(),
            dir.join("report (3).zip")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cancel_leaves_no_archive_or_partial_file() {
        let dir = scratch("cancel");
        std::fs::write(dir.join("big.bin"), vec![1u8; 4 * COPY_BUFFER]).unwrap();
        let target = dir.join("big.zip");
        let reads = std::cell::Cell::new(0);
        let result = compress(
            &[dir.join("big.bin")],
            &target,
            &|| reads.get() >= 2,
            &|_, _| reads.set(reads.get() + 1),
        );
        assert_eq!(result.unwrap_err(), ZipError::Cancelled);
        assert!(!target.exists());
        let names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["big.bin"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clashing_names_from_different_folders_both_survive() {
        let dir = scratch("clash");
        for folder in ["one", "two"] {
            std::fs::create_dir(dir.join(folder)).unwrap();
            std::fs::write(dir.join(folder).join("notes.txt"), folder).unwrap();
        }
        let target = dir.join("both.zip");
        compress(
            &[
                dir.join("one").join("notes.txt"),
                dir.join("two").join("notes.txt"),
            ],
            &target,
            &|| false,
            &|_, _| {},
        )
        .unwrap();
        let entries = entries(&target);
        assert_eq!(
            entries,
            [
                ("notes.txt".to_string(), b"one".to_vec()),
                ("notes (2).txt".to_string(), b"two".to_vec()),
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn directory_links_are_left_out() {
        let dir = scratch("links");
        let outside = dir.join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("secret.txt"), "x").unwrap();
        let folder = dir.join("folder");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("kept.txt"), "k").unwrap();
        let junction = folder.join("link");
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&junction)
            .arg(&outside)
            .output()
            .is_ok_and(|output| output.status.success());
        if !made {
            eprintln!("skipping: could not create a junction");
            return;
        }
        let target = dir.join("folder.zip");
        let outcome = compress(
            std::slice::from_ref(&folder),
            &target,
            &|| false,
            &|_, _| {},
        )
        .unwrap();
        assert_eq!(outcome.skipped_links, 1);
        let names: Vec<_> = entries(&target).into_iter().map(|(name, _)| name).collect();
        assert_eq!(names, ["folder/", "folder/kept.txt"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

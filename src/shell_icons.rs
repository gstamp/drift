//! Loads registered Windows file-type icons and descriptions off the UI thread.

use crate::worker::Worker;
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::SystemTime;

/// Upper bound on cached path icons, independent of the byte budget. Each entry
/// is a small PNG, so this mainly guards against huge folders of tiny entries.
const MAX_PATH_ICON_ENTRIES: usize = 8192;

/// Identity of one file's icon. A replaced executable (new modified time or
/// size) produces a new key, so its icon is extracted again.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct PathIconKey {
    pub path: PathBuf,
    pub modified: Option<SystemTime>,
    pub size_bytes: Option<u64>,
}

/// Whether a file name is an executable whose own embedded icon should be shown
/// instead of the generic extension icon.
pub fn is_executable_name(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, extension)| {
        extension.eq_ignore_ascii_case("exe") || extension.eq_ignore_ascii_case("scr")
    })
}

struct CachedIcon<V> {
    value: V,
    bytes: usize,
    stamp: u64,
}

/// Least-recently-used cache for path icons, bounded by total encoded bytes and
/// by entry count. Lookups refresh recency; eviction removes the stalest entry.
pub struct PathIconCache<V> {
    max_bytes: usize,
    resident_bytes: usize,
    clock: u64,
    entries: HashMap<PathIconKey, CachedIcon<V>>,
    by_recency: BTreeMap<u64, PathIconKey>,
}

impl<V: Clone> PathIconCache<V> {
    pub fn new(max_bytes: usize) -> Self {
        Self {
            max_bytes: max_bytes.max(1),
            resident_bytes: 0,
            clock: 0,
            entries: HashMap::new(),
            by_recency: BTreeMap::new(),
        }
    }

    pub fn set_max_bytes(&mut self, max_bytes: usize) {
        self.max_bytes = max_bytes.max(1);
        self.evict_to_budget();
    }

    /// `Some(value)` when the key is cached, including a cached miss (`None`).
    pub fn get(&mut self, key: &PathIconKey) -> Option<V> {
        self.clock = self.clock.wrapping_add(1);
        let stamp = self.clock;
        let entry = self.entries.get_mut(key)?;
        self.by_recency.remove(&entry.stamp);
        entry.stamp = stamp;
        self.by_recency.insert(stamp, key.clone());
        Some(entry.value.clone())
    }

    pub fn insert(&mut self, key: PathIconKey, value: V, bytes: usize) {
        if let Some(previous) = self.entries.remove(&key) {
            self.resident_bytes = self.resident_bytes.saturating_sub(previous.bytes);
            self.by_recency.remove(&previous.stamp);
        }
        self.clock = self.clock.wrapping_add(1);
        let stamp = self.clock;
        self.resident_bytes = self.resident_bytes.saturating_add(bytes);
        self.by_recency.insert(stamp, key.clone());
        self.entries.insert(
            key,
            CachedIcon {
                value,
                bytes,
                stamp,
            },
        );
        self.evict_to_budget();
    }

    fn evict_to_budget(&mut self) {
        while self.entries.len() > 1
            && (self.resident_bytes > self.max_bytes || self.entries.len() > MAX_PATH_ICON_ENTRIES)
        {
            let Some((_, key)) = self.by_recency.pop_first() else {
                break;
            };
            if let Some(removed) = self.entries.remove(&key) {
                self.resident_bytes = self.resident_bytes.saturating_sub(removed.bytes);
            }
        }
    }
}

/// What a shell lookup for one file extension found.
pub struct ShellIconResult {
    pub png: Option<Vec<u8>>,
    pub type_name: Option<String>,
}

/// A worker that looks up file-type icons and descriptions, keyed by extension.
/// It keeps every answer it has found, so an extension is looked up once.
pub fn new_shell_icon_worker() -> Worker<String, String, ShellIconResult> {
    let found = Mutex::new(HashMap::<String, ShellIconResult>::new());
    Worker::new("drift-shell-icons", move |extension: String| {
        let mut found = found.lock().unwrap_or_else(|error| error.into_inner());
        let result = found.entry(extension.clone()).or_insert_with(|| {
            let (png, type_name) = load_shell_info(&extension);
            ShellIconResult { png, type_name }
        });
        ShellIconResult {
            png: result.png.clone(),
            type_name: result.type_name.clone(),
        }
    })
}

#[cfg(windows)]
fn load_shell_info(extension: &str) -> (Option<Vec<u8>>, Option<String>) {
    use std::mem::{size_of, zeroed};
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_NORMAL;
    use windows_sys::Win32::UI::Shell::{
        SHGetFileInfoW, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGFI_TYPENAME,
        SHGFI_USEFILEATTRIBUTES,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::DestroyIcon;

    if extension.is_empty() || extension.chars().count() > 64 {
        return (None, None);
    }

    let probe: Vec<u16> = format!(".{}", extension)
        .encode_utf16()
        .chain([0])
        .collect();
    // SAFETY: SHFILEINFOW is a plain C struct, and an all-zero value is a valid starting point for the API to fill.
    let mut file_info = unsafe { zeroed::<SHFILEINFOW>() };
    // SAFETY: probe is NUL-terminated and lives for the call. file_info is a live out-parameter sized for the API.
    let result = unsafe {
        SHGetFileInfoW(
            probe.as_ptr(),
            FILE_ATTRIBUTE_NORMAL,
            &mut file_info,
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON | SHGFI_TYPENAME | SHGFI_USEFILEATTRIBUTES,
        )
    };
    let type_name_end = file_info
        .szTypeName
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(file_info.szTypeName.len());
    let type_name = String::from_utf16_lossy(&file_info.szTypeName[..type_name_end]);
    let type_name = (!type_name.trim().is_empty() && !type_name.eq_ignore_ascii_case("File"))
        .then_some(type_name);
    if result == 0 || file_info.hIcon.is_null() {
        return (None, type_name);
    }

    let icon = file_info.hIcon;
    // SAFETY: icon is the HICON from SHGetFileInfoW above, which icon_to_png requires. It stays valid until DestroyIcon below.
    let png = unsafe { icon_to_png(icon) };
    // SAFETY: icon is the HICON from SHGetFileInfoW above, owned here and destroyed once.
    unsafe { DestroyIcon(icon) };
    (png, type_name)
}

#[cfg(not(windows))]
fn load_shell_info(_extension: &str) -> (Option<Vec<u8>>, Option<String>) {
    (None, None)
}

/// Icon for a concrete path (as opposed to an extension probe). Used for the
/// resolved target of a shortcut so each link gets its application's icon.
#[cfg(windows)]
pub(crate) fn load_icon_for_path(path: &std::path::Path) -> Option<Vec<u8>> {
    use std::mem::{size_of, zeroed};
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_NORMAL;
    use windows_sys::Win32::UI::Shell::{SHGetFileInfoW, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON};
    use windows_sys::Win32::UI::WindowsAndMessaging::DestroyIcon;

    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: SHFILEINFOW is a plain C struct, and an all-zero value is a valid starting point for the API to fill.
    let mut info = unsafe { zeroed::<SHFILEINFOW>() };
    // SAFETY: wide is NUL-terminated and lives for the call, and info is a live out-parameter sized for the API.
    let result = unsafe {
        SHGetFileInfoW(
            wide.as_ptr(),
            FILE_ATTRIBUTE_NORMAL,
            &mut info,
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON,
        )
    };
    if result == 0 || info.hIcon.is_null() {
        return None;
    }
    let icon = info.hIcon;
    // SAFETY: icon is the HICON from SHGetFileInfoW above, checked non-null. icon_to_png requires a valid HICON.
    let png = unsafe { icon_to_png(icon) };
    // SAFETY: icon is the HICON from SHGetFileInfoW above, owned here and destroyed once.
    unsafe { DestroyIcon(icon) };
    png
}

#[cfg(not(windows))]
pub(crate) fn load_icon_for_path(_path: &std::path::Path) -> Option<Vec<u8>> {
    None
}

#[cfg(windows)]
pub(crate) unsafe fn icon_to_png(
    icon: windows_sys::Win32::UI::WindowsAndMessaging::HICON,
) -> Option<Vec<u8>> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{DrawIconEx, DI_NORMAL};

    const SIZE: i32 = 32;
    let rgba = paint_rgba(SIZE, SIZE, &mut |device_context| {
        DrawIconEx(
            device_context,
            0,
            0,
            icon,
            SIZE,
            SIZE,
            0,
            std::ptr::null_mut(),
            DI_NORMAL,
        ) != 0
    })?;
    encode_png(&rgba, SIZE as u32, SIZE as u32)
}

/// Encodes straight-alpha RGBA pixels as PNG.
pub(crate) fn encode_png(rgba: &[u8], width: u32, height: u32) -> Option<Vec<u8>> {
    use image::codecs::png::PngEncoder;
    use image::{ExtendedColorType, ImageEncoder};

    let mut png = Vec::new();
    PngEncoder::new(&mut png)
        .write_image(rgba, width, height, ExtendedColorType::Rgba8)
        .ok()?;
    Some(png)
}

/// Recovers straight-alpha RGBA from the same surface painted on a black and a
/// white background. Where the two differ, the pixel is partly transparent, so
/// the difference gives its coverage. This works for any GDI output, including
/// owner-drawn menu items that paint their own text and icon.
pub(crate) fn straight_rgba_from_backgrounds(black: &[u8], white: &[u8]) -> Vec<u8> {
    let mut rgba = vec![0; black.len()];
    for (index, out) in rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let offset = index * 4;
        let mut alpha_difference = 0u16;
        for channel in 0..3 {
            let black_value = black[offset + channel] as i16;
            let white_value = white[offset + channel] as i16;
            alpha_difference += (white_value - black_value).clamp(0, 255) as u16;
        }
        let alpha = 255u16.saturating_sub((alpha_difference + 1) / 3) as u8;
        if alpha == 0 {
            continue;
        }
        for (output_channel, input_channel) in [(2, 0), (1, 1), (0, 2)] {
            let premultiplied = black[offset + input_channel] as u32;
            out[output_channel] =
                ((premultiplied * 255 + alpha as u32 / 2) / alpha as u32).min(255) as u8;
        }
        out[3] = alpha;
    }
    rgba
}

/// Runs `draw` on a `width` x `height` top-down 32-bit surface, once over black
/// and once over white, and returns straight-alpha RGBA. `draw` returns `false`
/// when it could not paint, which fails the whole surface.
///
/// # Safety
/// `draw` receives a live device context that is valid only for that call.
#[cfg(windows)]
pub(crate) unsafe fn paint_rgba(
    width: i32,
    height: i32,
    draw: &mut dyn FnMut(windows_sys::Win32::Graphics::Gdi::HDC) -> bool,
) -> Option<Vec<u8>> {
    use std::mem::{size_of, zeroed};
    use std::ptr::null_mut;
    use std::slice;

    use windows_sys::Win32::Graphics::Gdi::{
        CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GdiFlush, SelectObject,
        BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
    };

    if width <= 0 || height <= 0 || width > 1024 || height > 1024 {
        return None;
    }
    let device_context = CreateCompatibleDC(null_mut());
    if device_context.is_null() {
        return None;
    }

    let mut bitmap_info = zeroed::<BITMAPINFO>();
    bitmap_info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
    bitmap_info.bmiHeader.biWidth = width;
    bitmap_info.bmiHeader.biHeight = -height;
    bitmap_info.bmiHeader.biPlanes = 1;
    bitmap_info.bmiHeader.biBitCount = 32;
    bitmap_info.bmiHeader.biCompression = BI_RGB;
    bitmap_info.bmiHeader.biSizeImage = (width * height * 4) as u32;

    let mut pixels = null_mut();
    let bitmap = CreateDIBSection(
        device_context,
        &bitmap_info,
        DIB_RGB_COLORS,
        &mut pixels,
        null_mut(),
        0,
    );
    if bitmap.is_null() || pixels.is_null() {
        if !bitmap.is_null() {
            DeleteObject(bitmap as _);
        }
        DeleteDC(device_context);
        return None;
    }

    let old_object = SelectObject(device_context, bitmap as _);
    if old_object.is_null() || old_object as isize == -1 {
        DeleteObject(bitmap as _);
        DeleteDC(device_context);
        return None;
    }

    let byte_count = (width * height * 4) as usize;
    let buffer = slice::from_raw_parts_mut(pixels.cast::<u8>(), byte_count);
    let mut paint_over = |background: u8| -> Option<Vec<u8>> {
        for pixel in buffer.as_chunks_mut::<4>().0 {
            *pixel = [background, background, background, 255];
        }
        let drawn = draw(device_context);
        GdiFlush();
        drawn.then(|| buffer.to_vec())
    };
    let black = paint_over(0);
    let white = paint_over(255);

    SelectObject(device_context, old_object);
    DeleteObject(bitmap as _);
    DeleteDC(device_context);

    match (black, white) {
        (Some(black), Some(white)) => Some(straight_rgba_from_backgrounds(&black, &white)),
        _ => None,
    }
}

/// Reads a classic menu bitmap (`MENUITEMINFO.hbmpItem`) as PNG. A bitmap with no
/// alpha channel is shown opaque.
///
/// # Safety
/// `bitmap` must be a live GDI bitmap handle owned by the caller.
#[cfg(windows)]
pub(crate) unsafe fn bitmap_to_png(
    bitmap: windows_sys::Win32::Graphics::Gdi::HBITMAP,
) -> Option<Vec<u8>> {
    use std::mem::{size_of, zeroed};
    use std::ptr::null_mut;

    use windows_sys::Win32::Graphics::Gdi::{
        CreateCompatibleDC, DeleteDC, GetDIBits, GetObjectW, BITMAP, BITMAPINFO, BITMAPINFOHEADER,
        BI_RGB, DIB_RGB_COLORS,
    };

    let mut info = zeroed::<BITMAP>();
    if GetObjectW(
        bitmap as _,
        size_of::<BITMAP>() as i32,
        &mut info as *mut BITMAP as _,
    ) == 0
    {
        return None;
    }
    let (width, height) = (info.bmWidth, info.bmHeight.abs());
    if width <= 0 || height <= 0 || width > 512 || height > 512 {
        return None;
    }

    let mut bitmap_info = zeroed::<BITMAPINFO>();
    bitmap_info.bmiHeader = BITMAPINFOHEADER {
        biSize: size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: width,
        biHeight: -height,
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB,
        ..zeroed()
    };
    let device_context = CreateCompatibleDC(null_mut());
    if device_context.is_null() {
        return None;
    }
    let mut rgba = vec![0u8; (width * height * 4) as usize];
    let rows = GetDIBits(
        device_context,
        bitmap,
        0,
        height as u32,
        rgba.as_mut_ptr().cast(),
        &mut bitmap_info,
        DIB_RGB_COLORS,
    );
    DeleteDC(device_context);
    if rows == 0 {
        return None;
    }
    if rgba.as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 0) {
        for pixel in rgba.as_chunks_mut::<4>().0.iter_mut() {
            pixel[3] = 255;
        }
    }
    encode_png(&rgba, width as u32, height as u32)
}

#[cfg(all(test, windows))]
mod native_tests {
    use super::*;

    #[test]
    fn executable_icon_comes_from_the_file_not_the_extension() {
        let system_root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
        let notepad = PathBuf::from(system_root)
            .join("System32")
            .join("notepad.exe");
        let embedded = load_icon_for_path(&notepad).expect("notepad.exe has an icon");
        let generic = load_shell_info(".exe").0.expect("generic .exe icon");
        assert_ne!(embedded, generic, "notepad should show its own icon");
    }

    #[test]
    fn missing_executable_has_no_icon() {
        let missing = PathBuf::from("C:\\drift-no-such-folder\\missing.exe");
        assert!(load_icon_for_path(&missing).is_none());
    }
}

#[cfg(test)]
mod cache_tests {
    use super::*;

    fn key(name: &str, modified_secs: u64, size: u64) -> PathIconKey {
        PathIconKey {
            path: PathBuf::from(name),
            modified: Some(SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(modified_secs)),
            size_bytes: Some(size),
        }
    }

    #[test]
    fn executable_names_are_matched_by_extension_only() {
        assert!(is_executable_name("setup.exe"));
        assert!(is_executable_name("SETUP.EXE"));
        assert!(is_executable_name("saver.scr"));
        assert!(!is_executable_name("exe"));
        assert!(!is_executable_name("notes.exe.txt"));
        assert!(!is_executable_name("archive.zip"));
    }

    #[test]
    fn changed_file_identity_is_a_different_key() {
        let mut cache = PathIconCache::new(1024);
        cache.insert(key("app.exe", 10, 100), Some(1u8), 4);
        assert_eq!(cache.get(&key("app.exe", 10, 100)), Some(Some(1)));
        assert_eq!(cache.get(&key("app.exe", 11, 100)), None);
        assert_eq!(cache.get(&key("app.exe", 10, 101)), None);
    }

    #[test]
    fn byte_budget_evicts_least_recently_used_first() {
        let mut cache = PathIconCache::new(10);
        cache.insert(key("a.exe", 1, 1), Some(1u8), 4);
        cache.insert(key("b.exe", 1, 1), Some(2u8), 4);
        // Touch `a` so `b` becomes the stalest entry.
        assert_eq!(cache.get(&key("a.exe", 1, 1)), Some(Some(1)));
        cache.insert(key("c.exe", 1, 1), Some(3u8), 4);
        assert_eq!(cache.get(&key("b.exe", 1, 1)), None);
        assert_eq!(cache.get(&key("a.exe", 1, 1)), Some(Some(1)));
        assert_eq!(cache.get(&key("c.exe", 1, 1)), Some(Some(3)));
    }

    #[test]
    fn reinserting_a_key_replaces_its_bytes() {
        let mut cache = PathIconCache::new(8);
        cache.insert(key("a.exe", 1, 1), Some(1u8), 6);
        cache.insert(key("a.exe", 1, 1), Some(2u8), 2);
        cache.insert(key("b.exe", 1, 1), Some(3u8), 6);
        // 2 + 6 = 8 fits the budget, so nothing was evicted.
        assert_eq!(cache.get(&key("a.exe", 1, 1)), Some(Some(2)));
        assert_eq!(cache.get(&key("b.exe", 1, 1)), Some(Some(3)));
    }

    #[test]
    fn cached_misses_are_remembered() {
        let mut cache: PathIconCache<Option<u8>> = PathIconCache::new(16);
        cache.insert(key("broken.exe", 1, 1), None, 0);
        assert_eq!(cache.get(&key("broken.exe", 1, 1)), Some(None));
    }
}

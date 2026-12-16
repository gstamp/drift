//! Windows shell bitmaps used by the preview pane.
//!
//! Document previews come from the Windows shell, which renders a
//! thumbnail of the first page for formats with a registered provider (PDF,
//! and Office or OpenDocument types when their applications are installed) and
//! returns the file's large icon when no provider is registered. Requests run
//! on the preview worker, which enters one single-threaded apartment for every
//! shell call it makes.

use std::path::Path;

/// Which shell bitmap to request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ShellImageKind {
    /// Document content only; no icon fallback.
    Thumbnail,
    /// The file's large icon only.
    #[allow(dead_code)]
    Icon,
}

/// One bitmap produced by the shell, already encoded as an RGBA PNG.
pub struct ShellImage {
    pub png: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// Render `path` through the shell at roughly `size` pixels per side.
///
/// Returns `None` when the shell has nothing to offer for this file, which is
/// the normal outcome for formats without a registered provider.
pub fn load(path: &Path, size: u32, kind: ShellImageKind) -> Option<ShellImage> {
    platform::load(path, size, kind)
}

/// Render a PDF's first page `width` pixels wide with the Windows PDF
/// renderer (`Windows.Data.Pdf`). Shell thumbnail providers often cap their
/// output at 256 pixels, which is too small for the preview pane.
///
/// Returns `None` when the file cannot be rendered (for example, a
/// password-protected PDF), so the caller can fall back to the shell.
pub fn render_pdf_page(path: &Path, width: u32) -> Option<ShellImage> {
    platform::render_pdf_page(path, width)
}

#[cfg(windows)]
mod platform {
    use std::mem::{size_of, zeroed};
    use std::path::Path;
    use std::ptr::null_mut;

    use image::codecs::png::PngEncoder;
    use image::{ExtendedColorType, ImageEncoder as _};
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
    use windows::Win32::Foundation::SIZE;
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
    use windows::Win32::UI::Shell::{
        IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_BIGGERSIZEOK, SIIGBF_ICONONLY,
        SIIGBF_THUMBNAILONLY,
    };
    use windows_sys::Win32::Graphics::Gdi::{
        CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetObjectW, BITMAP, BITMAPINFO,
        BI_RGB, DIB_RGB_COLORS,
    };

    use super::{ShellImage, ShellImageKind};

    thread_local! {
        /// Shell providers need COM, and the preview worker keeps whichever
        /// apartment it entered for the life of the thread.
        static APARTMENT_READY: bool = {
            // SAFETY: CoInitializeEx takes no pointers. The result is read on the next lines. The apartment is kept for the life of the thread and is never uninitialized here.
            let result = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            // A thread that already entered a different apartment can still
            // serve shell requests, and must not be uninitialized.
            !result.is_err() || result == RPC_E_CHANGED_MODE
        };
    }

    pub(super) fn load(path: &Path, size: u32, kind: ShellImageKind) -> Option<ShellImage> {
        if !APARTMENT_READY.with(|ready| *ready) {
            return None;
        }
        let wide = wide_path(path);
        let factory: IShellItemImageFactory =
            // SAFETY: wide is NUL-terminated and lives for the call. The returned factory is checked with .ok() before use.
            unsafe { SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None) }.ok()?;
        let flags = match kind {
            ShellImageKind::Thumbnail => SIIGBF_THUMBNAILONLY | SIIGBF_BIGGERSIZEOK,
            ShellImageKind::Icon => SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK,
        };
        // SAFETY: factory is a live COM interface from SHCreateItemFromParsingName above, and the size and flags are passed by value.
        let bitmap = unsafe {
            factory.GetImage(
                SIZE {
                    cx: size as i32,
                    cy: size as i32,
                },
                flags,
            )
        }
        .ok()?;
        if bitmap.0.is_null() {
            return None;
        }

        // SAFETY: bitmap.0 is the HBITMAP from GetImage, checked non-null above. bitmap_rgba requires a valid HBITMAP.
        let decoded = unsafe { bitmap_rgba(bitmap.0) };
        // SAFETY: bitmap.0 is the HBITMAP from GetImage, owned here and deleted once after its pixels are read.
        unsafe { DeleteObject(bitmap.0) };
        let (rgba, width, height) = decoded?;
        let mut png = Vec::new();
        PngEncoder::new(&mut png)
            .write_image(&rgba, width, height, ExtendedColorType::Rgba8)
            .ok()?;
        Some(ShellImage { png, width, height })
    }

    pub(super) fn render_pdf_page(path: &Path, width: u32) -> Option<ShellImage> {
        use windows::core::HSTRING;
        use windows::Data::Pdf::{PdfDocument, PdfPageRenderOptions};
        use windows::Storage::StorageFile;
        use windows::Storage::Streams::{DataReader, InMemoryRandomAccessStream};

        if !APARTMENT_READY.with(|ready| *ready) {
            return None;
        }
        let file = StorageFile::GetFileFromPathAsync(&HSTRING::from(path.as_os_str()))
            .ok()?
            .get()
            .ok()?;
        let document = PdfDocument::LoadFromFileAsync(&file).ok()?.get().ok()?;
        if document.PageCount().ok()? == 0 {
            return None;
        }
        let page = document.GetPage(0).ok()?;
        let options = PdfPageRenderOptions::new().ok()?;
        options.SetDestinationWidth(width).ok()?;
        // The default encoder is PNG.
        let stream = InMemoryRandomAccessStream::new().ok()?;
        page.RenderWithOptionsToStreamAsync(&stream, &options)
            .ok()?
            .get()
            .ok()?;
        let size = u32::try_from(stream.Size().ok()?).ok()?;
        let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0).ok()?).ok()?;
        reader.LoadAsync(size).ok()?.get().ok()?;
        let mut png = vec![0u8; size as usize];
        reader.ReadBytes(&mut png).ok()?;
        let (width, height) = png_dimensions(&png)?;
        Some(ShellImage { png, width, height })
    }

    /// Width and height from a PNG's IHDR chunk.
    fn png_dimensions(png: &[u8]) -> Option<(u32, u32)> {
        if png.len() < 24 || &png[12..16] != b"IHDR" {
            return None;
        }
        let width = u32::from_be_bytes(png[16..20].try_into().ok()?);
        let height = u32::from_be_bytes(png[20..24].try_into().ok()?);
        Some((width, height))
    }

    fn wide_path(path: &Path) -> Vec<u16> {
        use std::os::windows::ffi::OsStrExt as _;

        path.as_os_str().encode_wide().chain([0]).collect()
    }

    /// Copy a shell bitmap into straight RGBA8 pixels.
    unsafe fn bitmap_rgba(
        bitmap: windows_sys::Win32::Graphics::Gdi::HBITMAP,
    ) -> Option<(Vec<u8>, u32, u32)> {
        let mut header = zeroed::<BITMAP>();
        if GetObjectW(
            bitmap,
            size_of::<BITMAP>() as i32,
            (&mut header as *mut BITMAP).cast(),
        ) == 0
        {
            return None;
        }
        let width = header.bmWidth.max(1) as u32;
        let height = header.bmHeight.unsigned_abs().max(1);

        let device_context = CreateCompatibleDC(null_mut());
        if device_context.is_null() {
            return None;
        }
        let mut info = zeroed::<BITMAPINFO>();
        info.bmiHeader.biSize =
            size_of::<windows_sys::Win32::Graphics::Gdi::BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = width as i32;
        // A negative height asks for top-down rows that match PNG order.
        info.bmiHeader.biHeight = -(height as i32);
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        info.bmiHeader.biCompression = BI_RGB;

        let mut pixels = vec![0u8; width as usize * height as usize * 4];
        let copied = GetDIBits(
            device_context,
            bitmap,
            0,
            height,
            pixels.as_mut_ptr().cast(),
            &mut info,
            DIB_RGB_COLORS,
        );
        DeleteDC(device_context);
        if copied == 0 {
            return None;
        }

        // 24-bit and paletted shell bitmaps carry no alpha channel at all.
        let has_alpha = header.bmBitsPixel == 32;
        to_rgba(&mut pixels, has_alpha);
        Some((pixels, width, height))
    }

    /// Rewrite 32-bit BGRA rows in place as RGBA, un-premultiplying shell
    /// alpha when the provider used it and treating alpha-free output as
    /// opaque.
    fn to_rgba(pixels: &mut [u8], has_alpha: bool) {
        let opaque = !has_alpha || pixels.as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 0);
        for pixel in pixels.as_chunks_mut::<4>().0 {
            let blue = pixel[0];
            let alpha = pixel[3];
            pixel[0] = pixel[2];
            pixel[2] = blue;
            if opaque {
                pixel[3] = 255;
                continue;
            }
            // Premultiplied pixels never exceed their own alpha value.
            if alpha != 0 && alpha != 255 && pixel[0].max(pixel[1]).max(pixel[2]) <= alpha {
                let alpha = u32::from(alpha);
                for channel in &mut pixel[..3] {
                    *channel = ((u32::from(*channel) * 255 + alpha / 2) / alpha).min(255) as u8;
                }
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::to_rgba;

        #[test]
        fn premultiplied_shell_pixels_become_straight_rgba() {
            let mut pixels = vec![64, 32, 16, 128];
            to_rgba(&mut pixels, true);
            assert_eq!(pixels, vec![32, 64, 128, 128]);
        }

        #[test]
        fn alpha_free_bitmaps_are_forced_opaque_and_swapped() {
            let mut pixels = vec![16, 32, 48, 0];
            to_rgba(&mut pixels, true);
            assert_eq!(pixels, vec![48, 32, 16, 255]);

            let mut pixels = vec![16, 32, 48, 255];
            to_rgba(&mut pixels, false);
            assert_eq!(pixels, vec![48, 32, 16, 255]);
        }

        #[test]
        fn straight_alpha_pixels_are_left_alone() {
            let mut pixels = vec![200, 10, 5, 128];
            to_rgba(&mut pixels, true);
            assert_eq!(pixels, vec![5, 10, 200, 128]);
        }
    }
}

#[cfg(not(windows))]
mod platform {
    use std::path::Path;

    use super::{ShellImage, ShellImageKind};

    pub(super) fn load(_path: &Path, _size: u32, _kind: ShellImageKind) -> Option<ShellImage> {
        None
    }

    pub(super) fn render_pdf_page(_path: &Path, _width: u32) -> Option<ShellImage> {
        None
    }
}

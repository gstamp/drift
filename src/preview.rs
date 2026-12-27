//! Bounded file previews used by the preview pane.
//!
//! Parsing and file IO run on a single worker so rapidly moving through a file
//! list cannot start an unbounded number of PDF or document parsers.
//!
//! Text and code files are read directly. Document formats ask the Windows
//! shell for a rendered first page, and fall
//! back to extracting readable text when no shell provider is registered.
//! Everything else falls back to the file's large shell icon.

use crate::portable_devices::PortableBackend;
use crate::shell_previews::{self, ShellImageKind};
use crate::worker::Worker;
use gpui_kit::{Image, ImageFormat};
use image::ImageDecoder as _;
use std::fs::File;
use std::io::{BufRead, Cursor, Read, Seek, Take, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Why preview failed. The message is the text the UI shows, kept as written.
impl From<crate::archives::ArchiveError> for PreviewError {
    fn from(error: crate::archives::ArchiveError) -> Self {
        PreviewError::failed(error.message())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct PreviewError {
    pub kind: PreviewErrorKind,
    message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum PreviewErrorKind {
    /// The operation failed, or the platform or a helper reported an error.
    Failed,
}

impl PreviewError {
    pub fn new(kind: PreviewErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    pub fn failed(message: impl Into<String>) -> Self {
        Self::new(PreviewErrorKind::Failed, message)
    }

    /// The user-facing text.
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl From<String> for PreviewError {
    fn from(message: String) -> Self {
        Self::failed(message)
    }
}

impl From<&str> for PreviewError {
    fn from(message: &str) -> Self {
        Self::failed(message)
    }
}

const MAX_TEXT_BYTES: usize = 1_048_576;
const MAX_PORTABLE_IMAGE_BYTES: usize = 32 * 1_048_576;
const MAX_DOCX_XML_BYTES: usize = 8 * 1_048_576;
const MAX_PDF_BYTES: u64 = 128 * 1_048_576;
const MAX_LINES: usize = 800;
const MAX_LINE_CHARS: usize = 1_200;
const MAX_PREVIEW_CHARS: usize = 120_000;
const MAX_PDF_TEXT_BYTES: usize = 512 * 1_024;
const MAX_IMAGE_PREVIEW_DIMENSION: u32 = 4096;
const IMAGE_PREVIEW_DIMENSION_BUCKET: u32 = 256;
const SHELL_PAGE_SIZE: u32 = 512;
/// Pixel width of a rendered PDF page. Sharp in a wide preview pane at 150%
/// scaling, at about 9 MB decoded for a portrait page.
const PDF_PAGE_WIDTH: u32 = 1280;
const SHELL_ICON_SIZE: u32 = 256;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ImageTarget {
    pub width: u32,
    pub height: u32,
}

impl ImageTarget {
    pub fn from_bounds(width: f32, height: f32, scale_factor: f32) -> Self {
        Self {
            width: image_target_dimension(width, scale_factor),
            height: image_target_dimension(height, scale_factor),
        }
    }
}

fn image_target_dimension(logical_pixels: f32, scale_factor: f32) -> u32 {
    let pixels = (logical_pixels.max(1.0) * scale_factor.max(1.0)).ceil() as u32;
    let bucketed = pixels.saturating_add(IMAGE_PREVIEW_DIMENSION_BUCKET - 1)
        / IMAGE_PREVIEW_DIMENSION_BUCKET
        * IMAGE_PREVIEW_DIMENSION_BUCKET;
    bucketed.clamp(IMAGE_PREVIEW_DIMENSION_BUCKET, MAX_IMAGE_PREVIEW_DIMENSION)
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum PreviewSource {
    Filesystem(PathBuf),
    Portable(crate::portable_devices::PortableItemRef),
}

impl PreviewSource {
    pub fn filesystem_path(&self) -> Option<&Path> {
        match self {
            Self::Filesystem(path) => Some(path),
            Self::Portable(_) => None,
        }
    }

    pub fn portable_device_id(&self) -> Option<&str> {
        match self {
            Self::Filesystem(_) => None,
            Self::Portable(target) => Some(&target.device_id),
        }
    }
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct PreviewKey {
    pub source: PreviewSource,
    /// Image requests vary with pane dimensions; text and shell previews do not.
    pub image_target: Option<ImageTarget>,
}

#[derive(Clone, Debug)]
pub struct PreviewContent {
    pub label: String,
    pub text: gpui_kit::SharedString,
    pub is_code: bool,
    pub is_markdown: bool,
    pub syntax_lines: Option<Vec<Vec<crate::syntax_highlight::TokenSpan>>>,
    pub truncated: bool,
    pub image: Option<Arc<Image>>,
    /// Dimensions after applying the file's stored orientation.
    pub image_size: Option<(u32, u32)>,
}

/// The preview worker runs only the newest queued request. Rapid selection
/// changes therefore do not create a queue of expensive document parses, and an
/// already-running parse is allowed to finish.
pub type PreviewWorker =
    Worker<PreviewKey, (PreviewKey, String), Result<PreviewContent, PreviewError>>;

pub fn new_preview_worker(devices: Arc<dyn PortableBackend>) -> PreviewWorker {
    preview_worker_with(move |key, name| load_for_request(devices.as_ref(), key, name))
}

/// Shown when a loader panics. The worker thread survives, so later previews still load.
pub(crate) const PREVIEW_PANIC_MESSAGE: &str =
    "Preview failed: the previewer stopped unexpectedly.";

/// Builds the preview worker around `load`. A panic in `load` settles the key
/// with an error, so the pane shows a message rather than waiting forever.
fn preview_worker_with(
    load: impl Fn(PreviewKey, &str) -> Result<PreviewContent, PreviewError> + Send + Sync + 'static,
) -> PreviewWorker {
    PreviewWorker::coalescing("drift-preview", move |(key, name): (PreviewKey, String)| {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| load(key, &name)))
            .unwrap_or_else(|_| Err(PreviewError::failed(PREVIEW_PANIC_MESSAGE)))
    })
}

fn load_for_request(
    devices: &dyn PortableBackend,
    key: PreviewKey,
    name: &str,
) -> Result<PreviewContent, PreviewError> {
    match &key.source {
        PreviewSource::Filesystem(path) if crate::archives::is_member(path) => {
            load_archive_member_preview(path, name, key.image_target)
        }
        PreviewSource::Filesystem(path) => match key.image_target {
            Some(target) => load_sized_image_preview(path, target),
            None => load_preview(path, name),
        },
        PreviewSource::Portable(target) => {
            let is_image = key.image_target.is_some();
            if is_image {
                crate::portable_devices::read_preview_bytes(
                    devices,
                    target,
                    MAX_PORTABLE_IMAGE_BYTES,
                    true,
                )
                .map_err(|error| PreviewError::failed(error.message))
                .and_then(|(bytes, truncated)| {
                    load_portable_preview(name, &bytes, truncated, key.image_target)
                })
            } else {
                match classify(name) {
                    Some(FileType::Text | FileType::Markdown | FileType::Code(_)) => {
                        crate::portable_devices::read_preview_bytes(
                            devices,
                            target,
                            MAX_TEXT_BYTES,
                            false,
                        )
                        .map_err(|error| PreviewError::failed(error.message))
                        .and_then(|(bytes, truncated)| {
                            load_portable_preview(name, &bytes, truncated, None)
                        })
                    }
                    Some(FileType::Pdf | FileType::Docx | FileType::Document) => {
                        load_portable_document(devices, target, name)
                    }
                    None => Err(PORTABLE_UNSUPPORTED.into()),
                }
            }
        }
    }
}

/// Whether a file type has a built-in preview renderer.
pub fn supports(name: &str) -> bool {
    classify(name).is_some()
}

/// Whether the inspector reads this name directly as text, which is what
/// carries its reading controls — wrap, whitespace, line numbers, and filter.
/// Markdown previews render formatted content, and document pages, file icons
/// and images have no text surface, so they get no reading controls even when
/// a document falls back to extracted text.
pub fn supports_text(name: &str) -> bool {
    matches!(classify(name), Some(FileType::Text | FileType::Code(_)))
}

/// These static formats can be resized for an inspector viewport without
/// dropping animated frames or relying on a platform-specific decoder.
pub fn supports_sized_image(name: &str) -> bool {
    matches!(
        name.rsplit('.')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str(),
        "jpg" | "jpeg" | "png" | "bmp" | "tif" | "tiff" | "ico" | "pbm" | "pgm" | "ppm"
    )
}

fn load_sized_image_preview(
    path: &Path,
    target: ImageTarget,
) -> Result<PreviewContent, PreviewError> {
    let reader = image::ImageReader::open(path)
        .map_err(|error| format!("Could not read this image: {error}"))?
        .with_guessed_format()
        .map_err(|error| format!("Could not identify this image: {error}"))?;
    load_sized_image_preview_from_reader(reader, target, Some(path))
}

fn load_sized_image_preview_bytes(
    bytes: &[u8],
    target: ImageTarget,
) -> Result<PreviewContent, PreviewError> {
    let reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|error| format!("Could not identify this image: {error}"))?;
    load_sized_image_preview_from_reader(reader, target, None)
}

fn load_sized_image_preview_from_reader<R: BufRead + Seek>(
    reader: image::ImageReader<R>,
    target: ImageTarget,
    shell_thumbnail_path: Option<&Path>,
) -> Result<PreviewContent, PreviewError> {
    let mut decoder = reader
        .into_decoder()
        .map_err(|error| format!("Could not decode this image: {error}"))?;
    let orientation = decoder
        .orientation()
        .map_err(|error| format!("Could not read image orientation: {error}"))?;
    let (source_width, source_height) = decoder.dimensions();
    let source_dimensions = if matches!(orientation.to_exif(), 5..=8) {
        (source_height, source_width)
    } else {
        (source_width, source_height)
    };

    // Full-resolution decode followed by a Lanczos resize can dominate the
    // selection latency for camera images. Ask Windows for its cached,
    // display-sized thumbnail before falling back to that more expensive path.
    if let Some(path) = shell_thumbnail_path.filter(|_| {
        source_dimensions.0 > target.width.saturating_mul(2)
            || source_dimensions.1 > target.height.saturating_mul(2)
    }) {
        if let Some(image) = shell_previews::load(
            path,
            target.width.max(target.height),
            ShellImageKind::Thumbnail,
        ) {
            return Ok(shell_image_content_with_dimensions(
                "Image preview",
                image,
                source_dimensions,
            ));
        }
    }

    let mut decoded = image::DynamicImage::from_decoder(decoder)
        .map_err(|error| format!("Could not decode this image: {error}"))?;
    decoded.apply_orientation(orientation);

    let (width, height) = image::GenericImageView::dimensions(&decoded);
    let resized = if width > target.width || height > target.height {
        decoded.resize(
            target.width,
            target.height,
            image::imageops::FilterType::Lanczos3,
        )
    } else {
        decoded
    };
    let mut png = Cursor::new(Vec::new());
    resized
        .write_to(&mut png, image::ImageFormat::Png)
        .map_err(|error| format!("Could not prepare this image preview: {error}"))?;

    Ok(PreviewContent {
        label: "Image preview".to_string(),
        text: gpui_kit::SharedString::default(),
        is_code: false,
        is_markdown: false,
        syntax_lines: None,
        truncated: false,
        image: Some(Arc::new(Image::from_bytes(
            ImageFormat::Png,
            png.into_inner(),
        ))),
        image_size: Some((width, height)),
    })
}

fn load_preview(path: &Path, name: &str) -> Result<PreviewContent, PreviewError> {
    if crate::archives::is_archive_name(name) && crate::archives::is_location(path) {
        if let Ok(content) = load_archive_summary(path) {
            return Ok(content);
        }
    }
    let file_type = classify(name);
    // Documents the shell knows how to render show their first page, which is
    // as the inspector preview.
    let page_label = match file_type {
        Some(FileType::Pdf) => Some("PDF · first page"),
        Some(FileType::Docx) => Some("Word document · first page"),
        Some(FileType::Document) => Some("First page preview"),
        _ => None,
    };
    if matches!(file_type, Some(FileType::Pdf)) {
        if let Some(image) = shell_previews::render_pdf_page(path, PDF_PAGE_WIDTH) {
            return Ok(shell_image_content("PDF · first page", image));
        }
    }
    if let Some(label) = page_label {
        if let Some(content) = load_shell_page(path, label) {
            return Ok(content);
        }
    }
    match file_type {
        Some(FileType::Text) => load_text(path, None, "Text document"),
        Some(FileType::Markdown) => load_markdown(path),
        Some(FileType::Code(language)) => {
            load_text(path, Some(language), &format!("Source code · {language}"))
        }
        // Drift reads what it can when the shell has no provider for the format.
        Some(FileType::Pdf) => load_pdf_text(path),
        Some(FileType::Docx) => load_docx_text(path),
        // Everything else shows the file's large shell icon.
        Some(FileType::Document) | None => load_shell_icon(path),
    }
}

/// Said for a phone's or a server's file that Drift can't preview in place.
const PORTABLE_UNSUPPORTED: &str =
    "This file type can't be previewed from here yet. Copy it to the PC to open it.";

const MAX_PORTABLE_DOCUMENT_BYTES: usize = 128 * 1_048_576;

/// Stage a server or device document in the temporary preview cache so the
/// existing PDF, DOCX and shell-rendered preview paths can read it by path.
fn load_portable_document(
    devices: &dyn PortableBackend,
    target: &crate::portable_devices::PortableItemRef,
    name: &str,
) -> Result<PreviewContent, PreviewError> {
    let max_bytes = match classify(name) {
        Some(FileType::Pdf) => MAX_PDF_BYTES.min(MAX_PORTABLE_DOCUMENT_BYTES as u64) as usize,
        Some(FileType::Docx | FileType::Document) => MAX_PORTABLE_DOCUMENT_BYTES,
        _ => return Err(PORTABLE_UNSUPPORTED.into()),
    };
    let (bytes, truncated) =
        crate::portable_devices::read_preview_bytes(devices, target, max_bytes, false)
            .map_err(|error| PreviewError::failed(error.message))?;
    if truncated {
        return Err(format!(
            "This document is too large to preview from here (maximum {} MB).",
            max_bytes / 1_048_576
        )
        .into());
    }
    let staged = write_portable_preview_file(name, &bytes)?;
    load_preview(&staged.path, name)
}

struct PreviewTempFile {
    path: PathBuf,
}

impl Drop for PreviewTempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn portable_preview_cache_root() -> PathBuf {
    std::env::temp_dir()
        .join("Drift")
        .join("portable-preview-cache")
}

/// Remove stale staging copies left by an earlier run that crashed or lost
/// a worker mid-preview.
pub fn cleanup_cache() {
    const MAX_AGE: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);
    let Ok(entries) = std::fs::read_dir(portable_preview_cache_root()) else {
        return;
    };
    for entry in entries.flatten() {
        let old = entry
            .metadata()
            .and_then(|metadata| metadata.modified())
            .ok()
            .and_then(|modified| modified.elapsed().ok())
            .is_some_and(|age| age > MAX_AGE);
        if old {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

fn write_portable_preview_file(name: &str, bytes: &[u8]) -> Result<PreviewTempFile, PreviewError> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let extension = name
        .rsplit_once('.')
        .map(|(_, extension)| extension)
        .filter(|extension| {
            !extension.is_empty()
                && extension.len() <= 16
                && extension
                    .chars()
                    .all(|character| character.is_ascii_alphanumeric())
        })
        .unwrap_or("bin");
    let folder = portable_preview_cache_root();
    std::fs::create_dir_all(&folder)
        .map_err(|error| format!("Could not prepare a preview copy: {error}"))?;
    let path = folder.join(format!(
        "preview-{}-{}.{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed),
        extension
    ));
    std::fs::write(&path, bytes)
        .map_err(|error| format!("Could not prepare a preview copy: {error}"))?;
    Ok(PreviewTempFile { path })
}

fn load_portable_preview(
    name: &str,
    bytes: &[u8],
    truncated: bool,
    image_target: Option<ImageTarget>,
) -> Result<PreviewContent, PreviewError> {
    if let Some(target) = image_target {
        if truncated {
            return Err("This image is too large to preview from here (maximum 32 MB).".into());
        }
        return load_sized_image_preview_bytes(bytes, target);
    }

    match classify(name) {
        Some(FileType::Text) => load_text_bytes(bytes, truncated, None, "Text document"),
        Some(FileType::Markdown) => load_markdown_bytes(bytes, truncated),
        Some(FileType::Code(language)) => load_text_bytes(
            bytes,
            truncated,
            Some(language),
            &format!("Source code · {language}"),
        ),
        Some(FileType::Pdf | FileType::Docx | FileType::Document) | None => {
            Err(PORTABLE_UNSUPPORTED.into())
        }
    }
}

/// Files inside an archive have no path other programs can open. Text and
/// images are read straight from the archive; shell-rendered previews use a
/// cached extracted copy.
fn load_archive_member_preview(
    path: &Path,
    name: &str,
    image_target: Option<ImageTarget>,
) -> Result<PreviewContent, PreviewError> {
    /// Larger files show their type icon instead of being extracted.
    const MAX_EXTRACT_FOR_PREVIEW: u64 = 64 * 1_048_576;

    if crate::archives::is_archive_name(name) {
        return load_archive_summary(path);
    }
    if image_target.is_some() || crate::is_image_name(name) {
        let (bytes, truncated) = crate::archives::read_bytes(path, MAX_PORTABLE_IMAGE_BYTES)?;
        if truncated {
            return Err(
                "This image is too large to preview from inside an archive (maximum 32 MB).".into(),
            );
        }
        if let Some(target) = image_target.filter(|_| supports_sized_image(name)) {
            return load_sized_image_preview_bytes(&bytes, target);
        }
        let format = match name
            .rsplit('.')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str()
        {
            "gif" => ImageFormat::Gif,
            "webp" => ImageFormat::Webp,
            "svg" => ImageFormat::Svg,
            "bmp" => ImageFormat::Bmp,
            "tif" | "tiff" => ImageFormat::Tiff,
            "jpg" | "jpeg" => ImageFormat::Jpeg,
            _ => ImageFormat::Png,
        };
        let size = image::load_from_memory(&bytes)
            .ok()
            .map(|image| image::GenericImageView::dimensions(&image));
        return Ok(PreviewContent {
            label: "Image preview".to_string(),
            text: gpui_kit::SharedString::default(),
            is_code: false,
            is_markdown: false,
            syntax_lines: None,
            truncated: false,
            image: Some(Arc::new(Image::from_bytes(format, bytes))),
            image_size: size,
        });
    }
    match classify(name) {
        Some(FileType::Text | FileType::Markdown | FileType::Code(_)) => {
            let (bytes, truncated) = crate::archives::read_bytes(path, MAX_TEXT_BYTES)?;
            load_portable_preview(name, &bytes, truncated, None)
        }
        _ => {
            let small_enough = crate::archives::member_size(path)
                .is_none_or(|size| size <= MAX_EXTRACT_FOR_PREVIEW);
            if small_enough {
                let extracted = crate::archives::materialize(path)?;
                load_preview(&extracted, name)
            } else {
                Err("This file is too large to preview from inside an archive.".into())
            }
        }
    }
}

/// A text card describing an archive's contents.
fn load_archive_summary(path: &Path) -> Result<PreviewContent, PreviewError> {
    const MAX_LISTED: usize = 200;
    let summary = crate::archives::summary(path)?;
    let (size, _) = crate::fs::format_size(summary.bytes);
    let (compressed, _) = crate::fs::format_size(summary.compressed_bytes);
    let mut text = format!(
        "{} {}, {} {}\n{size} uncompressed, {compressed} compressed",
        summary.files,
        if summary.files == 1 { "file" } else { "files" },
        summary.folders,
        if summary.folders == 1 {
            "folder"
        } else {
            "folders"
        },
    );
    if summary.bytes > 0 && summary.compressed_bytes < summary.bytes {
        let saved = 100 - (summary.compressed_bytes.saturating_mul(100) / summary.bytes);
        text.push_str(&format!(" ({saved}% smaller)"));
    }
    if summary.encrypted > 0 {
        text.push_str(&format!(
            "\n{} encrypted {} cannot be previewed or extracted",
            summary.encrypted,
            if summary.encrypted == 1 {
                "file"
            } else {
                "files"
            }
        ));
    }
    if summary.skipped_unsafe > 0 {
        text.push_str(&format!(
            "\n{} {} with unsafe names hidden",
            summary.skipped_unsafe,
            if summary.skipped_unsafe == 1 {
                "entry"
            } else {
                "entries"
            }
        ));
    }
    text.push_str("\n\n");
    for (name, is_folder) in summary.top_level.iter().take(MAX_LISTED) {
        text.push_str(name);
        if *is_folder {
            text.push('\\');
        }
        text.push('\n');
    }
    if summary.top_level.len() > MAX_LISTED {
        text.push_str(&format!(
            "… {} more\n",
            summary.top_level.len() - MAX_LISTED
        ));
    }
    Ok(PreviewContent {
        label: "Zip archive".to_string(),
        text: text.into(),
        is_code: false,
        is_markdown: false,
        syntax_lines: None,
        truncated: false,
        image: None,
        image_size: None,
    })
}

#[derive(Clone, Copy)]
enum FileType {
    Text,
    Markdown,
    Code(&'static str),
    Pdf,
    Docx,
    /// Formats the shell renders as a page image but that Drift cannot read.
    Document,
}

fn classify(name: &str) -> Option<FileType> {
    let base = name.rsplit(['\\', '/']).next().unwrap_or(name);
    let lower = base.to_ascii_lowercase();
    match lower.as_str() {
        "dockerfile" => return Some(FileType::Code("Dockerfile")),
        "makefile" | "gnumakefile" => return Some(FileType::Code("Makefile")),
        "cmakelists.txt" => return Some(FileType::Code("CMake")),
        "justfile" | "rakefile" => return Some(FileType::Code("Build script")),
        "readme" | "license" | "copying" | "notice" | "authors" | "contributors" | "changelog"
        | "todo" => return Some(FileType::Text),
        ".env" | ".gitignore" | ".gitattributes" | ".editorconfig" | ".npmrc" => {
            return Some(FileType::Code("Configuration"));
        }
        ".bashrc" | ".zshrc" | ".profile" | ".bash_profile" => {
            return Some(FileType::Code("Shell"))
        }
        ".npmignore" | ".gitmodules" | ".gitconfig" => {
            return Some(FileType::Code("Configuration"))
        }
        _ => {}
    }
    if lower.starts_with(".env.") {
        return Some(FileType::Code("Configuration"));
    }

    let extension = lower.rsplit('.').next().unwrap_or("");
    Some(match extension {
        "pdf" => FileType::Pdf,
        "docx" => FileType::Docx,
        "doc" | "docm" | "dot" | "dotx" | "dotm" | "xls" | "xlsx" | "xlsm" | "xlsb" | "xlt"
        | "xltx" | "ppt" | "pptx" | "pptm" | "pps" | "ppsx" | "pot" | "potx" | "odt" | "ott"
        | "ods" | "ots" | "odp" | "otp" => FileType::Document,
        "txt" | "text" | "log" | "out" | "err" | "rst" | "tex" | "adoc" | "rtf" | "bib" => {
            FileType::Text
        }
        "md" | "markdown" => FileType::Markdown,
        "rs" => FileType::Code("Rust"),
        "toml" => FileType::Code("TOML"),
        "json" | "jsonc" | "json5" | "jsonl" | "ndjson" => FileType::Code("JSON"),
        "yaml" | "yml" => FileType::Code("YAML"),
        "cfg" | "ini" | "conf" | "config" | "properties" | "hcl" | "tf" | "tfvars" => {
            FileType::Code("Configuration")
        }
        "xml" | "xsd" | "xsl" | "xslt" | "svg" | "plist" => FileType::Code("XML"),
        "html" | "htm" | "xhtml" => FileType::Code("HTML"),
        "css" | "scss" | "sass" | "less" => FileType::Code("CSS"),
        "js" | "jsx" | "mjs" | "cjs" => FileType::Code("JavaScript"),
        "ts" | "tsx" | "mts" | "cts" => FileType::Code("TypeScript"),
        "py" | "pyw" | "pyi" => FileType::Code("Python"),
        "go" => FileType::Code("Go"),
        "java" => FileType::Code("Java"),
        "kt" | "kts" => FileType::Code("Kotlin"),
        "scala" | "sc" => FileType::Code("Scala"),
        "swift" => FileType::Code("Swift"),
        "c" | "h" => FileType::Code("C"),
        "cc" | "cpp" | "cxx" | "hpp" | "hh" | "hxx" => FileType::Code("C++"),
        "cs" => FileType::Code("C#"),
        "fs" | "fsx" | "fsi" => FileType::Code("F#"),
        "php" => FileType::Code("PHP"),
        "rb" | "rake" | "gemspec" => FileType::Code("Ruby"),
        "sh" | "bash" | "zsh" | "fish" => FileType::Code("Shell"),
        "ps1" | "psm1" | "psd1" => FileType::Code("PowerShell"),
        "bat" | "cmd" => FileType::Code("Batch"),
        "sql" => FileType::Code("SQL"),
        "graphql" | "gql" => FileType::Code("GraphQL"),
        "r" => FileType::Code("R"),
        "lua" => FileType::Code("Lua"),
        "pl" | "pm" => FileType::Code("Perl"),
        "vb" | "vbs" => FileType::Code("Visual Basic"),
        "asm" | "s" => FileType::Code("Assembly"),
        "dart" => FileType::Code("Dart"),
        "zig" => FileType::Code("Zig"),
        "nim" => FileType::Code("Nim"),
        "ex" | "exs" => FileType::Code("Elixir"),
        "erl" | "hrl" => FileType::Code("Erlang"),
        "hs" | "lhs" => FileType::Code("Haskell"),
        "clj" | "cljs" | "cljc" | "edn" => FileType::Code("Clojure"),
        "ml" | "mli" => FileType::Code("OCaml"),
        "groovy" | "gradle" => FileType::Code("Groovy"),
        "jl" => FileType::Code("Julia"),
        "rkt" => FileType::Code("Racket"),
        "tcl" => FileType::Code("Tcl"),
        "vim" => FileType::Code("Vim script"),
        "pas" | "pp" => FileType::Code("Pascal"),
        "sol" => FileType::Code("Solidity"),
        "proto" => FileType::Code("Protocol Buffers"),
        "cmake" => FileType::Code("CMake"),
        "mk" | "mak" => FileType::Code("Makefile"),
        "nix" => FileType::Code("Nix"),
        "elm" => FileType::Code("Elm"),
        "vue" => FileType::Code("Vue"),
        "svelte" => FileType::Code("Svelte"),
        "astro" => FileType::Code("Astro"),
        "dockerignore" | "gitignore" | "env" | "lock" => FileType::Code("Configuration"),
        "diff" | "patch" => FileType::Code("Diff"),
        "srt" | "vtt" => FileType::Text,
        "csv" | "tsv" => FileType::Text,
        _ => return None,
    })
}

fn load_text(
    path: &Path,
    syntax_language: Option<&'static str>,
    label: &str,
) -> Result<PreviewContent, PreviewError> {
    let (bytes, file_truncated) = read_limited(path, MAX_TEXT_BYTES)
        .map_err(|error| format!("Could not read this file: {error}"))?;
    load_text_bytes(&bytes, file_truncated, syntax_language, label)
}

fn load_text_bytes(
    bytes: &[u8],
    file_truncated: bool,
    syntax_language: Option<&'static str>,
    label: &str,
) -> Result<PreviewContent, PreviewError> {
    let text = decode_text_bytes(bytes)?;
    let format = syntax_language.map_or(TextFormat::Plain, TextFormat::Code);
    Ok(make_content(label, text, format, file_truncated))
}

fn load_markdown(path: &Path) -> Result<PreviewContent, PreviewError> {
    let (bytes, file_truncated) = read_limited(path, MAX_TEXT_BYTES)
        .map_err(|error| format!("Could not read this file: {error}"))?;
    load_markdown_bytes(&bytes, file_truncated)
}

fn load_markdown_bytes(bytes: &[u8], file_truncated: bool) -> Result<PreviewContent, PreviewError> {
    let text = decode_text_bytes(bytes)?;
    Ok(make_content(
        "Markdown",
        text,
        TextFormat::Markdown,
        file_truncated,
    ))
}

fn decode_text_bytes(bytes: &[u8]) -> Result<String, PreviewError> {
    let utf16 = bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]);
    if !utf16 && bytes.contains(&0) {
        return Err("This file contains binary data and cannot be shown as text.".into());
    }
    Ok(decode_text(bytes))
}

/// A rendered first page from the shell, when a provider is registered for
/// this format.
fn load_shell_page(path: &Path, label: &str) -> Option<PreviewContent> {
    let image = shell_previews::load(path, SHELL_PAGE_SIZE, ShellImageKind::Thumbnail)?;
    Some(shell_image_content(label, image))
}

/// The file's large icon, used when there is no page or text preview.
fn load_shell_icon(path: &Path) -> Result<PreviewContent, PreviewError> {
    match shell_previews::load(path, SHELL_ICON_SIZE, ShellImageKind::Icon) {
        Some(image) => Ok(shell_image_content(
            "No preview available · file icon",
            image,
        )),
        None => Err("No preview is available for this file type.".into()),
    }
}

fn shell_image_content(label: &str, image: shell_previews::ShellImage) -> PreviewContent {
    let dimensions = (image.width, image.height);
    shell_image_content_with_dimensions(label, image, dimensions)
}

fn shell_image_content_with_dimensions(
    label: &str,
    image: shell_previews::ShellImage,
    dimensions: (u32, u32),
) -> PreviewContent {
    PreviewContent {
        label: label.to_string(),
        text: gpui_kit::SharedString::default(),
        is_code: false,
        is_markdown: false,
        syntax_lines: None,
        truncated: false,
        image: Some(Arc::new(Image::from_bytes(ImageFormat::Png, image.png))),
        image_size: Some(dimensions),
    }
}

fn load_docx_text(path: &Path) -> Result<PreviewContent, PreviewError> {
    let metadata =
        std::fs::metadata(path).map_err(|error| format!("Could not read this file: {error}"))?;
    if metadata.len() > 128 * 1_048_576 {
        return Err("This Word document is too large to preview (maximum 128 MB).".into());
    }

    let file =
        File::open(path).map_err(|error| format!("Could not open this Word document: {error}"))?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|error| format!("This is not a readable DOCX document: {error}"))?;
    let document_xml = archive
        .by_name("word/document.xml")
        .map_err(|_| "This Word document has no readable document body.".to_string())?;
    let (bytes, file_truncated) = read_entry_limited(document_xml, MAX_DOCX_XML_BYTES)
        .map_err(|error| format!("Could not read the Word document body: {error}"))?;
    if file_truncated {
        return Err("The Word document body is too large to preview (maximum 8 MB).".into());
    }
    let xml = String::from_utf8_lossy(&bytes);
    let document = roxmltree::Document::parse(&xml)
        .map_err(|error| format!("Could not parse the Word document body: {error}"))?;

    let mut text = String::new();
    for paragraph in document
        .descendants()
        .filter(|node| node.is_element() && node.tag_name().name() == "p")
    {
        for node in paragraph.descendants().filter(|node| node.is_element()) {
            match node.tag_name().name() {
                "t" => text.push_str(node.text().unwrap_or("")),
                "tab" => text.push('\t'),
                "br" | "cr" => text.push('\n'),
                _ => {}
            }
        }
        text.push('\n');
    }

    if text.trim().is_empty() {
        return Err("This Word document contains no readable text.".into());
    }
    Ok(make_content(
        "Word document · extracted text",
        text,
        TextFormat::Plain,
        file_truncated,
    ))
}

fn load_pdf_text(path: &Path) -> Result<PreviewContent, PreviewError> {
    let metadata = std::fs::metadata(path)
        .map_err(|error| PreviewError::failed(format!("Could not read this file: {error}")))?;
    if metadata.len() > MAX_PDF_BYTES {
        return Err("This PDF is too large to preview (maximum 128 MB).".into());
    }

    let parsed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(
        || -> Result<PreviewContent, PreviewError> {
            let document = pdf_extract::Document::load(path).map_err(|error| {
                PreviewError::failed(format!("Could not open this PDF: {error}"))
            })?;
            if document.is_encrypted() {
                return Err("This PDF is password protected.".into());
            }
            let pages = document.get_pages();
            let Some(page_number) = pages.keys().next().copied() else {
                return Err("This PDF does not contain any pages.".into());
            };

            let mut text = CappedTextWriter::new(MAX_PDF_TEXT_BYTES);
            let page_result;
            {
                let mut output = pdf_extract::PlainTextOutput::new(&mut text as &mut dyn Write);
                page_result = pdf_extract::output_doc_page(&document, &mut output, page_number);
            }
            let (text, output_truncated) = text.into_text();
            if let Err(error) = page_result {
                if !output_truncated {
                    return Err(PreviewError::failed(format!(
                        "Could not extract PDF text: {error}"
                    )));
                }
            }
            let mut text = text;
            if text.trim().is_empty() {
                text = "No selectable text was found on the first page. This may be a scanned or image-only PDF.".to_string();
            }
            Ok(make_content(
                &format!("PDF · page {page_number} of {} · text preview", pages.len()),
                text,
                TextFormat::Plain,
                output_truncated,
            ))
        },
    ));

    match parsed {
        Ok(result) => result,
        Err(_) => Err("This PDF could not be decoded.".into()),
    }
}

fn read_limited(path: &Path, max_bytes: usize) -> std::io::Result<(Vec<u8>, bool)> {
    let file = File::open(path)?;
    read_from_limited(file, max_bytes)
}

fn read_entry_limited<R: Read>(reader: R, max_bytes: usize) -> std::io::Result<(Vec<u8>, bool)> {
    read_from_limited(reader, max_bytes)
}

fn read_from_limited<R: Read>(reader: R, max_bytes: usize) -> std::io::Result<(Vec<u8>, bool)> {
    let mut bytes = Vec::with_capacity(max_bytes.min(64 * 1024));
    let mut limited: Take<R> = reader.take((max_bytes + 1) as u64);
    limited.read_to_end(&mut bytes)?;
    let truncated = bytes.len() > max_bytes;
    bytes.truncate(max_bytes);
    Ok((bytes, truncated))
}

struct CappedTextWriter {
    bytes: Vec<u8>,
    max_bytes: usize,
    truncated: bool,
}

impl CappedTextWriter {
    fn new(max_bytes: usize) -> Self {
        Self {
            bytes: Vec::with_capacity(max_bytes.min(16 * 1024)),
            max_bytes,
            truncated: false,
        }
    }

    fn into_text(self) -> (String, bool) {
        (
            String::from_utf8_lossy(&self.bytes).into_owned(),
            self.truncated,
        )
    }
}

impl Write for CappedTextWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let remaining = self.max_bytes.saturating_sub(self.bytes.len());
        let written = bytes.len().min(remaining);
        self.bytes.extend_from_slice(&bytes[..written]);
        self.truncated |= written < bytes.len();
        Ok(written)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn decode_text(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xff, 0xfe]) {
        return decode_utf16(&bytes[2..], true);
    }
    if bytes.starts_with(&[0xfe, 0xff]) {
        return decode_utf16(&bytes[2..], false);
    }
    String::from_utf8_lossy(bytes).into_owned()
}

fn decode_utf16(bytes: &[u8], little_endian: bool) -> String {
    let units = bytes.as_chunks::<2>().0.iter().map(|pair| {
        if little_endian {
            u16::from_le_bytes([pair[0], pair[1]])
        } else {
            u16::from_be_bytes([pair[0], pair[1]])
        }
    });
    std::char::decode_utf16(units)
        .map(|result| result.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}

#[derive(Clone, Copy)]
enum TextFormat {
    Plain,
    Code(&'static str),
    Markdown,
}

fn make_content(
    label: &str,
    text: String,
    format: TextFormat,
    mut truncated: bool,
) -> PreviewContent {
    let mut output = String::with_capacity(text.len().min(MAX_PREVIEW_CHARS));
    let mut line_count = 0;
    let mut display_chars = 0;
    for (index, line) in text.lines().enumerate() {
        if index >= MAX_LINES || display_chars >= MAX_PREVIEW_CHARS {
            truncated = true;
            break;
        }
        if index > 0 {
            output.push('\n');
        }
        let remaining_chars = MAX_PREVIEW_CHARS - display_chars;
        let mut chars = line.chars();
        let shortened: String = chars
            .by_ref()
            .take(MAX_LINE_CHARS.min(remaining_chars))
            .collect();
        let line_truncated = chars.next().is_some();
        display_chars += shortened.chars().count();
        output.push_str(&shortened);
        if line_truncated {
            output.push('…');
            truncated = true;
        }
        line_count += 1;
    }
    if line_count == 0 {
        output.push_str("(empty file)");
    }
    if truncated {
        output.push_str("\n\n… Preview limited to keep large files responsive.");
    }

    let (syntax_lines, is_code, is_markdown) = match format {
        TextFormat::Plain => (None, false, false),
        TextFormat::Code(language) => (
            Some(crate::syntax_highlight::highlight_text(&output, language)),
            true,
            false,
        ),
        TextFormat::Markdown => (None, false, true),
    };

    PreviewContent {
        label: label.to_string(),
        text: output.into(),
        is_code,
        is_markdown,
        syntax_lines,
        truncated,
        image: None,
        image_size: None,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        classify, image_target_dimension, load_docx_text, load_pdf_text, load_portable_preview,
        load_preview, load_sized_image_preview, supports, supports_text, FileType, ImageTarget,
        MAX_TEXT_BYTES,
    };
    use super::{preview_worker_with, PreviewKey, PreviewSource, PREVIEW_PANIC_MESSAGE};
    use image::{DynamicImage, GenericImageView as _};
    use std::io::{Cursor, Write as _};
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn a_panicking_loader_settles_the_key_with_an_error() {
        let mut worker = preview_worker_with(|key, _name| match &key.source {
            PreviewSource::Filesystem(path) if path.ends_with("boom.txt") => {
                panic!("loader crashed")
            }
            _ => Err("fine".into()),
        });
        let key = PreviewKey {
            source: PreviewSource::Filesystem("C:/x/boom.txt".into()),
            image_target: None,
        };
        assert!(worker.request(key.clone(), (key.clone(), "boom.txt".into())));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let mut settled = Vec::new();
        while settled.is_empty() && std::time::Instant::now() < deadline {
            settled = worker.drain();
            std::thread::yield_now();
        }
        let (settled_key, result) = settled.pop().expect("the panicking request settles");
        assert_eq!(settled_key, key);
        assert_eq!(result.unwrap_err().message(), PREVIEW_PANIC_MESSAGE);
        assert!(!worker.is_pending(&key));

        // The thread survived the panic, so the next request still runs.
        let next = PreviewKey {
            source: PreviewSource::Filesystem("C:/x/ok.txt".into()),
            image_target: None,
        };
        assert!(worker.request(next.clone(), (next.clone(), "ok.txt".into())));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let mut settled = Vec::new();
        while settled.is_empty() && std::time::Instant::now() < deadline {
            settled = worker.drain();
            std::thread::yield_now();
        }
        assert_eq!(settled.pop().unwrap().1.unwrap_err().message(), "fine");
    }

    fn temp_path(extension: &str) -> crate::test_support::TestPath {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        crate::test_support::TestPath::new(std::env::temp_dir().join(format!(
            "drift-preview-fixture-{}-{unique}.{extension}",
            std::process::id()
        )))
    }

    #[test]
    fn image_targets_are_bucketed_and_stay_inside_decoder_limits() {
        assert_eq!(image_target_dimension(1.0, 1.0), 256);
        assert_eq!(image_target_dimension(513.0, 1.0), 768);
        assert_eq!(image_target_dimension(10_000.0, 2.0), 4096);
        assert_eq!(
            ImageTarget::from_bounds(200.0, 100.0, 2.0),
            ImageTarget {
                width: 512,
                height: 256
            }
        );
    }

    #[test]
    fn sized_jpeg_preview_applies_exif_orientation_before_resizing() {
        let mut encoded = Cursor::new(Vec::new());
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut encoded, 90)
            .encode_image(&DynamicImage::new_rgb8(640, 320))
            .unwrap();
        let mut jpeg = encoded.into_inner();

        // A single little-endian EXIF orientation entry (tag 0x0112 = 6).
        let exif = [
            b'E', b'x', b'i', b'f', 0, 0, b'I', b'I', 42, 0, 8, 0, 0, 0, 1, 0, 0x12, 0x01, 3, 0, 1,
            0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0,
        ];
        let segment_length = (exif.len() as u16 + 2).to_be_bytes();
        let mut segment = vec![0xff, 0xe1, segment_length[0], segment_length[1]];
        segment.extend_from_slice(&exif);
        jpeg.splice(2..2, segment);

        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = crate::test_support::TestPath::new(std::env::temp_dir().join(format!(
            "drift-preview-orientation-{}-{unique}.jpg",
            std::process::id()
        )));
        std::fs::write(&path, jpeg).unwrap();
        let content = load_sized_image_preview(
            &path,
            ImageTarget {
                width: 512,
                height: 512,
            },
        )
        .unwrap();

        assert_eq!(content.image_size, Some((320, 640)));
        let bytes = &content.image.as_ref().unwrap().bytes;
        let decoded = image::load_from_memory(bytes).unwrap();
        assert_eq!(decoded.dimensions(), (256, 512));
    }

    #[test]
    fn portable_document_preview_stages_server_bytes_for_existing_renderers() {
        let mock = crate::portable_devices::mock::MockBackend::nextcloud();
        let storage = mock.storage_root();
        let mut docx = Cursor::new(Vec::new());
        {
            let mut archive = zip::ZipWriter::new(&mut docx);
            archive
                .start_file(
                    "word/document.xml",
                    zip::write::SimpleFileOptions::default(),
                )
                .unwrap();
            archive
                .write_all(
                    br#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>
<w:p><w:r><w:t>Server document preview</w:t></w:r></w:p>
</w:body></w:document>"#,
                )
                .unwrap();
            archive.finish().unwrap();
        }
        let report = mock.file(&storage, "report.docx", docx.get_ref());
        let devices: std::sync::Arc<dyn crate::portable_devices::PortableBackend> =
            std::sync::Arc::new(mock.clone());
        let content = super::load_for_request(
            devices.as_ref(),
            PreviewKey {
                source: PreviewSource::Portable(report),
                image_target: None,
            },
            "report.docx",
        )
        .unwrap();
        assert!(content.text.contains("Server document preview"));

        let content_stream = b"BT /F1 12 Tf 72 720 Td (Server PDF text) Tj ET\n";
        let objects = [
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>".to_vec(),
            b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
            format!(
                "<< /Length {} >>\nstream\n{}endstream",
                content_stream.len(),
                std::str::from_utf8(content_stream).unwrap()
            )
            .into_bytes(),
        ];
        let mut pdf = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::with_capacity(objects.len());
        for (index, object) in objects.iter().enumerate() {
            offsets.push(pdf.len());
            pdf.extend_from_slice(format!("{} 0 obj\n", index + 1).as_bytes());
            pdf.extend_from_slice(object);
            pdf.extend_from_slice(b"\nendobj\n");
        }
        let xref_offset = pdf.len();
        pdf.extend_from_slice(format!("xref\n0 {}\n", objects.len() + 1).as_bytes());
        pdf.extend_from_slice(b"0000000000 65535 f \n");
        for offset in offsets {
            pdf.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        pdf.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_offset}\n%%EOF\n",
                objects.len() + 1
            )
            .as_bytes(),
        );
        let pdf_file = mock.file(&storage, "report.pdf", &pdf);
        let pdf_content = super::load_for_request(
            devices.as_ref(),
            PreviewKey {
                source: PreviewSource::Portable(pdf_file),
                image_target: None,
            },
            "report.pdf",
        )
        .unwrap();
        assert!(
            pdf_content.image.is_some() || pdf_content.text.contains("Server PDF text"),
            "server PDFs use the same rendered page or text fallback as local PDFs"
        );
    }

    #[test]
    fn portable_document_staging_file_is_removed_when_dropped() {
        let staged = super::write_portable_preview_file("report.pdf", b"pdf").unwrap();
        let path = staged.path.clone();
        assert!(path.exists());
        drop(staged);
        assert!(
            !path.exists(),
            "dropping the preview guard removes the staged copy"
        );
    }

    #[test]
    fn portable_image_preview_decodes_resource_bytes_and_rejects_truncated_reads() {
        let mut encoded = Cursor::new(Vec::new());
        DynamicImage::new_rgb8(64, 32)
            .write_to(&mut encoded, image::ImageFormat::Png)
            .unwrap();
        let target = ImageTarget {
            width: 32,
            height: 32,
        };

        let content =
            load_portable_preview("achievements.png", encoded.get_ref(), false, Some(target))
                .unwrap();
        assert_eq!(content.image_size, Some((64, 32)));
        assert_eq!(
            image::load_from_memory(&content.image.unwrap().bytes)
                .unwrap()
                .dimensions(),
            (32, 16)
        );
        assert!(
            load_portable_preview("achievements.png", &[], true, Some(target))
                .unwrap_err()
                .message()
                .contains("maximum 32 MB")
        );
    }

    #[test]
    fn document_formats_use_page_previews_and_text_formats_keep_text_controls() {
        for name in [
            "report.pdf",
            "report.docx",
            "ledger.xlsx",
            "deck.pptx",
            "notes.odt",
            "old.doc",
        ] {
            assert!(supports(name), "{name} should have a preview");
            assert!(!supports_text(name), "{name} shows a page, not text");
        }

        for name in ["notes.txt", "main.rs", "legacy.rtf", "extra.lua"] {
            assert!(supports_text(name), "{name} should preview as text");
        }

        assert!(supports("readme.md"));
        assert!(
            !supports_text("readme.md"),
            "markdown renders formatted content instead of raw text controls"
        );
        assert!(matches!(classify("readme.md"), Some(FileType::Markdown)));
        assert!(matches!(classify("legacy.rtf"), Some(FileType::Text)));
        assert!(matches!(classify("ledger.xlsx"), Some(FileType::Document)));
        assert!(!supports("archive.zip"));
        assert!(!supports_text("photo.png"));
    }

    #[test]
    fn markdown_preview_keeps_source_for_rendered_markdown() {
        let path = temp_path("md");
        std::fs::write(
            &path,
            "# Title\n\nSome **bold** text.\n\n- one\n- two\n\n```rust\nfn main() {}\n```\n",
        )
        .unwrap();
        let content = load_preview(&path, "README.md").unwrap();
        assert!(content.is_markdown);
        assert!(!content.is_code);
        assert!(content.syntax_lines.is_none());
        assert_eq!(content.label, "Markdown");
        assert!(content.text.contains("# Title"));
        assert!(content.text.contains("**bold**"));
        let cloned = content.clone();
        assert_eq!(
            cloned.text.as_ptr(),
            content.text.as_ptr(),
            "cached preview clones share their text without copying"
        );

        let portable =
            load_portable_preview("notes.markdown", b"## Heading\n", false, None).unwrap();
        assert!(portable.is_markdown);
        assert_eq!(portable.text, "## Heading");
    }

    #[test]
    fn text_preview_decodes_utf16_and_bounds_invalid_large_input() {
        let utf16_path = temp_path("txt");
        let mut utf16 = vec![0xff, 0xfe];
        for unit in "first line\nsecond line".encode_utf16() {
            utf16.extend_from_slice(&unit.to_le_bytes());
        }
        std::fs::write(&utf16_path, utf16).unwrap();
        let decoded = load_preview(&utf16_path, "notes.txt").unwrap();
        assert!(decoded.text.contains("first line\nsecond line"));

        let large_path = temp_path("txt");
        let mut large = vec![0xff; MAX_TEXT_BYTES + 8];
        // A NUL-free invalid UTF-8 stream should be rendered lossily rather
        // than mistaken for binary, while the input and displayed line stay
        // within their documented preview caps.
        large.fill(0xff);
        std::fs::write(&large_path, large).unwrap();
        let bounded = load_preview(&large_path, "large.txt").unwrap();
        assert!(bounded.truncated);
        assert!(bounded.text.starts_with('\u{fffd}'));
        assert!(bounded.text.contains("Preview limited"));
        assert!(bounded.text.chars().count() < 2_000);
    }

    #[test]
    fn code_preview_carries_highlighting_for_the_detected_language() {
        let path = temp_path("rs");
        std::fs::write(&path, "fn main() { let answer = 42; }\n").unwrap();
        let content = load_preview(&path, "sample.rs").unwrap();

        assert!(content.is_code);
        assert!(content.label.ends_with("Rust"));
        assert_eq!(content.syntax_lines.as_ref().unwrap().len(), 1);

        let text_path = temp_path("txt");
        std::fs::write(&text_path, "plain text").unwrap();
        let text = load_preview(&text_path, "notes.txt").unwrap();
        assert!(!text.is_code);
        assert!(text.syntax_lines.is_none());
    }

    #[test]
    fn docx_preview_extracts_multiple_paragraphs_and_breaks() {
        let path = temp_path("docx");
        let file = std::fs::File::create(&path).unwrap();
        let mut archive = zip::ZipWriter::new(file);
        archive
            .start_file(
                "word/document.xml",
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
        archive
            .write_all(
                br#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>
<w:p><w:r><w:t>First paragraph</w:t></w:r></w:p>
<w:p><w:r><w:t>Second</w:t><w:tab/><w:t>paragraph</w:t><w:br/><w:t>continued</w:t></w:r></w:p>
</w:body></w:document>"#,
            )
            .unwrap();
        archive.finish().unwrap();

        let content = load_docx_text(&path).unwrap();
        assert!(content.text.contains("First paragraph"));
        assert!(content.text.contains("Second\tparagraph\ncontinued"));
        assert!(content.text.contains("First paragraph\n"));
    }

    #[test]
    fn pdf_preview_extracts_text_from_a_minimal_valid_document() {
        let path = temp_path("pdf");
        let content_stream = b"BT /F1 12 Tf 72 720 Td (Selectable preview text) Tj ET\n";
        let objects = [
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>".to_vec(),
            b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
            format!(
                "<< /Length {} >>\nstream\n{}endstream",
                content_stream.len(),
                std::str::from_utf8(content_stream).unwrap()
            )
            .into_bytes(),
        ];
        let mut pdf = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::with_capacity(objects.len());
        for (index, object) in objects.iter().enumerate() {
            offsets.push(pdf.len());
            pdf.extend_from_slice(format!("{} 0 obj\n", index + 1).as_bytes());
            pdf.extend_from_slice(object);
            pdf.extend_from_slice(b"\nendobj\n");
        }
        let xref_offset = pdf.len();
        pdf.extend_from_slice(format!("xref\n0 {}\n", objects.len() + 1).as_bytes());
        pdf.extend_from_slice(b"0000000000 65535 f \n");
        for offset in offsets {
            pdf.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        pdf.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_offset}\n%%EOF\n",
                objects.len() + 1
            )
            .as_bytes(),
        );
        std::fs::write(&path, pdf).unwrap();

        let content = load_pdf_text(&path).unwrap();
        assert!(content.text.contains("Selectable preview text"));
        assert!(content.label.contains("page 1 of 1"));

        // The preview pane shows the page itself, rendered large enough to
        // fill a wide pane. Shell thumbnail providers stop at 256 pixels.
        #[cfg(windows)]
        {
            let page = load_preview(&path, "minimal.pdf").unwrap();
            assert_eq!(page.label, "PDF · first page");
            assert!(page.image.is_some());
            // US Letter is 612 x 792 points.
            assert_eq!(page.image_size, Some((super::PDF_PAGE_WIDTH, 1656)));
        }
    }
}

//! Image dimensions for the Photos timeline.
//!
//! Rows are justified from each photo's natural aspect ratio. Reading that from
//! decoded thumbnails made the timeline reflow as thumbnails arrived, so the
//! dimensions are instead read from the image header on a small worker pool
//! and cached here. The layout only emits a day once all its photo dimensions
//! are known, so rows above it never move.

use crate::worker::Worker;
use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

const WORKER_THREADS: usize = 6;
const MAX_ENTRIES: usize = 20_000;
/// EXIF APP1 segments are commonly 30-60 KB on phone photos.
const MAX_EXIF_READ: usize = 70_000;

/// What the layout knows about one photo's aspect ratio right now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum PhotoAspect {
    /// Dimensions have not been read yet; do not lay this photo out yet.
    Pending,
    /// Width divided by height.
    Known(f32),
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct PhotoDimensionsKey {
    path: PathBuf,
    modified: Option<SystemTime>,
    size_bytes: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum State {
    Pending,
    Known(f32),
    Unknown,
}

struct Entry {
    modified: Option<SystemTime>,
    size_bytes: Option<u64>,
    state: State,
    /// A header read is queued for this exact path and metadata.
    queued: bool,
}

impl Entry {
    fn matches(&self, modified: Option<SystemTime>, size_bytes: Option<u64>) -> bool {
        self.modified == modified && self.size_bytes == size_bytes
    }
}

pub(crate) struct PhotoDimensions {
    worker: Option<Worker<PhotoDimensionsKey, PhotoDimensionsKey, Option<(u32, u32)>>>,
    entries: HashMap<PathBuf, Entry>,
    order: VecDeque<PathBuf>,
}

impl PhotoDimensions {
    pub(crate) fn new() -> Self {
        Self {
            worker: None,
            entries: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    /// Return the aspect if known, otherwise queue a header read and return
    /// `Pending`. Failures settle as a square so the day is not blocked.
    pub(crate) fn aspect_or_request(
        &mut self,
        path: &Path,
        modified: Option<SystemTime>,
        size_bytes: Option<u64>,
    ) -> PhotoAspect {
        if let Some(entry) = self.entries.get(path) {
            if entry.matches(modified, size_bytes) {
                return match entry.state {
                    State::Pending => {
                        if !entry.queued {
                            let queued = self.queue(path, modified, size_bytes);
                            if let Some(entry) = self.entries.get_mut(path) {
                                entry.queued = queued;
                            }
                        }
                        PhotoAspect::Pending
                    }
                    State::Known(aspect) => PhotoAspect::Known(aspect),
                    State::Unknown => PhotoAspect::Known(1.0),
                };
            }
        }
        let queued = self.queue(path, modified, size_bytes);
        self.insert(
            path,
            Entry {
                modified,
                size_bytes,
                state: State::Pending,
                queued,
            },
        );
        PhotoAspect::Pending
    }

    /// Like `aspect_or_request` without queueing work, for read-only layout
    /// passes such as reveal-scroll geometry.
    pub(crate) fn peek_aspect(
        &self,
        path: &Path,
        modified: Option<SystemTime>,
        size_bytes: Option<u64>,
    ) -> PhotoAspect {
        match self.entries.get(path) {
            Some(entry) if entry.matches(modified, size_bytes) => match entry.state {
                State::Known(aspect) => PhotoAspect::Known(aspect),
                State::Unknown => PhotoAspect::Known(1.0),
                State::Pending => PhotoAspect::Pending,
            },
            _ => PhotoAspect::Pending,
        }
    }

    /// Read finished header results. Returns true when any layout-affecting
    /// aspect changed.
    pub(crate) fn poll(&mut self) -> bool {
        let mut changed = false;
        if let Some(worker) = self.worker.as_mut() {
            for (key, result) in worker.drain() {
                let Some(entry) = self.entries.get_mut(&key.path) else {
                    continue;
                };
                if !entry.matches(key.modified, key.size_bytes) || entry.state != State::Pending {
                    continue;
                }
                entry.state = match result {
                    Some((width, height)) if width > 0 && height > 0 => {
                        State::Known(width as f32 / height as f32)
                    }
                    _ => State::Unknown,
                };
                changed = true;
            }
        }
        if changed {
            self.evict();
        }
        changed
    }

    fn worker(
        &mut self,
    ) -> &mut Worker<PhotoDimensionsKey, PhotoDimensionsKey, Option<(u32, u32)>> {
        self.worker.get_or_insert_with(|| {
            Worker::pooled(
                "drift-photo-dimensions",
                WORKER_THREADS,
                |key: PhotoDimensionsKey| read_dimensions(&key.path),
            )
        })
    }

    fn queue(
        &mut self,
        path: &Path,
        modified: Option<SystemTime>,
        size_bytes: Option<u64>,
    ) -> bool {
        let key = PhotoDimensionsKey {
            path: path.to_path_buf(),
            modified,
            size_bytes,
        };
        let worker = self.worker();
        if worker.is_pending(&key) {
            return true;
        }
        // The queue is unbounded for this pooled worker; a failed push leaves
        // the entry unqueued and the next render asks again.
        worker.request(key.clone(), key)
    }

    fn insert(&mut self, path: &Path, entry: Entry) {
        if !self.entries.contains_key(path) {
            self.order.push_back(path.to_path_buf());
        }
        self.entries.insert(path.to_path_buf(), entry);
        self.evict();
    }

    /// Drop the oldest settled entries until the cache is back under its cap.
    /// Pending entries rotate to the back instead of being dropped, so their
    /// in-flight results still land; once they settle `poll` evicts them.
    fn evict(&mut self) {
        let mut attempts = self.order.len();
        while self.entries.len() > MAX_ENTRIES && attempts > 0 {
            attempts -= 1;
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            match self.entries.get(&oldest) {
                Some(entry) if entry.state != State::Pending => {
                    self.entries.remove(&oldest);
                }
                Some(_) => self.order.push_back(oldest),
                None => {}
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Header parsing
// ---------------------------------------------------------------------------

fn read_dimensions(path: &Path) -> Option<(u32, u32)> {
    let mut file = File::open(path).ok()?;
    dimensions_from(&mut file)
}

fn dimensions_from<R: Read + Seek>(reader: &mut R) -> Option<(u32, u32)> {
    let mut head = [0u8; 32];
    let read = read_up_to(reader, &mut head)?;
    if read < 10 {
        return None;
    }
    if head[..8] == [137, 80, 78, 71, 13, 10, 26, 10] {
        return png_dimensions(reader, &head[..read]);
    }
    if &head[..6] == b"GIF87a" || &head[..6] == b"GIF89a" {
        let width = u16::from_le_bytes([head[6], head[7]]) as u32;
        let height = u16::from_le_bytes([head[8], head[9]]) as u32;
        return valid_dimensions(width, height);
    }
    if &head[..2] == b"BM" {
        let bmp = bmp_dimensions(reader)?;
        return valid_dimensions(bmp.0, bmp.1);
    }
    if &head[..4] == b"RIFF" && &head[8..12] == b"WEBP" {
        return webp_dimensions(reader, &head[..read]);
    }
    if &head[..2] == b"II" || &head[..2] == b"MM" {
        return tiff_dimensions(reader);
    }
    if head.get(4..8) == Some(b"ftyp") {
        return heif_dimensions(reader);
    }
    if head[0] == 0xFF && head[1] == 0xD8 {
        return jpeg_dimensions(reader);
    }
    None
}

fn read_up_to<R: Read>(reader: &mut R, buf: &mut [u8]) -> Option<usize> {
    let mut total = 0;
    while total < buf.len() {
        match reader.read(&mut buf[total..]) {
            Ok(0) => break,
            Ok(n) => total += n,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return None,
        }
    }
    Some(total)
}

fn valid_dimensions(width: u32, height: u32) -> Option<(u32, u32)> {
    (width > 0 && height > 0).then_some((width, height))
}

fn png_dimensions<R: Read + Seek>(reader: &mut R, head: &[u8]) -> Option<(u32, u32)> {
    let bytes = if head.len() >= 24 {
        head.to_vec()
    } else {
        let mut extra = [0u8; 24];
        reader.seek(SeekFrom::Start(0)).ok()?;
        let read = read_up_to(reader, &mut extra)?;
        extra[..read].to_vec()
    };
    if bytes.len() < 24 || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    valid_dimensions(width, height)
}

fn bmp_dimensions<R: Read + Seek>(reader: &mut R) -> Option<(u32, u32)> {
    reader.seek(SeekFrom::Start(0)).ok()?;
    let mut bytes = [0u8; 26];
    let read = read_up_to(reader, &mut bytes)?;
    if read < 26 {
        return None;
    }
    let dib_size = u32::from_le_bytes([bytes[14], bytes[15], bytes[16], bytes[17]]);
    let (width, height) = if dib_size == 12 {
        (
            i16::from_le_bytes([bytes[18], bytes[19]]) as i32,
            i16::from_le_bytes([bytes[20], bytes[21]]) as i32,
        )
    } else {
        (
            i32::from_le_bytes([bytes[18], bytes[19], bytes[20], bytes[21]]),
            i32::from_le_bytes([bytes[22], bytes[23], bytes[24], bytes[25]]),
        )
    };
    let width = width.unsigned_abs();
    let height = height.unsigned_abs();
    valid_dimensions(width, height)
}

fn webp_dimensions<R: Read + Seek>(reader: &mut R, head: &[u8]) -> Option<(u32, u32)> {
    let mut bytes = head.to_vec();
    if bytes.len() < 30 {
        reader.seek(SeekFrom::Start(0)).ok()?;
        let mut full = [0u8; 30];
        let read = read_up_to(reader, &mut full)?;
        bytes = full[..read].to_vec();
    }
    if bytes.len() < 30 {
        return None;
    }
    match &bytes[12..16] {
        b"VP8X" => {
            let width = 1 + u32::from_le_bytes([bytes[24], bytes[25], bytes[26], 0]);
            let height = 1 + u32::from_le_bytes([bytes[27], bytes[28], bytes[29], 0]);
            valid_dimensions(width, height)
        }
        b"VP8L" => {
            if bytes[20] != 0x2F {
                return None;
            }
            let bits = u32::from_le_bytes([bytes[21], bytes[22], bytes[23], bytes[24]]);
            let width = (bits & 0x3FFF) + 1;
            let height = ((bits >> 14) & 0x3FFF) + 1;
            valid_dimensions(width, height)
        }
        b"VP8 " => {
            if bytes[23..26] != [0x9D, 0x01, 0x2A] {
                return None;
            }
            let width = u16::from_le_bytes([bytes[26], bytes[27]]) as u32 & 0x3FFF;
            let height = u16::from_le_bytes([bytes[28], bytes[29]]) as u32 & 0x3FFF;
            valid_dimensions(width, height)
        }
        _ => None,
    }
}

fn tiff_dimensions<R: Read + Seek>(reader: &mut R) -> Option<(u32, u32)> {
    reader.seek(SeekFrom::Start(0)).ok()?;
    let mut bytes = vec![0u8; 64 * 1024];
    let read = read_up_to(reader, &mut bytes)?;
    bytes.truncate(read);
    tiff_dimensions_from_bytes(&bytes)
}

fn tiff_dimensions_from_bytes(bytes: &[u8]) -> Option<(u32, u32)> {
    let little = match bytes.get(..2)? {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    if read_u16(bytes, 2, little)? != 42 {
        return None;
    }
    let ifd = read_u32(bytes, 4, little)? as usize;
    let count = read_u16(bytes, ifd, little)? as usize;
    let mut width = None;
    let mut height = None;
    let mut orientation = 1u16;
    for index in 0..count {
        let entry = ifd.checked_add(2)?.checked_add(index.checked_mul(12)?)?;
        let tag = read_u16(bytes, entry, little)?;
        let kind = read_u16(bytes, entry + 2, little)?;
        let value_count = read_u32(bytes, entry + 4, little)?;
        let value = match kind {
            3 => read_u16(bytes, entry + 8, little)? as u32,
            4 => read_u32(bytes, entry + 8, little)?,
            _ => continue,
        };
        if value_count < 1 {
            continue;
        }
        match tag {
            256 => width = Some(value),
            257 => height = Some(value),
            274 => orientation = value as u16,
            _ => {}
        }
    }
    let (mut width, mut height) = valid_dimensions(width?, height?)?;
    if (5..=8).contains(&orientation) {
        std::mem::swap(&mut width, &mut height);
    }
    Some((width, height))
}

fn heif_dimensions<R: Read + Seek>(reader: &mut R) -> Option<(u32, u32)> {
    reader.seek(SeekFrom::Start(0)).ok()?;
    let mut bytes = vec![0u8; 64 * 1024];
    let read = read_up_to(reader, &mut bytes)?;
    bytes.truncate(read);
    // `ispe` is a full box: 4 bytes version/flags, then width and height.
    let needle = b"ispe";
    let start = bytes.windows(4).position(|window| window == needle)?;
    let data = start + 8;
    if data + 8 > bytes.len() {
        return None;
    }
    let width = u32::from_be_bytes([
        bytes[data],
        bytes[data + 1],
        bytes[data + 2],
        bytes[data + 3],
    ]);
    let height = u32::from_be_bytes([
        bytes[data + 4],
        bytes[data + 5],
        bytes[data + 6],
        bytes[data + 7],
    ]);
    valid_dimensions(width, height)
}

fn jpeg_dimensions<R: Read + Seek>(reader: &mut R) -> Option<(u32, u32)> {
    reader.seek(SeekFrom::Start(2)).ok()?;
    let mut orientation = 1u8;
    let mut marker = [0u8; 1];
    loop {
        // Markers start with 0xFF; skip fill bytes.
        loop {
            reader.read_exact(&mut marker).ok()?;
            if marker[0] == 0xFF {
                break;
            }
        }
        let code;
        loop {
            reader.read_exact(&mut marker).ok()?;
            if marker[0] != 0xFF {
                code = marker[0];
                break;
            }
        }
        if code == 0xD9 || code == 0xDA {
            return None;
        }
        if code == 0x01 || (0xD0..=0xD7).contains(&code) {
            continue;
        }
        let mut length_bytes = [0u8; 2];
        reader.read_exact(&mut length_bytes).ok()?;
        let length = u16::from_be_bytes(length_bytes) as u64;
        if length < 2 {
            return None;
        }
        let payload_len = length - 2;
        let is_sof = matches!(
            code,
            0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF
        );
        if is_sof {
            if payload_len < 5 {
                return None;
            }
            let mut sof = [0u8; 5];
            reader.read_exact(&mut sof).ok()?;
            let mut width = u16::from_be_bytes([sof[3], sof[4]]) as u32;
            let mut height = u16::from_be_bytes([sof[1], sof[2]]) as u32;
            if orientation >= 5 {
                std::mem::swap(&mut width, &mut height);
            }
            return valid_dimensions(width, height);
        }
        if code == 0xE1 && orientation == 1 {
            let to_read = payload_len.min(MAX_EXIF_READ as u64) as usize;
            let mut payload = vec![0u8; to_read];
            if reader.read_exact(&mut payload).is_ok() {
                orientation = exif_orientation(&payload).unwrap_or(1);
            }
            let remaining = payload_len - to_read as u64;
            if remaining > 0 {
                reader.seek(SeekFrom::Current(remaining as i64)).ok()?;
            }
        } else {
            reader.seek(SeekFrom::Current(payload_len as i64)).ok()?;
        }
    }
}

fn exif_orientation(payload: &[u8]) -> Option<u8> {
    let tiff = payload
        .get(6..)
        .filter(|_| payload.starts_with(b"Exif\0\0"))?;
    let little = match tiff.get(..2)? {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    if read_u16(tiff, 2, little)? != 42 {
        return None;
    }
    let ifd = read_u32(tiff, 4, little)? as usize;
    let count = read_u16(tiff, ifd, little)? as usize;
    for index in 0..count {
        let entry = ifd.checked_add(2)?.checked_add(index.checked_mul(12)?)?;
        let tag = read_u16(tiff, entry, little)?;
        if tag != 0x0112 {
            continue;
        }
        let kind = read_u16(tiff, entry + 2, little)?;
        let value_count = read_u32(tiff, entry + 4, little)?;
        if kind == 3 && value_count >= 1 {
            let value = read_u16(tiff, entry + 8, little)?;
            if (1..=8).contains(&value) {
                return Some(value as u8);
            }
        }
        return None;
    }
    None
}

fn read_u16(bytes: &[u8], offset: usize, little: bool) -> Option<u16> {
    let slice = bytes.get(offset..offset + 2)?;
    let pair = [slice[0], slice[1]];
    Some(if little {
        u16::from_le_bytes(pair)
    } else {
        u16::from_be_bytes(pair)
    })
}

fn read_u32(bytes: &[u8], offset: usize, little: bool) -> Option<u32> {
    let slice = bytes.get(offset..offset + 4)?;
    let quad = [slice[0], slice[1], slice[2], slice[3]];
    Some(if little {
        u32::from_le_bytes(quad)
    } else {
        u32::from_be_bytes(quad)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn cache_eviction_bounds_settled_entries_and_rotates_pending() {
        let entry = |state| Entry {
            modified: None,
            size_bytes: None,
            state,
            queued: false,
        };
        let mut dims = PhotoDimensions {
            worker: None,
            entries: HashMap::new(),
            order: VecDeque::new(),
        };
        for index in 0..MAX_ENTRIES + 10 {
            dims.insert(
                Path::new(&format!("settled-{index}.jpg")),
                entry(State::Known(1.0)),
            );
        }
        assert!(dims.entries.len() <= MAX_ENTRIES);
        assert_eq!(dims.order.len(), dims.entries.len());

        let order_len = dims.order.len();
        dims.insert(Path::new("settled-10.jpg"), entry(State::Unknown));
        assert_eq!(
            dims.order.len(),
            order_len,
            "replacement must not duplicate order"
        );

        let mut pending = PhotoDimensions {
            worker: None,
            entries: HashMap::new(),
            order: VecDeque::new(),
        };
        for index in 0..MAX_ENTRIES + 1 {
            pending.insert(
                Path::new(&format!("pending-{index}.jpg")),
                entry(State::Pending),
            );
        }
        // Pending entries cannot be dropped while a read is in flight.
        assert_eq!(pending.entries.len(), MAX_ENTRIES + 1);
        assert!(pending.order.len() >= pending.entries.len());
        if let Some(first) = pending.entries.get_mut(Path::new("pending-0.jpg")) {
            first.state = State::Known(1.0);
        }
        pending.evict();
        assert!(pending.entries.len() <= MAX_ENTRIES);
    }

    #[test]
    fn reads_png_dimensions() {
        let mut bytes = vec![137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13];
        bytes.extend_from_slice(b"IHDR");
        bytes.extend_from_slice(&640u32.to_be_bytes());
        bytes.extend_from_slice(&480u32.to_be_bytes());
        assert_eq!(dimensions_from(&mut Cursor::new(bytes)), Some((640, 480)));
    }

    #[test]
    fn reads_gif_and_bmp_dimensions() {
        let mut gif = b"GIF89a".to_vec();
        gif.extend_from_slice(&320u16.to_le_bytes());
        gif.extend_from_slice(&200u16.to_le_bytes());
        gif.extend_from_slice(&[0; 12]);
        assert_eq!(dimensions_from(&mut Cursor::new(gif)), Some((320, 200)));

        let mut bmp = vec![0u8; 26];
        bmp[..2].copy_from_slice(b"BM");
        bmp[14..18].copy_from_slice(&40u32.to_le_bytes());
        bmp[18..22].copy_from_slice(&300i32.to_le_bytes());
        bmp[22..26].copy_from_slice(&(-120i32).to_le_bytes());
        assert_eq!(dimensions_from(&mut Cursor::new(bmp)), Some((300, 120)));
    }

    #[test]
    fn reads_webp_dimensions() {
        let mut lossless = vec![0u8; 30];
        lossless[..4].copy_from_slice(b"RIFF");
        lossless[8..12].copy_from_slice(b"WEBP");
        lossless[12..16].copy_from_slice(b"VP8L");
        lossless[20] = 0x2F;
        let bits: u32 = (99) | (49 << 14); // 100 x 50
        lossless[21..25].copy_from_slice(&bits.to_le_bytes());
        assert_eq!(dimensions_from(&mut Cursor::new(lossless)), Some((100, 50)));
    }

    #[test]
    fn reads_jpeg_dimensions_and_applies_exif_rotation() {
        // SOI, APP1 with orientation 6 (portrait), SOF0 with 400x300.
        let mut exif = b"Exif\0\0II".to_vec();
        exif.extend_from_slice(&42u16.to_le_bytes());
        exif.extend_from_slice(&8u32.to_le_bytes());
        exif.extend_from_slice(&1u16.to_le_bytes());
        exif.extend_from_slice(&0x0112u16.to_le_bytes());
        exif.extend_from_slice(&3u16.to_le_bytes());
        exif.extend_from_slice(&1u32.to_le_bytes());
        exif.extend_from_slice(&6u16.to_le_bytes());
        exif.extend_from_slice(&0u16.to_le_bytes());

        let mut jpeg = vec![0xFF, 0xD8];
        jpeg.extend_from_slice(&[0xFF, 0xE1]);
        jpeg.extend_from_slice(&((exif.len() + 2) as u16).to_be_bytes());
        jpeg.extend_from_slice(&exif);
        jpeg.extend_from_slice(&[0xFF, 0xC0, 0x00, 0x11, 0x08]);
        jpeg.extend_from_slice(&300u16.to_be_bytes());
        jpeg.extend_from_slice(&400u16.to_be_bytes());
        jpeg.extend_from_slice(&[0x03, 0x01, 0x11, 0x00, 0x02, 0x11, 0x00, 0x03, 0x11, 0x00]);
        assert_eq!(dimensions_from(&mut Cursor::new(jpeg)), Some((300, 400)));
    }
}

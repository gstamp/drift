//! Timeline layout for the Photos view. Pure geometry: the renderer supplies
//! the ordered entries, their aspect ratios and the panel width; this module
//! returns virtualised items with fixed heights.
//!
//! Photos keep their own shape and flow in justified rows per day. Everything
//! else (folders, documents, videos, images that failed to decode) stays
//! visible in a uniform tile grid after the timeline, so Photos mode changes
//! the arrangement but never hides files.

use std::cmp::Ordering;
use std::ops::Range;
use std::time::SystemTime;

use crate::FileEntry;

/// Horizontal page padding inside the Photos view, scaled by content zoom.
pub(crate) const PHOTO_PADDING: f32 = 14.0;
/// Gap between photos and between rows.
pub(crate) const PHOTO_GAP: f32 = 8.0;
/// Preferred height of a justified photo row before width fitting.
pub(crate) const PHOTO_TARGET_ROW_HEIGHT: f32 = 186.0;
/// Height of a month heading row.
pub(crate) const PHOTO_MONTH_HEADER_HEIGHT: f32 = 42.0;
/// Height of a day label row.
pub(crate) const PHOTO_DAY_LABEL_HEIGHT: f32 = 26.0;
/// Height of the "Other files" section heading.
pub(crate) const PHOTO_OTHER_HEADER_HEIGHT: f32 = 46.0;
/// Height of the placeholder shown while photo dimensions are being read.
pub(crate) const PHOTO_LOADING_HEIGHT: f32 = 44.0;

const MONTH_NAMES: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const DAY_NAMES: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

pub(crate) fn is_photo(entry: &FileEntry) -> bool {
    !entry.is_folder && crate::is_image_name(entry.view.name.as_ref())
}

/// Order for the Photos view: photos first, newest modified time first, then
/// everything else in the order it arrived (the panel's own sort). Stable, so
/// equal photos keep their listing order.
pub(crate) fn compare_photo_rows(a: &FileEntry, b: &FileEntry) -> Ordering {
    match (is_photo(a), is_photo(b)) {
        (true, true) => b.modified_time.cmp(&a.modified_time).then_with(|| {
            crate::listing_sort::natural_name_cmp(a.view.name.as_ref(), b.view.name.as_ref())
        }),
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
        (false, false) => Ordering::Equal,
    }
}

pub(crate) fn sort_photo_rows(rows: &mut [(usize, FileEntry)]) {
    rows.sort_by(|a, b| compare_photo_rows(&a.1, &b.1));
}

pub(crate) fn sort_photo_refs(rows: &mut [(usize, &FileEntry)]) {
    rows.sort_by(|a, b| compare_photo_rows(a.1, b.1));
}

/// One entry's input to the layout pass. `pos` is its index in the ordered
/// rows the renderer holds; items refer back to it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PhotoInput {
    pub pos: usize,
    pub is_photo: bool,
    pub is_folder: bool,
    pub modified: Option<SystemTime>,
    /// Width divided by height. Used only for photos.
    pub aspect: f32,
    /// False while the image header is still being read. A day with any
    /// unknown aspect is held back so rows above it never move.
    pub aspect_known: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PhotoPlacement {
    pub pos: usize,
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum PhotoItem {
    Month {
        year: i64,
        month: u32,
        count: usize,
    },
    Day {
        year: i64,
        month: u32,
        day: u32,
    },
    Photos(Vec<PhotoPlacement>),
    OtherHeader {
        count: usize,
        folders: usize,
        photos_above: usize,
    },
    OtherRow(Vec<usize>),
    Loading {
        remaining: usize,
    },
}

pub(crate) struct PhotoLayout {
    pub items: Vec<PhotoItem>,
    pub heights: Vec<f32>,
    /// Gap between other-file rows, kept for reveal geometry.
    other_gap: f32,
}

impl PhotoLayout {
    pub(crate) fn top_of_pos(&self, pos: usize) -> Option<(f32, f32)> {
        let mut top = 0.0;
        for (item, height) in self.items.iter().zip(&self.heights) {
            match item {
                PhotoItem::Photos(placements) => {
                    if let Some(p) = placements.iter().find(|p| p.pos == pos) {
                        return Some((top, p.height));
                    }
                    top += height;
                }
                PhotoItem::OtherRow(positions) => {
                    if positions.contains(&pos) {
                        return Some((top, (height - self.other_gap).max(1.0)));
                    }
                    top += height;
                }
                _ => top += height,
            }
        }
        None
    }
}

/// Build the timeline for already ordered rows. `width` is the usable content
/// width inside the horizontal padding.
pub(crate) fn layout_photos(
    inputs: &[PhotoInput],
    width: f32,
    scale: f32,
    other_card_width: f32,
    other_card_height: f32,
    other_gap: f32,
) -> PhotoLayout {
    let scale = scale.max(0.25);
    let width = width.max(120.0);
    let gap = PHOTO_GAP * scale;
    let target = PHOTO_TARGET_ROW_HEIGHT * scale;
    let month_height = PHOTO_MONTH_HEADER_HEIGHT * scale;
    let day_height = PHOTO_DAY_LABEL_HEIGHT * scale;
    let other_header_height = PHOTO_OTHER_HEADER_HEIGHT * scale;
    let loading_height = PHOTO_LOADING_HEIGHT * scale;

    let mut items = Vec::new();
    let mut heights = Vec::new();
    let photo_count = inputs.iter().filter(|i| i.is_photo).count();

    let photos: Vec<&PhotoInput> = inputs.iter().filter(|i| i.is_photo).collect();
    let others: Vec<&PhotoInput> = inputs.iter().filter(|i| !i.is_photo).collect();

    // Group photos by (year, month, day) in the order they already arrive.
    let mut month_groups: Vec<((i64, u32), Vec<&PhotoInput>)> = Vec::new();
    for photo in &photos {
        let (year, month, _) = date_parts(photo.modified);
        let key = (year, month);
        match month_groups.last_mut() {
            Some((last, group)) if *last == key => group.push(photo),
            _ => month_groups.push((key, vec![photo])),
        }
    }

    let mut pending_photos: Option<usize> = None;
    let mut emitted_photos = 0usize;
    'months: for ((year, month), month_photos) in month_groups {
        let mut month_started = false;

        let mut day_groups: Vec<((i64, u32, u32), Vec<&PhotoInput>)> = Vec::new();
        for photo in month_photos.iter().copied() {
            let (y, m, d) = date_parts(photo.modified);
            let key = (y, m, d);
            match day_groups.last_mut() {
                Some((last, group)) if *last == key => group.push(photo),
                _ => day_groups.push((key, vec![photo])),
            }
        }
        for ((y, m, d), day_photos) in day_groups {
            if day_photos.iter().any(|photo| !photo.aspect_known) {
                pending_photos = Some(photos.len().saturating_sub(emitted_photos));
                break 'months;
            }
            if !month_started {
                items.push(PhotoItem::Month {
                    year,
                    month,
                    count: month_photos.len(),
                });
                heights.push(month_height);
                month_started = true;
            }
            if y != 0 {
                items.push(PhotoItem::Day {
                    year: y,
                    month: m,
                    day: d,
                });
                heights.push(day_height);
            }
            for row in justify(&day_photos, width, target, gap) {
                let row_height = row.first().map_or(target, |p| p.height).max(1.0);
                items.push(PhotoItem::Photos(row));
                heights.push(row_height + gap);
            }
            emitted_photos += day_photos.len();
        }
    }

    if let Some(remaining) = pending_photos {
        items.push(PhotoItem::Loading { remaining });
        heights.push(loading_height);
    } else if !others.is_empty() {
        let folders = others.iter().filter(|i| i.is_folder).count();
        items.push(PhotoItem::OtherHeader {
            count: others.len(),
            folders,
            photos_above: photo_count,
        });
        heights.push(other_header_height);

        let columns = ((width + other_gap) / (other_card_width + other_gap))
            .floor()
            .max(1.0) as usize;
        for chunk in others.chunks(columns) {
            items.push(PhotoItem::OtherRow(chunk.iter().map(|i| i.pos).collect()));
            heights.push(other_card_height + other_gap);
        }
    }

    PhotoLayout {
        items,
        heights,
        other_gap,
    }
}

/// Pack photos into full-width rows at `target` height. Every row except the
/// trailing one is scaled so its right edge lands on the content edge; a short
/// trailing row stays at its natural target size instead of stretching a lone
/// photo across the panel.
fn justify(photos: &[&PhotoInput], width: f32, target: f32, gap: f32) -> Vec<Vec<PhotoPlacement>> {
    let mut rows = Vec::new();
    let mut row: Vec<(usize, f32)> = Vec::new();
    let mut aspect_sum = 0.0f32;

    let flush = |row: &mut Vec<(usize, f32)>,
                 aspect_sum: &mut f32,
                 is_last: bool,
                 rows: &mut Vec<Vec<PhotoPlacement>>| {
        if row.is_empty() {
            return;
        }
        let gaps = gap * (row.len().saturating_sub(1)) as f32;
        let mut height = (width - gaps).max(1.0) / (*aspect_sum).max(0.01);
        if is_last && height > target * 1.32 {
            height = target;
        }
        // Only cap tall rows; raising a short full row would make it wider
        // than the panel at high zoom or with extreme aspect ratios.
        height = height.min(target * 2.2);
        let placements = row
            .iter()
            .map(|(pos, aspect)| PhotoPlacement {
                pos: *pos,
                width: aspect * height,
                height,
            })
            .collect();
        rows.push(placements);
        row.clear();
        *aspect_sum = 0.0;
    };

    for photo in photos {
        let aspect = if photo.aspect.is_finite() {
            photo.aspect.clamp(0.2, 5.0)
        } else {
            1.0
        };
        row.push((photo.pos, aspect));
        aspect_sum += aspect;
        let row_width = aspect_sum * target + gap * row.len().saturating_sub(1) as f32;
        if row_width >= width {
            flush(&mut row, &mut aspect_sum, false, &mut rows);
        }
    }
    flush(&mut row, &mut aspect_sum, true, &mut rows);
    rows
}

/// Local calendar date for the month/day buckets. Missing timestamps group at
/// the end under `(0, 0, 0)`.
fn date_parts(modified: Option<SystemTime>) -> (i64, u32, u32) {
    let Some(modified) = modified else {
        return (0, 0, 0);
    };
    crate::fs::local_date(modified)
}

pub(crate) fn month_label(year: i64, month: u32) -> String {
    if year == 0 || month == 0 || month > 12 {
        return "No date".into();
    }
    format!("{} {year}", MONTH_NAMES[(month - 1) as usize])
}

pub(crate) fn day_label(year: i64, month: u32, day: u32) -> String {
    if year == 0 || month == 0 || month > 12 || day == 0 || day > 31 {
        return String::new();
    }
    let weekday = (days_from_civil(year, month as i64, day as i64) + 4).rem_euclid(7) as usize;
    format!(
        "{} {day} {}",
        DAY_NAMES[weekday],
        &MONTH_NAMES[(month - 1) as usize][..3]
    )
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Cheap identity for the layout cache: geometry plus every input that can
/// change an item's size or order.
pub(crate) fn layout_signature(
    inputs: &[PhotoInput],
    width: f32,
    scale: f32,
    other_card_width: f32,
    other_card_height: f32,
    other_gap: f32,
) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    width.to_bits().hash(&mut hasher);
    scale.to_bits().hash(&mut hasher);
    other_card_width.to_bits().hash(&mut hasher);
    other_card_height.to_bits().hash(&mut hasher);
    other_gap.to_bits().hash(&mut hasher);
    inputs.len().hash(&mut hasher);
    for input in inputs {
        input.pos.hash(&mut hasher);
        input.is_photo.hash(&mut hasher);
        input.is_folder.hash(&mut hasher);
        input.aspect_known.hash(&mut hasher);
        input.aspect.to_bits().hash(&mut hasher);
        input
            .modified
            .and_then(|time| time.duration_since(SystemTime::UNIX_EPOCH).ok())
            .map(|duration| duration.as_nanos())
            .hash(&mut hasher);
    }
    hasher.finish()
}

/// Range height helper used by tests and callers checking a virtualised span.
#[allow(dead_code)]
pub(crate) fn range_height(heights: &[f32], range: Range<usize>) -> f32 {
    heights.get(range).map_or(0.0, |slice| slice.iter().sum())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, UNIX_EPOCH};

    fn entry(name: &str, is_folder: bool, secs: Option<u64>) -> FileEntry {
        let mut entry = crate::listing_sort::sort_entry(name, is_folder, None, None);
        entry.modified_time = secs.map(|s| UNIX_EPOCH + Duration::from_secs(s));
        entry
    }

    fn input(pos: usize, is_photo: bool, secs: Option<u64>, aspect: f32) -> PhotoInput {
        PhotoInput {
            pos,
            is_photo,
            is_folder: false,
            modified: secs.map(|s| UNIX_EPOCH + Duration::from_secs(s)),
            aspect,
            aspect_known: true,
        }
    }

    #[test]
    fn full_rows_fill_the_width_and_trailing_row_stays_natural() {
        let inputs = vec![
            input(0, true, Some(10), 3.0 / 2.0),
            input(1, true, Some(9), 2.0 / 3.0),
            input(2, true, Some(8), 1.0),
            input(3, true, Some(7), 1.0),
        ];
        // Width 500 at target 186: the first three photos pack into one full
        // row and are scaled down to fit; the lone trailing square stays at
        // the target height instead of stretching across the panel.
        let layout = layout_photos(&inputs, 500.0, 1.0, 120.0, 140.0, 8.0);
        let rows: Vec<_> = layout
            .items
            .iter()
            .filter_map(|item| match item {
                PhotoItem::Photos(placements) => Some(placements),
                _ => None,
            })
            .collect();
        assert_eq!(rows.len(), 2);
        let first = rows[0];
        assert_eq!(first.len(), 3);
        let width: f32 =
            first.iter().map(|p| p.width).sum::<f32>() + PHOTO_GAP * (first.len() - 1) as f32;
        assert!((width - 500.0).abs() < 0.5, "full row width {width}");
        assert!(first
            .iter()
            .all(|p| (p.height - first[0].height).abs() < 0.01));
        assert!((rows[1][0].height - PHOTO_TARGET_ROW_HEIGHT).abs() < 0.01);
    }

    #[test]
    fn photos_come_first_newest_first_and_others_get_a_grid() {
        let mut rows = vec![
            (0, entry("notes.txt", false, Some(100))),
            (1, entry("old.jpg", false, Some(20))),
            (2, entry("folder", true, Some(200))),
            (3, entry("new.jpg", false, Some(50))),
        ];
        sort_photo_rows(&mut rows);
        let names: Vec<_> = rows.iter().map(|(_, e)| e.view.name.as_ref()).collect();
        assert_eq!(names, ["new.jpg", "old.jpg", "notes.txt", "folder"]);
    }

    #[test]
    fn month_and_day_headers_are_emitted_once_per_group() {
        let day = 86_400u64;
        let inputs = vec![
            input(0, true, Some(2 * day + 500), 1.0),
            input(1, true, Some(day + 500), 1.0),
            input(2, true, Some(500), 1.0),
            input(3, false, Some(day), 1.0),
        ];
        let layout = layout_photos(&inputs, 420.0, 1.0, 120.0, 140.0, 8.0);
        let months = layout
            .items
            .iter()
            .filter(|i| matches!(i, PhotoItem::Month { .. }))
            .count();
        let days = layout
            .items
            .iter()
            .filter(|i| matches!(i, PhotoItem::Day { .. }))
            .count();
        assert_eq!(months, 1);
        assert_eq!(days, 3);
        assert!(layout.items.iter().any(|i| matches!(
            i,
            PhotoItem::OtherHeader {
                count: 1,
                folders: 0,
                photos_above: 3
            }
        )));
        assert_eq!(layout.heights.len(), layout.items.len());
        assert!(layout.top_of_pos(3).is_some());
    }

    #[test]
    fn no_photos_still_lays_out_other_files() {
        let inputs = vec![
            input(0, false, Some(1), 1.0),
            input(1, false, Some(2), 1.0),
            input(2, false, Some(3), 1.0),
        ];
        let layout = layout_photos(&inputs, 300.0, 1.0, 120.0, 140.0, 8.0);
        assert!(!layout
            .items
            .iter()
            .any(|i| matches!(i, PhotoItem::Month { .. })));
        let other_rows = layout
            .items
            .iter()
            .filter(|i| matches!(i, PhotoItem::OtherRow(_)))
            .count();
        assert_eq!(other_rows, 2); // floor((300+8)/(120+8)) = 2 columns -> 2 rows
        assert_eq!(layout.top_of_pos(0).map(|(_, height)| height), Some(140.0));
    }

    #[test]
    fn narrow_zoomed_panel_never_overflows_with_wide_photos() {
        let inputs = vec![
            input(0, true, Some(30), 5.0),
            input(1, true, Some(20), 5.0),
            input(2, true, Some(10), 5.0),
        ];
        let layout = layout_photos(&inputs, 200.0, 3.0, 120.0, 140.0, 8.0);
        for item in &layout.items {
            if let PhotoItem::Photos(placements) = item {
                let row_width: f32 = placements.iter().map(|p| p.width).sum::<f32>()
                    + PHOTO_GAP * 3.0 * placements.len().saturating_sub(1) as f32;
                assert!(
                    row_width <= 200.5,
                    "row overflowed narrow panel: {row_width}"
                );
                assert!(placements.iter().all(|p| p.height > 0.0));
            }
        }
    }

    #[test]
    fn unresolved_day_holds_later_content_and_keeps_the_prefix_stable() {
        let day = 86_400u64;
        let mut pending = vec![
            input(0, true, Some(day + 100), 3.0 / 2.0),
            input(1, true, Some(100), 2.0 / 3.0),
            input(2, false, Some(50), 1.0),
        ];
        pending[1].aspect_known = false;
        let waiting = layout_photos(&pending, 500.0, 1.0, 120.0, 140.0, 8.0);
        assert!(matches!(
            waiting.items.last(),
            Some(PhotoItem::Loading { remaining: 1 })
        ));
        assert!(!waiting
            .items
            .iter()
            .any(|item| matches!(item, PhotoItem::OtherHeader { .. })));

        let mut ready = pending.clone();
        ready[1].aspect_known = true;
        let complete = layout_photos(&ready, 500.0, 1.0, 120.0, 140.0, 8.0);
        let prefix = waiting.items.len() - 1;
        assert_eq!(&waiting.items[..prefix], &complete.items[..prefix]);
        assert_eq!(&waiting.heights[..prefix], &complete.heights[..prefix]);
        assert!(complete
            .items
            .iter()
            .any(|item| matches!(item, PhotoItem::OtherHeader { .. })));
    }

    #[test]
    fn labels_are_human_readable() {
        assert_eq!(month_label(2026, 5), "May 2026");
        assert_eq!(day_label(2026, 5, 2), "Sat 2 May");
        assert_eq!(month_label(0, 0), "No date");
    }
}

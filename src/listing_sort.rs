use super::{FileEntry, FolderOrder, GroupBy, SortKey};
#[cfg(test)]
use crate::EntryView;

pub(super) fn compare_file_entries(
    a: &FileEntry,
    b: &FileEntry,
    key: SortKey,
    ascending: bool,
    folder_order: FolderOrder,
) -> std::cmp::Ordering {
    if a.is_folder != b.is_folder && folder_order != FolderOrder::Mixed {
        return if folder_order == FolderOrder::FoldersFirst {
            b.is_folder.cmp(&a.is_folder)
        } else {
            a.is_folder.cmp(&b.is_folder)
        };
    }

    let folders = |entry: &FileEntry| {
        entry
            .folder_totals
            .as_ref()
            .map(|totals| totals.folders)
            .or_else(|| count(&entry.view.folders))
    };
    let files = |entry: &FileEntry| {
        entry
            .folder_totals
            .as_ref()
            .map(|totals| totals.files)
            .or_else(|| count(&entry.view.files))
    };
    let bytes = |entry: &FileEntry| {
        entry
            .folder_totals
            .as_ref()
            .map(|totals| totals.bytes)
            .or(entry.size_bytes)
            .or_else(|| entry.volume_bytes.map(|(total, _)| total))
    };
    let free = |entry: &FileEntry| {
        entry
            .volume_bytes
            .map(|(_, free)| free as f64)
            .or_else(|| numeric_key(&entry.view.free_space))
    };
    let usage = |entry: &FileEntry| {
        entry
            .volume_bytes
            .filter(|(total, _)| *total > 0)
            .map(|(total, free)| total.saturating_sub(free) as f64 / total as f64)
            .or_else(|| numeric_key(&entry.view.volume_usage).map(|percent| percent / 100.0))
    };
    let known = |entry: &FileEntry| match key {
        SortKey::Created => entry.created_secs.is_some(),
        SortKey::Accessed => entry.accessed_secs.is_some(),
        SortKey::DateDeleted => entry.deleted_secs.is_some(),
        SortKey::Folders => folders(entry).is_some(),
        SortKey::Files => files(entry).is_some(),
        SortKey::TotalItems => folders(entry).zip(files(entry)).is_some(),
        SortKey::Size => bytes(entry).is_some(),
        SortKey::VolumeUsage | SortKey::PercentFull => usage(entry).is_some(),
        SortKey::FolderUsage => {
            entry.folder_totals.is_some() || numeric_key(entry.view.folder_usage.as_ref()).is_some()
        }
        SortKey::FreeSpace => free(entry).is_some(),
        SortKey::FileSystem => entry.view.filesystem != "--",
        SortKey::OriginalLocation => entry.view.original_location != "--",
        SortKey::Type => entry.view.kind != "--",
        SortKey::Modified => entry.modified_time.is_some(),
        SortKey::Name => true,
    };
    match (known(a), known(b)) {
        (false, true) => return std::cmp::Ordering::Greater,
        (true, false) => return std::cmp::Ordering::Less,
        _ => {}
    }

    fn count(value: &str) -> Option<u64> {
        value.replace(',', "").parse().ok()
    }

    fn numeric_key(value: &str) -> Option<f64> {
        let value = value.trim().to_ascii_lowercase().replace(',', "");
        let end = value
            .find(|ch: char| !(ch.is_ascii_digit() || ch == '.'))
            .unwrap_or(value.len());
        let number = value[..end].parse::<f64>().ok()?;
        let unit = value[end..].trim();
        let scale = if unit.starts_with("tb") {
            1_099_511_627_776.0
        } else if unit.starts_with("gb") {
            1_073_741_824.0
        } else if unit.starts_with("mb") {
            1_048_576.0
        } else if unit.starts_with("kb") {
            1_024.0
        } else {
            1.0
        };
        Some(number * scale)
    }

    let order = match key {
        SortKey::Name => natural_name_cmp(&a.view.name, &b.view.name),
        SortKey::Type => a.view.kind.to_lowercase().cmp(&b.view.kind.to_lowercase()),
        SortKey::Modified => a.mord.cmp(&b.mord),
        SortKey::Created => a.created_secs.cmp(&b.created_secs),
        SortKey::Accessed => a.accessed_secs.cmp(&b.accessed_secs),
        SortKey::Folders => folders(a).cmp(&folders(b)),
        SortKey::Files => files(a).cmp(&files(b)),
        SortKey::TotalItems => folders(a)
            .zip(files(a))
            .map(|(f, n)| f.saturating_add(n))
            .cmp(&folders(b).zip(files(b)).map(|(f, n)| f.saturating_add(n))),
        SortKey::Size => bytes(a).cmp(&bytes(b)),
        SortKey::VolumeUsage | SortKey::PercentFull => usage(a)
            .partial_cmp(&usage(b))
            .unwrap_or(std::cmp::Ordering::Equal),
        SortKey::FolderUsage => a
            .folder_totals
            .as_ref()
            .map(|totals| totals.bytes as f64)
            .or_else(|| numeric_key(&a.view.folder_usage))
            .partial_cmp(
                &b.folder_totals
                    .as_ref()
                    .map(|totals| totals.bytes as f64)
                    .or_else(|| numeric_key(&b.view.folder_usage)),
            )
            .unwrap_or(std::cmp::Ordering::Equal),
        SortKey::FreeSpace => free(a)
            .partial_cmp(&free(b))
            .unwrap_or(std::cmp::Ordering::Equal),
        SortKey::FileSystem => a
            .view
            .filesystem
            .to_lowercase()
            .cmp(&b.view.filesystem.to_lowercase()),
        SortKey::DateDeleted => a.deleted_secs.cmp(&b.deleted_secs),
        SortKey::OriginalLocation => a
            .view
            .original_location
            .to_lowercase()
            .cmp(&b.view.original_location.to_lowercase()),
    };

    if ascending {
        order
    } else {
        order.reverse()
    }
}

pub(super) fn natural_name_cmp(left: &str, right: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;

    // ASCII names need no allocation for case-insensitive natural ordering.
    // Keep Unicode's full lowercase mapping, including expanding characters.
    let normalized_left = (!left.is_ascii()).then(|| left.to_lowercase());
    let normalized_right = (!right.is_ascii()).then(|| right.to_lowercase());
    let left = normalized_left.as_deref().unwrap_or(left);
    let right = normalized_right.as_deref().unwrap_or(right);
    let (mut i, mut j) = (0, 0);
    let (a, b) = (left.as_bytes(), right.as_bytes());
    while i < a.len() && j < b.len() {
        if a[i].is_ascii_digit() && b[j].is_ascii_digit() {
            let (start_i, start_j) = (i, j);
            while i < a.len() && a[i].is_ascii_digit() {
                i += 1;
            }
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            let digits_a = &a[start_i..i];
            let digits_b = &b[start_j..j];
            let significant_a = digits_a
                .iter()
                .position(|digit| *digit != b'0')
                .map_or(&digits_a[digits_a.len()..], |offset| &digits_a[offset..]);
            let significant_b = digits_b
                .iter()
                .position(|digit| *digit != b'0')
                .map_or(&digits_b[digits_b.len()..], |offset| &digits_b[offset..]);
            let order = significant_a
                .len()
                .cmp(&significant_b.len())
                .then_with(|| significant_a.cmp(significant_b));
            if order != Ordering::Equal {
                return order;
            }
            let zero_order = digits_a.len().cmp(&digits_b.len());
            if zero_order != Ordering::Equal {
                return zero_order;
            }
        } else {
            let order = a[i].to_ascii_lowercase().cmp(&b[j].to_ascii_lowercase());
            if order != Ordering::Equal {
                return order;
            }
            i += 1;
            j += 1;
        }
    }
    (a.len() - i).cmp(&(b.len() - j))
}

pub(crate) fn group_label(entry: &FileEntry, group: GroupBy) -> Option<String> {
    fn byte_value(value: &str) -> Option<f64> {
        let value = value.trim().to_ascii_lowercase().replace(',', "");
        let end = value
            .find(|ch: char| !(ch.is_ascii_digit() || ch == '.'))
            .unwrap_or(value.len());
        let number = value[..end].parse::<f64>().ok()?;
        let unit = value[end..].trim();
        let scale = if unit.starts_with("tb") {
            1_099_511_627_776.0
        } else if unit.starts_with("gb") {
            1_073_741_824.0
        } else if unit.starts_with("mb") {
            1_048_576.0
        } else if unit.starts_with("kb") {
            1_024.0
        } else {
            1.0
        };
        Some(number * scale)
    }
    fn size_bucket(value: Option<f64>) -> String {
        match value {
            None => "Unavailable".to_string(),
            Some(value) if value <= 0.0 => "Empty".to_string(),
            Some(value) if value < 1_048_576.0 => "Under 1 MB".to_string(),
            Some(value) if value < 100.0 * 1_048_576.0 => "1 MB to 100 MB".to_string(),
            Some(value) if value < 1_073_741_824.0 => "100 MB to 1 GB".to_string(),
            Some(_) => "1 GB and larger".to_string(),
        }
    }
    fn date_bucket(value: &str) -> String {
        let mut parts = value.split_whitespace().next().unwrap_or("").split('/');
        let Some(_day) = parts.next() else {
            return "Unavailable".to_string();
        };
        let Some(month) = parts.next() else {
            return "Unavailable".to_string();
        };
        let Some(year) = parts.next() else {
            return "Unavailable".to_string();
        };
        format!("{year}-{month}")
    }
    match group {
        GroupBy::None => None,
        GroupBy::Name => Some(
            entry
                .view
                .name
                .chars()
                .next()
                .map_or_else(|| "Other".into(), |c| c.to_ascii_uppercase().to_string()),
        ),
        GroupBy::Type => Some(if entry.is_folder {
            "Folders".to_string()
        } else {
            entry
                .view
                .name
                .rsplit('.')
                .next()
                .filter(|ext| *ext != entry.view.name.as_ref())
                .map_or_else(|| "Other files".to_string(), |ext| ext.to_uppercase())
        }),
        GroupBy::Size => Some(if entry.is_folder {
            "Folders".into()
        } else {
            size_bucket(entry.size_bytes.map(|n| n as f64))
        }),
        GroupBy::Modified => Some(date_bucket(&entry.view.modified)),
        GroupBy::Created => Some(date_bucket(&entry.view.created)),
        GroupBy::Accessed => Some(date_bucket(&entry.view.accessed)),
        GroupBy::TotalItems => {
            let total = entry
                .view
                .folders
                .replace(',', "")
                .parse::<u64>()
                .ok()
                .zip(entry.view.files.replace(',', "").parse::<u64>().ok())
                .map(|(f, n)| f + n);
            Some(match total {
                None => "Unavailable".into(),
                Some(0) => "0".into(),
                Some(n) if n < 10 => "1–9".into(),
                Some(n) if n < 100 => "10–99".into(),
                Some(_) => "100+".into(),
            })
        }
        GroupBy::VolumeUsage => {
            let percent = entry
                .view
                .volume_usage
                .trim()
                .trim_end_matches('%')
                .parse::<f64>()
                .ok();
            Some(match percent {
                None => "Unavailable".into(),
                Some(p) if p < 25.0 => "0–24%".into(),
                Some(p) if p < 50.0 => "25–49%".into(),
                Some(p) if p < 75.0 => "50–74%".into(),
                Some(p) if p < 100.0 => "75–99%".into(),
                Some(_) => "100%".into(),
            })
        }
        GroupBy::FolderUsage => Some(size_bucket(byte_value(&entry.view.folder_usage))),
        GroupBy::FreeSpace => Some(size_bucket(byte_value(&entry.view.free_space))),
        GroupBy::FileSystem => Some(if entry.view.filesystem == "--" {
            "Unavailable".into()
        } else {
            entry.view.filesystem.to_string()
        }),
        GroupBy::DateDeleted => Some(date_bucket(&entry.view.deleted)),
        GroupBy::OriginalLocation => Some(if entry.view.original_location == "--" {
            "Unavailable".into()
        } else {
            entry.view.original_location.to_string()
        }),
    }
}

#[cfg(test)]
pub(super) fn sort_entry(
    name: &str,
    is_folder: bool,
    size_bytes: Option<u64>,
    created_secs: Option<u64>,
) -> FileEntry {
    FileEntry {
        view: EntryView {
            name: name.into(),
            kind: "--".into(),
            created: "--".into(),
            modified: "--".into(),
            accessed: "--".into(),
            folders: "--".into(),
            files: "--".into(),
            filesystem: "--".into(),
            free_space: "--".into(),
            deleted: "--".into(),
            original_location: "--".into(),
            size: "--".into(),
            volume_usage: "--".into(),
            folder_usage: "--".into(),
        },
        path: None,
        portable_target: None,
        mord: 0,
        modified_time: None,
        size_bytes,
        created_secs,
        accessed_secs: None,
        deleted_secs: None,
        size_mb: 0.0,
        folder_totals: None,
        volume_bytes: None,
        is_folder,
        cloud_status: crate::cloud_sync::CloudFileStatus::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::{compare_file_entries, natural_name_cmp, sort_entry};
    use crate::{FolderOrder, SortKey};

    #[test]
    fn names_sort_numerically_within_digit_runs() {
        assert!(natural_name_cmp("File 9", "File 12").is_lt());
        assert!(natural_name_cmp("File 12", "File 100").is_lt());
        assert!(natural_name_cmp("File 2", "File 02").is_lt());
        assert!(natural_name_cmp("alpha", "Beta").is_lt());
    }

    #[test]
    fn metadata_sort_uses_raw_values_and_keeps_unknowns_last() {
        let nine_gb = sort_entry("nine", false, Some(9 * 1_073_741_824), None);
        let ten_gb = sort_entry("ten", false, Some(10 * 1_073_741_824), None);
        assert!(
            compare_file_entries(&nine_gb, &ten_gb, SortKey::Size, true, FolderOrder::Mixed)
                .is_lt()
        );

        let zero_date = sort_entry("zero", false, None, Some(0));
        let later_date = sort_entry("later", false, None, Some(1_800_000_000));
        let unknown_date = sort_entry("pending", false, None, None);
        for ascending in [true, false] {
            let (first, second) = if ascending {
                (&zero_date, &later_date)
            } else {
                (&later_date, &zero_date)
            };
            assert!(compare_file_entries(
                first,
                second,
                SortKey::Created,
                ascending,
                FolderOrder::Mixed
            )
            .is_lt());
            assert!(compare_file_entries(
                &unknown_date,
                &zero_date,
                SortKey::Created,
                ascending,
                FolderOrder::Mixed
            )
            .is_gt());
        }

        let mut zero_count = sort_entry("empty", true, None, None);
        zero_count.view.folders = "0".into();
        let unknown_count = sort_entry("pending", true, None, None);
        for ascending in [true, false] {
            assert!(compare_file_entries(
                &unknown_count,
                &zero_count,
                SortKey::Folders,
                ascending,
                FolderOrder::Mixed
            )
            .is_gt());
        }

        let mut percent_23 = sort_entry("23%", true, None, None);
        percent_23.view.volume_usage = "23%".into();
        let mut percent_100 = sort_entry("100%", true, None, None);
        percent_100.view.volume_usage = "100%".into();
        assert!(compare_file_entries(
            &percent_23,
            &percent_100,
            SortKey::PercentFull,
            true,
            FolderOrder::Mixed
        )
        .is_lt());

        let mut smaller_volume = sort_entry("small volume", true, None, None);
        let mut larger_volume = smaller_volume.clone();
        smaller_volume.volume_bytes = Some((1_000_001, 500_001));
        larger_volume.volume_bytes = Some((1_000_002, 500_002));
        for key in [SortKey::Size, SortKey::FreeSpace] {
            assert!(compare_file_entries(
                &smaller_volume,
                &larger_volume,
                key,
                true,
                FolderOrder::Mixed
            )
            .is_lt());
        }
        // Used bytes match, but the smaller volume has the higher percentage.
        for key in [SortKey::VolumeUsage, SortKey::PercentFull] {
            assert!(compare_file_entries(
                &smaller_volume,
                &larger_volume,
                key,
                true,
                FolderOrder::Mixed
            )
            .is_gt());
        }
    }

    #[test]
    fn folder_placement_is_independent_of_sort_direction() {
        let folder = sort_entry("Zulu folder", true, None, None);
        let file = sort_entry("Alpha file", false, None, None);
        for ascending in [true, false] {
            assert!(compare_file_entries(
                &folder,
                &file,
                SortKey::Name,
                ascending,
                FolderOrder::FoldersFirst
            )
            .is_lt());
        }
    }
}

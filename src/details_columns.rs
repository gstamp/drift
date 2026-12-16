//! The details view's column catalog, and normalisation of saved column order, widths and visibility.

use crate::SortKey;
use std::collections::{HashMap, HashSet};

pub(crate) const DETAILS_COLUMNS: [(&str, &str); 19] = [
    ("name", "Name"),
    ("status", "Status"),
    ("type", "Type"),
    ("modified", "Date Modified"),
    ("folders", "Folders"),
    ("files", "Files"),
    ("size", "Size"),
    ("created", "Date Created"),
    ("accessed", "Date Accessed"),
    ("volume_usage", "Volume Usage"),
    ("folder_usage", "Folder Usage"),
    ("free_space", "Free Space"),
    ("filesystem", "File System"),
    ("date_deleted", "Date Deleted"),
    ("original_location", "Original Location"),
    ("empty1", "Empty 1"),
    ("empty2", "Empty 2"),
    ("empty3", "Empty 3"),
    ("empty4", "Empty 4"),
];

pub(crate) const DETAILS_COLUMN_OPTIONS: [(&str, &str); 18] = [
    ("name", "Name"),
    ("status", "Status"),
    ("type", "Type"),
    ("size", "Size"),
    ("total_items", "Total Items"),
    ("created", "Date Created"),
    ("modified", "Date Modified"),
    ("accessed", "Date Accessed"),
    ("volume_usage", "Volume Usage"),
    ("folder_usage", "Folder Usage"),
    ("free_space", "Free Space"),
    ("filesystem", "File System"),
    ("date_deleted", "Date Deleted"),
    ("original_location", "Original Location"),
    ("empty1", "Empty 1"),
    ("empty2", "Empty 2"),
    ("empty3", "Empty 3"),
    ("empty4", "Empty 4"),
];

pub(crate) const THIS_PC_COLUMNS: [(&str, &str); 6] = [
    ("name", "Name"),
    ("type", "Type"),
    ("filesystem", "File System"),
    ("free_space", "Free Space"),
    ("size", "Size"),
    ("volume_usage", "Percent Full"),
];

pub(crate) fn default_details_column_width(column: &str) -> f32 {
    match column {
        "name" => 260.0,
        "status" => 48.0,
        "type" => 220.0,
        "modified" | "created" | "accessed" => 150.0,
        "folders" | "files" => 70.0,
        "size" | "volume_usage" | "folder_usage" => 110.0,
        "free_space" => 120.0,
        "filesystem" => 100.0,
        "date_deleted" => 150.0,
        "original_location" => 260.0,
        "empty1" | "empty2" | "empty3" | "empty4" => 90.0,
        _ => 100.0,
    }
}

pub(crate) fn this_pc_column_width(column: &str) -> f32 {
    match column {
        "name" => 360.0,
        "type" => 125.0,
        "filesystem" => 110.0,
        "free_space" | "size" => 130.0,
        "volume_usage" => 260.0,
        _ => 100.0,
    }
}

pub(crate) fn details_column_sort_key(column: &str) -> Option<SortKey> {
    match column {
        "name" => Some(SortKey::Name),
        "type" => Some(SortKey::Type),
        "modified" => Some(SortKey::Modified),
        "created" => Some(SortKey::Created),
        "accessed" => Some(SortKey::Accessed),
        "folders" => Some(SortKey::Folders),
        "files" => Some(SortKey::Files),
        "size" => Some(SortKey::Size),
        "volume_usage" => Some(SortKey::VolumeUsage),
        "percent_full" => Some(SortKey::PercentFull),
        "folder_usage" => Some(SortKey::FolderUsage),
        "free_space" => Some(SortKey::FreeSpace),
        "filesystem" => Some(SortKey::FileSystem),
        "date_deleted" => Some(SortKey::DateDeleted),
        "original_location" => Some(SortKey::OriginalLocation),
        "total_items" => Some(SortKey::TotalItems),
        _ => None,
    }
}

pub(crate) fn normalize_details_column_order(order: Option<&[String]>) -> Vec<String> {
    let mut normalized = Vec::new();
    let mut seen = HashSet::new();
    if let Some(order) = order {
        for column in order {
            if DETAILS_COLUMNS.iter().any(|(key, _)| *key == column) && seen.insert(column.as_str())
            {
                normalized.push(column.clone());
            }
        }
    }
    for (column, _) in DETAILS_COLUMNS {
        if seen.insert(column) {
            normalized.push(column.to_string());
        }
    }
    normalized
}

pub(crate) fn normalize_details_column_widths(
    widths: Option<&HashMap<String, f32>>,
) -> HashMap<String, f32> {
    widths
        .into_iter()
        .flat_map(|widths| widths.iter())
        .filter(|&(column, width)| {
            DETAILS_COLUMNS.iter().any(|(key, _)| *key == column) && width.is_finite()
        })
        .map(|(column, width)| (column.clone(), width.clamp(48.0, 900.0)))
        .collect()
}

pub(crate) fn normalize_hidden_details_columns(columns: Option<&[String]>) -> HashSet<String> {
    let Some(columns) = columns else {
        return [
            "created",
            "accessed",
            "volume_usage",
            "folder_usage",
            "free_space",
            "filesystem",
            "date_deleted",
            "original_location",
            "empty1",
            "empty2",
            "empty3",
            "empty4",
        ]
        .into_iter()
        .map(str::to_string)
        .collect();
    };
    columns
        .iter()
        .filter(|column| {
            column.as_str() != "name"
                && DETAILS_COLUMNS
                    .iter()
                    .any(|(key, _)| *key == column.as_str())
        })
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::normalize_details_column_widths;
    use std::collections::HashMap;

    #[test]
    fn column_widths_drop_unknown_and_non_finite_values_and_clamp_the_rest() {
        let widths = HashMap::from([
            ("name".to_string(), 10.0),
            ("size".to_string(), 5000.0),
            ("nope".to_string(), 200.0),
            ("type".to_string(), f32::NAN),
        ]);
        let normalized = normalize_details_column_widths(Some(&widths));
        assert_eq!(normalized.get("name"), Some(&48.0));
        assert_eq!(normalized.get("size"), Some(&900.0));
        assert!(!normalized.contains_key("nope"));
        assert!(!normalized.contains_key("type"));
    }
}

//! How a panel shows its folder: the sort, the folder order, the view mode, the
//! grouping, the grid size and the Details columns. These are settings the user
//! picks for the panel, not the folder's contents.

use crate::{FolderOrder, GroupBy, SortKey, ViewMode};
use std::collections::{HashMap, HashSet};

pub struct ViewOptions {
    pub sort_key: SortKey,
    pub sort_asc: bool,
    pub folder_order: FolderOrder,
    pub view: ViewMode,
    pub group_by: GroupBy,
    pub grid_size: String,
    pub details_column_order: Vec<String>,
    pub details_column_widths: HashMap<String, f32>,
    pub hidden_details_columns: HashSet<String>,
}

impl Default for ViewOptions {
    fn default() -> Self {
        Self {
            sort_key: SortKey::Name,
            sort_asc: true,
            folder_order: FolderOrder::FoldersFirst,
            view: ViewMode::Details,
            group_by: GroupBy::None,
            grid_size: "medium".to_string(),
            details_column_order: [
                "name",
                "type",
                "modified",
                "folders",
                "files",
                "size",
                "created",
                "accessed",
                "volume_usage",
                "folder_usage",
                "empty1",
                "empty2",
                "empty3",
                "empty4",
            ]
            .into_iter()
            .map(str::to_string)
            .collect(),
            details_column_widths: HashMap::new(),
            hidden_details_columns: [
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
            .collect(),
        }
    }
}

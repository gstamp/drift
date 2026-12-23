//! Shared vocabulary: small value types that several modules use. Nothing in
//! this module depends on the UI toolkit. Modules that used to define these types
//! re-export them at their old paths, so existing imports keep working.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

/// Which column the listing is sorted by.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum SortKey {
    Name,
    Type,
    Modified,
    Created,
    Accessed,
    Folders,
    Files,
    TotalItems,
    Size,
    VolumeUsage,
    PercentFull,
    FolderUsage,
    FreeSpace,
    FileSystem,
    DateDeleted,
    OriginalLocation,
}

/// How a panel shows its rows.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum ViewMode {
    Details,
    List,
    Grid,
    /// Photo timeline: images keep their own aspect ratio grouped by date;
    /// everything else stays visible in a tile grid after the timeline.
    Photos,
    Columns,
    Tree,
}

/// The column rows are grouped by.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum GroupBy {
    None,
    Name,
    Type,
    Size,
    Modified,
    Created,
    Accessed,
    TotalItems,
    VolumeUsage,
    FolderUsage,
    FreeSpace,
    FileSystem,
    DateDeleted,
    OriginalLocation,
}

/// Where folders sit relative to files.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum FolderOrder {
    FoldersFirst,
    FilesFirst,
    Mixed,
}

/// Which kinds of rows the listing shows.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum FilterMode {
    All,
    FoldersOnly,
    FilesOnly,
    LargeOnly,
}

/// File transfer direction for clipboard and drag-and-drop operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TransferMode {
    Copy,
    Move,
}

/// What to do with a Move source whose name already exists in the destination.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ConflictChoice {
    /// Replace the existing file. A folder merges into the existing folder,
    /// replacing files of the same name inside it.
    Replace,
    /// Leave the source where it is.
    Skip,
    /// Move it under a free name, such as `report (2).pdf`.
    KeepBoth,
}

/// The choice made for each clashing source, keyed by source path.
pub type ConflictResolution = HashMap<PathBuf, ConflictChoice>;

/// A Move source whose name is already taken in the destination.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NameClash {
    pub source: PathBuf,
    /// The item already in the destination is a folder.
    pub existing_is_folder: bool,
}

/// Identity of one leaf panel. Issued by an `IdGen<PanelId>` owned by the
/// app, so a number is never reused, even across saved-layout switches (P3.7).
#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(transparent)]
pub struct PanelId(u64);

impl PanelId {
    /// The number behind the ID, for planners that work on plain values.
    pub(crate) fn get(self) -> u64 {
        self.0
    }
}

impl From<u64> for PanelId {
    fn from(id: u64) -> Self {
        Self(id)
    }
}

impl std::fmt::Display for PanelId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// Identifies one tab across panels and moves. The app's `IdGen` issues them,
/// so an ID is unique within the app and not just within one panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct TabId(u64);

impl From<u64> for TabId {
    fn from(id: u64) -> Self {
        Self(id)
    }
}

impl std::fmt::Display for TabId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CloudAvailability {
    #[default]
    NotCloudFile,
    OnlineOnly,
    PartiallyAvailable,
    AvailableLocally,
    Unknown,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CloudSyncState {
    #[default]
    NotApplicable,
    InSync,
    NotInSync,
    Unknown,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CloudFileStatus {
    pub availability: CloudAvailability,
    pub sync: CloudSyncState,
    pub pinned: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct PortableAncestor {
    pub object_id: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct PortableItemRef {
    pub device_id: String,
    pub device_name: String,
    pub object_id: String,
    pub name: String,
    pub ancestors: Vec<PortableAncestor>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum MutationImpact {
    #[default]
    NoChange,
    Known {
        /// Directories whose immediate listings changed.
        locations: Vec<PathBuf>,
        location_keys: HashSet<String>,
        /// Successful path-to-path moves. These also invalidate both moved
        /// subtrees so open descendants are reloaded at their new locations.
        path_moves: Vec<(PathBuf, PathBuf)>,
        /// Other paths whose contents were removed, restored, or created.
        /// These are invalidated without remapping open paths.
        subtree_roots: Vec<PathBuf>,
        subtree_root_keys: HashSet<String>,
    },
    /// The operation may have changed files, but cannot identify the affected
    /// listing locations well enough for targeted invalidation.
    Unknown,
}

/// Identity of one row's location. A native path and a device object are
/// different kinds of thing, so they are different variants rather than one
/// string. Selections are keyed by it (P2.2).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Location {
    /// A path the Win32 file APIs can open.
    Native(PathBuf),
    /// An object on a portable device (WPD). It is never an OS path.
    Portable(crate::portable_devices::PortableItemRef),
    /// A Recycle Bin item, named by its Windows Shell item ID. The ID is not
    /// a filesystem path, so it never reaches the Win32 file APIs.
    Shell(String),
    /// A row with no path of its own in a listing with no folder, such as a
    /// drive in This PC. Named by the listing key and the row's name.
    Virtual(String),
}

impl Location {
    /// The location for a row named `name` in the listing `listing_key` that
    /// has no folder path.
    pub fn virtual_row(listing_key: &str, name: &str) -> Self {
        Self::Virtual(format!("{listing_key}\u{1f}{name}"))
    }

    /// The location of a listing row. A portable target wins over the path,
    /// because portable rows never have an OS path. In the Recycle Bin the
    /// row's path is a shell item ID, so the row is a `Shell` location.
    #[cfg(test)]
    pub fn of_row(
        path: Option<&std::path::Path>,
        portable: Option<&crate::portable_devices::PortableItemRef>,
        in_recycle_bin: bool,
    ) -> Option<Self> {
        match (portable, path) {
            (Some(item), _) => Some(Self::Portable(item.clone())),
            (None, Some(path)) if in_recycle_bin => {
                Some(Self::Shell(path.to_string_lossy().into_owned()))
            }
            (None, Some(path)) => Some(Self::Native(path.to_path_buf())),
            (None, None) => None,
        }
    }

    /// The OS path, for native locations only.
    pub fn native_path(&self) -> Option<&std::path::Path> {
        match self {
            Self::Native(path) => Some(path),
            Self::Portable(_) | Self::Shell(_) | Self::Virtual(_) => None,
        }
    }

    /// The shell item ID, for Recycle Bin locations only.
    #[cfg(test)]
    pub fn shell_item_id(&self) -> Option<&str> {
        match self {
            Self::Shell(id) => Some(id),
            Self::Native(_) | Self::Portable(_) | Self::Virtual(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::portable_devices::PortableItemRef;

    #[test]
    fn a_native_row_has_a_native_location_and_a_path() {
        let location =
            Location::of_row(Some(std::path::Path::new("C:/a/b.txt")), None, false).unwrap();
        assert_eq!(location, Location::Native(PathBuf::from("C:/a/b.txt")));
        assert_eq!(
            location.native_path(),
            Some(std::path::Path::new("C:/a/b.txt"))
        );
    }

    #[test]
    fn a_portable_row_is_portable_even_with_a_path_present() {
        let item = PortableItemRef::device_root("dev", "Phone").child("obj", "Pics");
        let location =
            Location::of_row(Some(std::path::Path::new("ignored")), Some(&item), false).unwrap();
        assert_eq!(location, Location::Portable(item));
        assert_eq!(location.native_path(), None);
    }

    #[test]
    fn a_row_with_neither_has_no_location() {
        assert_eq!(Location::of_row(None, None, false), None);
        assert_eq!(Location::of_row(None, None, true), None);
    }

    #[test]
    fn a_recycle_bin_row_is_a_shell_location_with_its_item_id() {
        let id = r"::{645FF040-5081-101B-9F08-00AA002F954E}\::{1}\item-1";
        let location = Location::of_row(Some(std::path::Path::new(id)), None, true).unwrap();
        assert_eq!(location, Location::Shell(id.to_string()));
        assert_eq!(location.shell_item_id(), Some(id));
        assert_eq!(location.native_path(), None);
    }
}

/// The rows a panel has selected, keyed by location. This is the one
/// selection for every view (P2.2): Details, List and Grid rows, Tree rows and
/// Columns rows all name their row by `Location`. The anchor is where a range
/// selection starts, and also the keyboard cursor. Views turn these into row
/// positions when they draw, so a selection survives a view switch and a reload
/// that keeps the same rows.
#[derive(Clone, Debug, Default)]
pub struct Selection {
    items: Vec<Location>,
    set: HashSet<Location>,
    anchor: Option<Location>,
}

impl PartialEq for Selection {
    fn eq(&self, other: &Self) -> bool {
        self.items == other.items && self.anchor == other.anchor
    }
}

impl Eq for Selection {}

impl Selection {
    pub fn new() -> Self {
        Self::default()
    }

    /// The selected locations, in the order they were added.
    pub fn items(&self) -> &[Location] {
        &self.items
    }

    pub fn contains(&self, location: &Location) -> bool {
        self.set.contains(location)
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn first(&self) -> Option<&Location> {
        self.items.first()
    }

    pub fn anchor(&self) -> Option<&Location> {
        self.anchor.as_ref()
    }

    /// Moves the anchor (the keyboard cursor) without changing what is selected.
    pub fn set_anchor(&mut self, anchor: Option<Location>) {
        self.anchor = anchor;
    }

    /// Replaces the selection with one location, which becomes the anchor.
    pub fn select_only(&mut self, location: Location) {
        self.items.clear();
        self.set.clear();
        self.insert(location.clone());
        self.anchor = Some(location);
    }

    /// Adds `location` at the end unless it is already selected. The anchor stays.
    pub fn insert(&mut self, location: Location) -> bool {
        if self.set.insert(location.clone()) {
            self.items.push(location);
            true
        } else {
            false
        }
    }

    /// Removes `location`. Returns whether it was selected. The anchor stays.
    pub fn remove(&mut self, location: &Location) -> bool {
        if self.set.remove(location) {
            self.items.retain(|item| item != location);
            true
        } else {
            false
        }
    }

    /// Adds or removes one location, as Ctrl+click does. The anchor moves to it.
    pub fn toggle(&mut self, location: Location) {
        if !self.remove(&location) {
            self.insert(location.clone());
        }
        self.anchor = Some(location);
    }

    /// Adds every location in `locations` that is not already selected.
    pub fn extend(&mut self, locations: impl IntoIterator<Item = Location>) {
        for location in locations {
            self.insert(location);
        }
    }

    /// Drops every selected location that `keep` rejects, and the anchor too
    /// when `keep` rejects it. Used when the rows change, for example after a
    /// delete or a filter.
    pub fn retain(&mut self, mut keep: impl FnMut(&Location) -> bool) {
        let set = &mut self.set;
        self.items.retain(|item| {
            let kept = keep(item);
            if !kept {
                set.remove(item);
            }
            kept
        });
        if self.anchor.as_ref().is_some_and(|anchor| !keep(anchor)) {
            self.anchor = None;
        }
    }

    pub fn clear(&mut self) {
        self.items.clear();
        self.set.clear();
        self.anchor = None;
    }

    /// Replaces the items and the anchor. Duplicates keep their first place.
    pub fn replace(&mut self, items: impl IntoIterator<Item = Location>, anchor: Option<Location>) {
        self.items.clear();
        self.set.clear();
        self.extend(items);
        self.anchor = anchor;
    }

    /// The selected native paths, in selection order. Tree and Columns rows are
    /// always native.
    pub fn native_paths(&self) -> Vec<PathBuf> {
        self.items
            .iter()
            .filter_map(|item| item.native_path().map(PathBuf::from))
            .collect()
    }

    pub fn contains_path(&self, path: &std::path::Path) -> bool {
        self.set.contains(&Location::Native(path.to_path_buf()))
    }

    pub fn anchor_path(&self) -> Option<PathBuf> {
        self.anchor
            .as_ref()
            .and_then(|anchor| anchor.native_path().map(PathBuf::from))
    }

    /// Replaces the selection with native `paths`, anchored at `anchor`.
    pub fn replace_paths(
        &mut self,
        paths: impl IntoIterator<Item = PathBuf>,
        anchor: Option<PathBuf>,
    ) {
        self.replace(
            paths.into_iter().map(Location::Native),
            anchor.map(Location::Native),
        );
    }
}

#[cfg(test)]
mod selection_tests {
    use super::*;

    fn native(name: &str) -> Location {
        Location::Native(PathBuf::from(format!("C:/d/{name}")))
    }

    #[test]
    fn select_only_replaces_the_selection_and_sets_anchor_and_focus() {
        let mut selection = Selection::new();
        selection.toggle(native("a"));
        selection.toggle(native("b"));
        selection.select_only(native("c"));
        assert_eq!(selection.items(), &[native("c")]);
        assert_eq!(selection.anchor(), Some(&native("c")));
    }

    #[test]
    fn toggle_adds_then_removes_and_moves_the_focus() {
        let mut selection = Selection::new();
        selection.toggle(native("a"));
        selection.toggle(native("b"));
        assert_eq!(selection.len(), 2);
        assert_eq!(selection.anchor(), Some(&native("b")));
        selection.toggle(native("a"));
        assert_eq!(selection.items(), &[native("b")]);
        assert_eq!(selection.anchor(), Some(&native("a")));
    }

    #[test]
    fn retain_drops_rows_that_no_longer_exist_including_anchor_and_focus() {
        let mut selection = Selection::new();
        selection.toggle(native("a"));
        selection.toggle(native("b"));
        // b was the anchor, so dropping it clears the anchor too.
        selection.retain(|location| *location != native("b"));
        assert_eq!(selection.items(), &[native("a")]);
        assert!(selection.contains(&native("a")));
        assert!(!selection.contains(&native("b")));
        assert_eq!(selection.anchor(), None);
    }

    #[test]
    fn a_portable_and_a_native_location_with_the_same_name_are_different_selections() {
        let item = crate::portable_devices::PortableItemRef::device_root("dev", "Phone");
        let mut selection = Selection::new();
        selection.toggle(native("Phone"));
        assert!(!selection.contains(&Location::Portable(item)));
    }
}

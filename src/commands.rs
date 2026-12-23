//! Command catalog and keymap: the commands Drift can run, their default
//! bindings, and the rules for matching keystrokes and palette search.

use std::time::{Duration, Instant};

/// Every command in the catalog, with the stable string ID that settings.json
/// stores. `Command::from_id` is the only way a saved ID becomes a command.
macro_rules! command_catalog {
    ($($variant:ident => $id:literal,)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub(crate) enum Command {
            $($variant,)*
        }

        impl Command {
            #[cfg(test)]
            pub(crate) const ALL: &'static [Command] = &[$(Command::$variant,)*];

            pub(crate) const fn id(self) -> &'static str {
                match self {
                    $(Command::$variant => $id,)*
                }
            }

            pub(crate) fn from_id(id: &str) -> Option<Self> {
                match id {
                    $($id => Some(Command::$variant),)*
                    _ => None,
                }
            }
        }
    };
}

impl std::fmt::Display for Command {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.id())
    }
}

command_catalog! {
    PreviewToggle => "preview.toggle",
    PaletteOpen => "palette.open",
    SelectionToggleCursor => "selection.toggle-cursor",
    SelectionCursorUp => "selection.cursor-up",
    SelectionCursorDown => "selection.cursor-down",
    TabNew => "tab.new",
    TabDuplicate => "tab.duplicate",
    TabDuplicateWindow => "tab.duplicate-window",
    TabMoveLeft => "tab.move-left",
    TabMoveRight => "tab.move-right",
    TabClose => "tab.close",
    TabCloseLeft => "tab.close-left",
    TabCloseRight => "tab.close-right",
    TabCloseOthers => "tab.close-others",
    TabCloseAll => "tab.close-all",
    TabReopen => "tab.reopen",
    TabSearch => "tab.search",
    TabFirst => "tab.first",
    TabLast => "tab.last",
    TabNext => "tab.next",
    TabSelect1 => "tab.select-1",
    TabSelect2 => "tab.select-2",
    TabSelect3 => "tab.select-3",
    TabSelect4 => "tab.select-4",
    TabSelect5 => "tab.select-5",
    TabSelect6 => "tab.select-6",
    TabSelect7 => "tab.select-7",
    TabSelect8 => "tab.select-8",
    TabSelect9 => "tab.select-9",
    PanelSplitV => "panel.split-v",
    PanelSplitH => "panel.split-h",
    PanelFocusLeft => "panel.focus-left",
    PanelFocusRight => "panel.focus-right",
    PanelFocusUp => "panel.focus-up",
    PanelFocusDown => "panel.focus-down",
    PanelEqualizeAll => "panel.equalize-all",
    PanelEqualizeSiblings => "panel.equalize-siblings",
    PanelClose => "panel.close",
    ViewDetails => "view.details",
    ViewList => "view.list",
    ViewGrid => "view.grid",
    ViewPhotos => "view.photos",
    ViewColumns => "view.columns",
    ViewTree => "view.tree",
    GroupNone => "group.none",
    GroupName => "group.name",
    GroupType => "group.type",
    GroupSize => "group.size",
    GroupModified => "group.modified",
    GroupCreated => "group.created",
    GroupAccessed => "group.accessed",
    GroupTotalItems => "group.total-items",
    GroupVolumeUsage => "group.volume-usage",
    GroupFolderUsage => "group.folder-usage",
    GroupFreeSpace => "group.free-space",
    GroupFilesystem => "group.filesystem",
    GroupDateDeleted => "group.date-deleted",
    GroupOriginalLocation => "group.original-location",
    GroupExpandAll => "group.expand-all",
    GroupCollapseAll => "group.collapse-all",
    SortName => "sort.name",
    SortType => "sort.type",
    SortDate => "sort.date",
    SortCreated => "sort.created",
    SortAccessed => "sort.accessed",
    SortTotalItems => "sort.total-items",
    SortFolders => "sort.folders",
    SortFiles => "sort.files",
    SortVolumeUsage => "sort.volume-usage",
    SortPercentFull => "sort.percent-full",
    SortFolderUsage => "sort.folder-usage",
    SortFreeSpace => "sort.free-space",
    SortFilesystem => "sort.filesystem",
    SortSize => "sort.size",
    SortDateDeleted => "sort.date-deleted",
    SortOriginalLocation => "sort.original-location",
    SortCycleFolderOrder => "sort.cycle-folder-order",
    FilterAll => "filter.all",
    FilterFiles => "filter.files",
    VisibilityFilesToggle => "visibility.files.toggle",
    FilterFolders => "filter.folders",
    VisibilityFoldersToggle => "visibility.folders.toggle",
    FilterLarge => "filter.large",
    HiddenToggle => "hidden.toggle",
    SystemFilesToggle => "system-files.toggle",
    ExtensionsToggle => "extensions.toggle",
    RecentsHighlightToggle => "recents.highlight.toggle",
    SidebarQuickAccessToggle => "sidebar.quick-access.toggle",
    SchemeTidewater => "scheme.tidewater",
    SchemeTidewaterDark => "scheme.tidewater-dark",
    SchemeSirius => "scheme.sirius",
    SchemeAltair => "scheme.altair",
    SchemeSystem => "scheme.system",
    DensityCycle => "density.cycle",
    NavigationUp => "navigation.up",
    NavigationBack => "navigation.back",
    NavigationFolderDropdown => "navigation.folder-dropdown",
    NavigationForward => "navigation.forward",
    GotoOpen => "goto.open",
    SearchOpen => "search.open",
    SearchFuzzy => "search.fuzzy",
    ListingSubfolders => "listing.subfolders",
    FilterFocus => "filter.focus",
    InspectorLayout => "inspector.layout",
    ContentZoomIn => "content.zoom-in",
    ContentZoomOut => "content.zoom-out",
    RenameOpen => "rename.open",
    RenameBatch => "rename.batch",
    RenameSequential => "rename.sequential",
    RenameNext => "rename.next",
    RenamePrevious => "rename.previous",
    RenameInsertId => "rename.insert-id",
    RenameInsertCurrentDate => "rename.insert-current-date",
    RenameInsertCreatedDate => "rename.insert-created-date",
    RenameInsertModifiedDate => "rename.insert-modified-date",
    FileOpen => "file.open",
    FileCopy => "file.copy",
    FileCut => "file.cut",
    FilePaste => "file.paste",
    FilePasteShortcut => "file.paste-shortcut",
    FileDuplicate => "file.duplicate",
    FileExtractHere => "file.extract-here",
    FileExtractFolder => "file.extract-folder",
    FileCompress => "file.compress",
    FileUndo => "file.undo",
    FileRedo => "file.redo",
    FileCopyNextPanel => "file.copy-next-panel",
    FileCopyPreviousPanel => "file.copy-previous-panel",
    FileMoveNextPanel => "file.move-next-panel",
    FileMovePreviousPanel => "file.move-previous-panel",
    FileDelete => "file.delete",
    FilePermanentDelete => "file.permanent-delete",
    FileEmptyTrash => "file.empty-trash",
    OperationsShow => "operations.show",
    FileRestoreTrash => "file.restore-trash",
    FileRestoreTrashAll => "file.restore-trash-all",
    FileNewFolder => "file.new-folder",
    FileNewFile => "file.new-file",
    Refresh => "refresh",
    FileCopyPath => "file.copy-path",
    FileCopyPathSmart => "file.copy-path-smart",
    ConfigCreate => "config.create",
    SetupOpen => "setup.open",
    FileTerminal => "file.terminal",
    FileProperties => "file.properties",
    FileReveal => "file.reveal",
    FilePin => "file.pin",
    BookmarkToggle => "bookmark.toggle",
    InspectorToggle => "inspector.toggle",
    GitStatusRefresh => "git.status.refresh",
    OptionsOpen => "options.open",
    LayoutLoad => "layout.load",
    LayoutSave => "layout.save",
    LayoutReset => "layout.reset",
    QuickOpen => "quick.open",
    InspectorDetails => "inspector.details",
    InspectorWordWrap => "inspector.word-wrap",
    InspectorWhitespace => "inspector.whitespace",
    InspectorLineNumbers => "inspector.line-numbers",
    InspectorFilter => "inspector.filter",
    InspectorImageMinimap => "inspector.image-minimap",
    InspectorImageScale => "inspector.image-scale",
    StateClearBookmarks => "state.clear-bookmarks",
    StateClearRecents => "state.clear-recents",
    StateClearFolderViews => "state.clear-folder-views",
    FullscreenToggle => "fullscreen.toggle",
    ServerAdd => "server.add",
    ServerSignIn => "server.sign-in",
    ServerRemove => "server.remove",
}

pub(crate) const KEY_SEQUENCE_TIMEOUT: Duration = Duration::from_secs(2);

pub(crate) fn shortcut_sequence_candidates(
    pending: Option<(&str, Instant)>,
    stroke: &str,
    now: Instant,
) -> Vec<String> {
    let mut candidates = Vec::with_capacity(2);
    if let Some((prefix, _started)) =
        pending.filter(|(_, started)| now.duration_since(*started) <= KEY_SEQUENCE_TIMEOUT)
    {
        candidates.push(format!("{prefix}, {stroke}"));
    }
    if candidates
        .last()
        .is_none_or(|candidate| candidate != stroke)
    {
        candidates.push(stroke.to_string());
    }
    candidates
}

/// The commands the keystroke table lists, with their labels.
pub(crate) fn keymap_actions() -> Vec<(Command, &'static str)> {
    let mut actions = vec![
        (Command::PreviewToggle, "Preview file"),
        (Command::PaletteOpen, "Command palette"),
    ];
    actions.extend(palette_actions());
    actions
}

/// The Tab-select commands, in order: `TAB_SELECT[n]` selects tab `n + 1`.
const TAB_SELECT: [Command; 9] = [
    Command::TabSelect1,
    Command::TabSelect2,
    Command::TabSelect3,
    Command::TabSelect4,
    Command::TabSelect5,
    Command::TabSelect6,
    Command::TabSelect7,
    Command::TabSelect8,
    Command::TabSelect9,
];

/// The default binding of each command that has one.
pub(crate) fn default_keymap() -> std::collections::HashMap<Command, String> {
    let defaults = [
        (Command::PreviewToggle, "space"),
        (Command::PaletteOpen, "ctrl-shift-p"),
        (Command::GotoOpen, "ctrl-p | ctrl-l"),
        (Command::NavigationFolderDropdown, "alt-down"),
        (Command::SearchOpen, "ctrl-shift-f"),
        (Command::ListingSubfolders, "ctrl-e"),
        (Command::FilterFocus, "ctrl-f | / | f3"),
        (Command::InspectorLayout, "ctrl-shift-i"),
        (Command::InspectorToggle, "ctrl-i"),
        (Command::OptionsOpen, "ctrl-\\"),
        (Command::NavigationUp, "alt-up | backspace"),
        (Command::NavigationBack, "alt-left"),
        (Command::NavigationForward, "alt-right"),
        (Command::RenameOpen, "f2"),
        (Command::Refresh, "f5"),
        (Command::TabNew, "ctrl-t"),
        (Command::TabDuplicateWindow, "ctrl-n"),
        (Command::TabClose, "ctrl-w | ctrl-f4"),
        (Command::TabCloseAll, "ctrl-shift-w"),
        (Command::TabMoveLeft, "ctrl-shift-pageup"),
        (Command::TabMoveRight, "ctrl-shift-pagedown"),
        (Command::TabReopen, "ctrl-shift-t"),
        (Command::TabSearch, "ctrl-shift-a"),
        (Command::TabNext, "ctrl-tab"),
        (Command::SelectionToggleCursor, "shift-space"),
        (Command::SelectionCursorUp, "ctrl-up"),
        (Command::SelectionCursorDown, "ctrl-down"),
        (Command::FileCopy, "ctrl-c | ctrl-insert"),
        (Command::FileCut, "ctrl-x"),
        (Command::FilePaste, "ctrl-v"),
        (Command::FileUndo, "ctrl-z"),
        (Command::FileRedo, "ctrl-y | ctrl-shift-z"),
        (Command::FileDelete, "delete"),
        (Command::FilePermanentDelete, "shift-delete"),
        (Command::FileNewFolder, "ctrl-shift-n"),
        (Command::FileNewFile, "ctrl-alt-n"),
        (Command::BookmarkToggle, "ctrl-d"),
        (Command::FullscreenToggle, "f11"),
    ];
    let mut defaults: std::collections::HashMap<Command, String> = defaults
        .into_iter()
        .map(|(command, binding)| (command, binding.to_string()))
        .collect();
    for (index, command) in TAB_SELECT.into_iter().enumerate() {
        let number = index + 1;
        defaults.insert(command, format!("ctrl-{number} | ctrl-numpad{number}"));
    }
    // Every command the keystroke table lists is present, with an empty
    // binding when it has no default.
    keymap_actions()
        .into_iter()
        .map(|(command, _)| {
            let binding = defaults.get(&command).cloned().unwrap_or_default();
            (command, binding)
        })
        .collect()
}

/// The bindings in effect: the defaults, with the user's saved overrides on
/// top. Only known command IDs are applied. A saved ID that Drift does not
/// have (a command that was renamed or removed) is kept in `unknown`, so the
/// options panel can report it and a save writes it back rather than losing it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Keymap {
    bindings: std::collections::HashMap<Command, String>,
    unknown: std::collections::BTreeMap<String, String>,
}

impl Keymap {
    pub(crate) fn from_saved(saved: &std::collections::HashMap<String, String>) -> Self {
        let mut bindings = default_keymap();
        let mut unknown = std::collections::BTreeMap::new();
        for (id, binding) in saved {
            match Command::from_id(id) {
                Some(command) if !is_legacy_keymap_default(command, binding) => {
                    bindings.insert(command, binding.clone());
                }
                Some(_) => {}
                None => {
                    unknown.insert(id.clone(), binding.clone());
                }
            }
        }
        Self { bindings, unknown }
    }

    pub(crate) fn get(&self, command: Command) -> Option<&String> {
        self.bindings.get(&command)
    }

    /// The binding for an ID given as a string. For UI helpers whose key is a
    /// string: tooltips with literal IDs, and rows whose ID may be a tab, a
    /// shell action or a layout rather than a command. Those have no binding,
    /// and neither does an empty ID.
    pub(crate) fn binding_for_id(&self, id: &str) -> Option<&String> {
        self.get(Command::from_id(id)?)
    }

    pub(crate) fn insert(&mut self, command: Command, binding: String) {
        self.bindings.insert(command, binding);
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = (Command, &String)> {
        self.bindings
            .iter()
            .map(|(command, binding)| (*command, binding))
    }

    pub(crate) fn values(&self) -> impl Iterator<Item = &String> {
        self.bindings.values()
    }

    /// Saved IDs that no command has, with their saved bindings, sorted by ID.
    pub(crate) fn unknown(&self) -> impl Iterator<Item = (&str, &str)> {
        self.unknown
            .iter()
            .map(|(action, binding)| (action.as_str(), binding.as_str()))
    }

    /// The map to write to settings.json: every binding, then the unknown IDs
    /// exactly as they were saved.
    pub(crate) fn to_saved(&self) -> std::collections::HashMap<String, String> {
        let mut saved: std::collections::HashMap<String, String> = self
            .bindings
            .iter()
            .map(|(command, binding)| (command.id().to_string(), binding.clone()))
            .collect();
        saved.extend(self.unknown.iter().map(|(a, b)| (a.clone(), b.clone())));
        saved
    }
}

pub(crate) fn is_legacy_keymap_default(command: Command, binding: &str) -> bool {
    matches!(
        (command, binding),
        (Command::GotoOpen, "ctrl-l")
            | (Command::TabClose, "ctrl-w")
            | (Command::TabCloseAll, "")
            | (Command::FileCopy, "ctrl-c")
    )
}

pub(crate) fn shortcut_aliases(binding: &str) -> impl Iterator<Item = &str> {
    binding
        .split('|')
        .map(str::trim)
        .filter(|alias| !alias.is_empty())
}

pub(crate) fn shortcuts_overlap(left: &str, right: &str) -> bool {
    let left = left.trim().to_ascii_lowercase();
    let right = right.trim().to_ascii_lowercase();
    let is_prefix = |shorter: &str, longer: &str| {
        longer
            .strip_prefix(shorter)
            .is_some_and(|remainder| remainder.starts_with(", "))
    };
    left == right || is_prefix(&left, &right) || is_prefix(&right, &left)
}

/// All palette actions as (id, label) pairs.
pub(crate) fn palette_actions() -> Vec<(Command, &'static str)> {
    vec![
        (
            Command::SelectionToggleCursor,
            "Select or deselect current item",
        ),
        (
            Command::SelectionCursorUp,
            "Move cursor up without selecting",
        ),
        (
            Command::SelectionCursorDown,
            "Move cursor down without selecting",
        ),
        (Command::TabNew, "Open in new tab"),
        (Command::TabDuplicate, "Duplicate current tab"),
        (Command::TabDuplicateWindow, "Duplicate tab in new window"),
        (Command::TabMoveLeft, "Move active tab left"),
        (Command::TabMoveRight, "Move active tab right"),
        (Command::TabClose, "Close tab"),
        (Command::TabCloseLeft, "Close tabs to the left"),
        (Command::TabCloseRight, "Close tabs to the right"),
        (Command::TabCloseOthers, "Close other tabs"),
        (Command::TabCloseAll, "Close all tabs in panel"),
        (Command::TabReopen, "Reopen recently closed tab"),
        (Command::TabSearch, "Search Tabs"),
        (Command::TabFirst, "Select first tab"),
        (Command::TabLast, "Select last tab"),
        (Command::TabNext, "Select next tab"),
        (Command::TabSelect1, "Select tab 1"),
        (Command::TabSelect2, "Select tab 2"),
        (Command::TabSelect3, "Select tab 3"),
        (Command::TabSelect4, "Select tab 4"),
        (Command::TabSelect5, "Select tab 5"),
        (Command::TabSelect6, "Select tab 6"),
        (Command::TabSelect7, "Select tab 7"),
        (Command::TabSelect8, "Select tab 8"),
        (Command::TabSelect9, "Select tab 9"),
        (Command::PanelSplitV, "Split panel side by side"),
        (Command::PanelSplitH, "Split panel stacked"),
        (Command::PanelFocusLeft, "Select panel to the left"),
        (Command::PanelFocusRight, "Select panel to the right"),
        (Command::PanelFocusUp, "Select panel above"),
        (Command::PanelFocusDown, "Select panel below"),
        (Command::PanelEqualizeAll, "Even All Panels"),
        (Command::PanelEqualizeSiblings, "Even Panel Siblings"),
        (Command::PanelClose, "Close this panel"),
        (Command::ViewDetails, "View as details"),
        (Command::ViewList, "View as list"),
        (Command::ViewGrid, "View as grid"),
        (Command::ViewPhotos, "View as photos"),
        (Command::ViewColumns, "View as columns"),
        (Command::ViewTree, "View as tree"),
        (Command::GroupNone, "Group: none"),
        (Command::GroupName, "Group by name"),
        (Command::GroupType, "Group by type"),
        (Command::GroupSize, "Group by size"),
        (Command::GroupModified, "Group by modified date"),
        (Command::GroupCreated, "Group by date created"),
        (Command::GroupAccessed, "Group by date accessed"),
        (Command::GroupTotalItems, "Group by total items"),
        (Command::GroupVolumeUsage, "Group by volume usage"),
        (Command::GroupFolderUsage, "Group by folder usage"),
        (Command::GroupFreeSpace, "Group by free space"),
        (Command::GroupFilesystem, "Group by file system"),
        (Command::GroupDateDeleted, "Group by date deleted"),
        (Command::GroupOriginalLocation, "Group by original location"),
        (Command::GroupExpandAll, "Expand all groups"),
        (Command::GroupCollapseAll, "Collapse all groups"),
        (Command::SortName, "Sort by name"),
        (Command::SortType, "Sort by type"),
        (Command::SortDate, "Sort by date"),
        (Command::SortCreated, "Sort by date created"),
        (Command::SortAccessed, "Sort by date accessed"),
        (Command::SortTotalItems, "Sort by total items"),
        (Command::SortFolders, "Sort by folder count"),
        (Command::SortFiles, "Sort by file count"),
        (Command::SortVolumeUsage, "Sort by volume usage"),
        (Command::SortPercentFull, "Sort by percent full"),
        (Command::SortFolderUsage, "Sort by folder usage"),
        (Command::SortFreeSpace, "Sort by free space"),
        (Command::SortFilesystem, "Sort by file system"),
        (Command::SortSize, "Sort by size"),
        (Command::SortDateDeleted, "Sort by date deleted"),
        (Command::SortOriginalLocation, "Sort by original location"),
        (Command::SortCycleFolderOrder, "Cycle folder and file order"),
        (Command::FilterAll, "Show all items"),
        (Command::FilterFiles, "Toggle files"),
        (Command::VisibilityFilesToggle, "Toggle files visibility"),
        (Command::FilterFolders, "Show folders only"),
        (
            Command::VisibilityFoldersToggle,
            "Toggle folders visibility",
        ),
        (Command::FilterLarge, "Show large items"),
        (Command::HiddenToggle, "Toggle hidden files"),
        (Command::SystemFilesToggle, "Toggle system files"),
        (Command::ExtensionsToggle, "Toggle file extensions"),
        (Command::RecentsHighlightToggle, "Highlight recents"),
        (Command::SidebarQuickAccessToggle, "Toggle Quick Access"),
        (Command::SchemeTidewater, "Scheme: Tidewater"),
        (Command::SchemeTidewaterDark, "Scheme: Tidewater Dark"),
        (Command::SchemeSirius, "Scheme: Sirius"),
        (Command::SchemeAltair, "Scheme: Altair"),
        (Command::SchemeSystem, "Scheme: System light/dark"),
        (Command::DensityCycle, "Cycle row density"),
        (Command::NavigationUp, "Go to parent folder"),
        (Command::NavigationBack, "Back in folder history"),
        (Command::NavigationFolderDropdown, "Open folder dropdown"),
        (Command::NavigationForward, "Forward in folder history"),
        (Command::GotoOpen, "Go to path..."),
        (Command::SearchOpen, "Search In Subfolders"),
        (Command::SearchFuzzy, "Fuzzy Search In Subfolders..."),
        (Command::ListingSubfolders, "Toggle Subfolders"),
        (Command::FilterFocus, "Filter"),
        (Command::InspectorLayout, "Toggle Inspector Layout"),
        (Command::ContentZoomIn, "Zoom In Content"),
        (Command::ContentZoomOut, "Zoom Out Content"),
        (Command::RenameOpen, "Rename selected items"),
        (Command::RenameBatch, "Rename using find and replace..."),
        (Command::RenameSequential, "Rename selected items in place"),
        (Command::RenameNext, "Apply rename and edit next file"),
        (
            Command::RenamePrevious,
            "Apply rename and edit previous file",
        ),
        (Command::RenameInsertId, "Insert Incremental ID"),
        (Command::RenameInsertCurrentDate, "Insert Current Date"),
        (Command::RenameInsertCreatedDate, "Insert File Create Date"),
        (
            Command::RenameInsertModifiedDate,
            "Insert File Last Modified Date",
        ),
        (Command::FileOpen, "Open selected item"),
        (Command::FileCopy, "Copy selected items"),
        (Command::FileCut, "Cut selected items"),
        (Command::FilePaste, "Paste files here"),
        (Command::FilePasteShortcut, "Paste shortcuts here"),
        (Command::FileDuplicate, "Duplicate selected files"),
        (Command::FileExtractHere, "Extract archive here"),
        (
            Command::FileExtractFolder,
            "Extract archive to its own folder",
        ),
        (Command::FileCompress, "Compress to ZIP file"),
        (Command::FileUndo, "Undo last file operation"),
        (Command::FileRedo, "Redo file operation"),
        (Command::FileCopyNextPanel, "Copy Files To Next Panel"),
        (
            Command::FileCopyPreviousPanel,
            "Copy Files To Previous Panel",
        ),
        (Command::FileMoveNextPanel, "Move Files To Next Panel"),
        (
            Command::FileMovePreviousPanel,
            "Move Files To Previous Panel",
        ),
        (Command::FileDelete, "Move selected items to Recycle Bin"),
        (
            Command::FilePermanentDelete,
            "Permanently delete selected items...",
        ),
        (Command::FileEmptyTrash, "Empty Recycle Bin..."),
        (Command::OperationsShow, "Show file operations"),
        (
            Command::FileRestoreTrash,
            "Restore selected Recycle Bin items",
        ),
        (
            Command::FileRestoreTrashAll,
            "Restore all Recycle Bin items",
        ),
        (Command::FileNewFolder, "New folder..."),
        (Command::FileNewFile, "New file..."),
        (Command::FileCopyPath, "Copy path"),
        (Command::FileCopyPathSmart, "Copy path (smart quoting)"),
        (Command::ConfigCreate, "Create default config file"),
        (Command::SetupOpen, "Drift Setup..."),
        (Command::FileTerminal, "Open in Terminal"),
        (Command::FileProperties, "Properties"),
        (Command::FileReveal, "Show in File Explorer"),
        (Command::FilePin, "Toggle bookmark for selected folder"),
        (
            Command::BookmarkToggle,
            "Toggle bookmark for current folder",
        ),
        (Command::InspectorToggle, "Toggle preview"),
        (Command::Refresh, "Refresh folder"),
        (Command::GitStatusRefresh, "Git Status"),
        (Command::OptionsOpen, "Options..."),
        (Command::LayoutLoad, "Load layout..."),
        (Command::LayoutSave, "Save current layout as..."),
        (Command::LayoutReset, "Reset layout"),
        (Command::QuickOpen, "Quick Commands"),
        (Command::InspectorDetails, "Inspector details"),
        (Command::InspectorWordWrap, "Inspector word wrap"),
        (Command::InspectorWhitespace, "Inspector whitespace"),
        (Command::InspectorLineNumbers, "Inspector line numbers"),
        (Command::InspectorFilter, "Filter Inspector content"),
        (
            Command::InspectorImageMinimap,
            "Toggle Inspector image minimap",
        ),
        (Command::InspectorImageScale, "Inspector image scale"),
        (Command::StateClearBookmarks, "Clear bookmarks"),
        (Command::StateClearRecents, "Clear recents"),
        (Command::StateClearFolderViews, "Clear folder views"),
        (Command::FullscreenToggle, "Fullscreen"),
        (Command::ServerAdd, "Add server..."),
        (Command::ServerSignIn, "Sign in to this server again..."),
        (Command::ServerRemove, "Sign out of this server..."),
    ]
}

pub(crate) fn fuzzy_command_score(label: &str, query: &str) -> Option<usize> {
    if query.is_empty() {
        return Some(0);
    }
    let label = label.to_lowercase();
    if let Some(index) = label.find(query) {
        return Some(index + query.len() + if index == 0 { 0 } else { 20 });
    }
    let mut chars = label.char_indices();
    let mut last = None;
    let mut first = None;
    for wanted in query.chars() {
        let (index, _) = chars.find(|(_, actual)| *actual == wanted)?;
        first.get_or_insert(index);
        last = Some(index);
    }
    Some(first.unwrap_or(0) + last.unwrap_or(0) + query.len() * 4 + 40)
}

pub(crate) fn palette_description(id: &str, label: &str) -> String {
    match id {
        "file.delete" => "Move selected items to the Recycle Bin".into(),
        "file.open" => "Open the focused selection".into(),
        "file.copy" => "Copy selected items to the clipboard".into(),
        "file.cut" => "Cut selected items for moving".into(),
        "file.paste" => "Paste clipboard items into this folder".into(),
        "file.extract-here" => "Extract the selected zip archives next to them".into(),
        "file.compress" => "Create a zip archive of the selected items beside them".into(),
        "file.extract-folder" => {
            "Extract each selected zip archive into a folder named after it".into()
        }
        "file.duplicate" => {
            "Copy selected files and folders into their own containing folders".into()
        }
        "inspector.word-wrap" => "Wrap long lines in the Inspector preview".into(),
        "inspector.whitespace" => "Show spaces and tabs in the Inspector preview".into(),
        "inspector.line-numbers" => "Show line numbers in the Inspector preview".into(),
        "inspector.filter" => "Filter lines in the selected text preview".into(),
        "inspector.image-scale" => "Switch between fit and actual-size image viewing".into(),
        "inspector.image-minimap" => "Show a compact full-image preview".into(),
        "quick.open" => "Open favorited commands in a compact popup".into(),
        "fullscreen.toggle" => "Toggle fullscreen window mode (F11)".into(),
        "file.pin" => {
            "Bookmark the selected folder, or the current folder when none is selected".into()
        }
        "bookmark.toggle" => "Add or remove a bookmark for the folder this panel shows".into(),
        "state.clear-bookmarks" => "Remove saved folder bookmarks".into(),
        "state.clear-recents" => "Remove recent folder and item history".into(),
        "state.clear-folder-views" => "Remove saved per-folder view settings".into(),
        "server.add" => "Connect to a Nextcloud or WebDAV server and show it in the sidebar".into(),
        "server.sign-in" => "Sign in again to the server the current panel shows".into(),
        "server.remove" => {
            "Sign out of the server the current panel shows and remove it from Drift".into()
        }
        _ => label.to_string(),
    }
}

#[cfg(test)]
mod keymap_tests {
    use super::*;
    use crate::config::Settings;

    /// The shipped fixture, with one saved binding for a command ID that
    /// Drift does not have, and one real override.
    fn fixture_with_unknown_id() -> Settings {
        let mut value: serde_json::Value =
            serde_json::from_str(include_str!("../fixtures/settings_current.json")).unwrap();
        value["keymap"] = serde_json::json!({
            "file.copy": "ctrl-shift-c",
            "file.renamed-away": "ctrl-q",
        });
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn an_unknown_command_id_loads_is_reported_and_leaves_other_bindings_working() {
        let settings = fixture_with_unknown_id();
        let keymap = Keymap::from_saved(&settings.keymap);

        assert_eq!(
            keymap.unknown().collect::<Vec<_>>(),
            vec![("file.renamed-away", "ctrl-q")]
        );
        assert!(Command::from_id("file.renamed-away").is_none());
        assert_eq!(
            keymap.get(Command::FileCopy).map(String::as_str),
            Some("ctrl-shift-c")
        );
        // Every other default binding is still in effect.
        assert_eq!(
            keymap.get(Command::FilePaste).map(String::as_str),
            Some("ctrl-v")
        );
        assert_eq!(
            keymap.get(Command::TabNew).map(String::as_str),
            Some("ctrl-t")
        );
        assert_eq!(keymap.iter().count(), default_keymap().len());
    }

    #[test]
    fn a_save_writes_the_unknown_id_back_unchanged() {
        let settings = fixture_with_unknown_id();
        let keymap = Keymap::from_saved(&settings.keymap);
        let saved = keymap.to_saved();

        assert_eq!(
            saved.get("file.renamed-away").map(String::as_str),
            Some("ctrl-q")
        );
        assert_eq!(
            saved.get("file.copy").map(String::as_str),
            Some("ctrl-shift-c")
        );
        // A second load reports the same ID, so it survives repeated saves.
        let reloaded = Keymap::from_saved(&saved);
        assert_eq!(reloaded.unknown().count(), 1);
    }

    #[test]
    fn a_legacy_default_in_the_saved_map_keeps_the_current_default() {
        let saved =
            std::collections::HashMap::from([("file.copy".to_string(), "ctrl-c".to_string())]);
        let keymap = Keymap::from_saved(&saved);
        assert_eq!(
            keymap.get(Command::FileCopy),
            default_keymap().get(&Command::FileCopy)
        );
    }

    #[test]
    fn the_palette_still_lists_every_command_that_has_a_binding_entry() {
        let keymap = Keymap::from_saved(&std::collections::HashMap::new());
        for (command, _) in palette_actions() {
            assert!(
                keymap.get(command).is_some(),
                "palette command {command} has no keymap entry"
            );
        }
    }

    #[test]
    fn every_catalog_id_round_trips_through_its_string() {
        for command in Command::ALL {
            assert_eq!(Command::from_id(command.id()), Some(*command));
        }
    }
}

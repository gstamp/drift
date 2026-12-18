//! Settings, color schemes and layout persistence for Drift.
//!
//! `Settings` lives as JSON in the OS config dir (decision D). The active
//! [`Palette`] is global so the tiny color helpers in `main.rs` keep their
//! shape while schemes change at runtime.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use gpui_kit::{point, px, rgb, size, App, Bounds, Rgba, WindowBounds};
use serde::{Deserialize, Serialize};

/// Full color set for one scheme, stored as hex ints for JSON.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Palette {
    pub main: u32,
    pub sidebar: u32,
    pub tabbar: u32,
    pub tab_active: u32,
    pub hover: u32,
    pub border: u32,
    pub text: u32,
    pub dim: u32,
    pub faint: u32,
    pub accent: u32,
    pub folder: u32,
    /// Window ground behind the panel and Inspector cards. Older custom
    /// schemes leave it out and use their sidebar color.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ground: Option<u32>,
    /// Fill for selected rows. Defaults to a tint of the accent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection: Option<u32>,
    /// Lighter back tab of the folder glyph. Defaults to the folder color.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_tab: Option<u32>,
}

/// Runtime colors. Built from [`Palette`] on load and on scheme change.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Resolved {
    pub main: Rgba,
    pub sidebar: Rgba,
    pub tabbar: Rgba,
    pub tab_active: Rgba,
    pub hover: Rgba,
    pub border: Rgba,
    pub text: Rgba,
    pub dim: Rgba,
    pub faint: Rgba,
    pub accent: Rgba,
    pub folder: Rgba,
    pub ground: Rgba,
    pub selection: Rgba,
    pub folder_tab: Rgba,
}

impl Palette {
    /// Sirius: light default matching the reference screenshots.
    pub fn sirius() -> Self {
        Self {
            main: 0xffffff,
            sidebar: 0xf7f7f5,
            tabbar: 0xededec,
            tab_active: 0xffffff,
            hover: 0xf0f0ef,
            border: 0xe2e2e2,
            text: 0x1a1a1a,
            dim: 0x555555,
            faint: 0x999999,
            accent: 0x0e81c5,
            folder: 0xd9a021,
            ground: None,
            selection: None,
            folder_tab: None,
        }
    }

    /// Altair: dark blue scheme.
    pub fn altair() -> Self {
        Self {
            main: 0x0f1a2a,
            sidebar: 0x0c1522,
            tabbar: 0x0a1220,
            tab_active: 0x0f1a2a,
            hover: 0x1b2b44,
            border: 0x24344d,
            text: 0xe8eef5,
            dim: 0x9db0c7,
            faint: 0x5f748f,
            accent: 0x2f9cf0,
            folder: 0xe8b93e,
            ground: None,
            selection: None,
            folder_tab: None,
        }
    }

    /// Tidewater: Drift's default light scheme. A sea-glass ground with
    /// near-white cards and a teal accent.
    pub fn tidewater() -> Self {
        Self {
            main: 0xfbfcfc,
            sidebar: 0xd7e2e2,
            tabbar: 0xd7e2e2,
            tab_active: 0xfbfcfc,
            hover: 0xeaf1f0,
            border: 0xdde7e6,
            text: 0x22343a,
            dim: 0x5d7378,
            faint: 0x83989c,
            accent: 0x0f7f80,
            folder: 0x2f9c95,
            ground: Some(0xd7e2e2),
            selection: Some(0xd3eae8),
            folder_tab: Some(0x7fcbc4),
        }
    }

    /// Tidewater Dark: the same structure on a deep blue-green ground.
    pub fn tidewater_dark() -> Self {
        Self {
            main: 0x121d20,
            sidebar: 0x0b1416,
            tabbar: 0x0b1416,
            tab_active: 0x121d20,
            hover: 0x1a2a2d,
            border: 0x1f2f32,
            text: 0xd5e4e4,
            dim: 0x8aa3a6,
            faint: 0x5f7877,
            accent: 0x3cc2bb,
            folder: 0x3cb3ab,
            ground: Some(0x0b1416),
            selection: Some(0x173c3b),
            folder_tab: Some(0x1f6e69),
        }
    }

    pub fn resolve(&self) -> Resolved {
        Resolved {
            main: rgb(self.main),
            sidebar: rgb(self.sidebar),
            tabbar: rgb(self.tabbar),
            tab_active: rgb(self.tab_active),
            hover: rgb(self.hover),
            border: rgb(self.border),
            text: rgb(self.text),
            dim: rgb(self.dim),
            faint: rgb(self.faint),
            accent: rgb(self.accent),
            folder: rgb(self.folder),
            ground: rgb(self.ground.unwrap_or(self.sidebar)),
            selection: self
                .selection
                .map_or_else(|| mix(rgb(self.main), rgb(self.accent), 0.16), rgb),
            folder_tab: rgb(self.folder_tab.unwrap_or(self.folder)),
        }
    }
}

/// Row density. Settings files store `compact`, `comfortable` or `spacious`;
/// an unknown value loads as the default.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Density {
    Compact,
    Spacious,
    #[default]
    #[serde(other)]
    Comfortable,
}

impl Density {
    /// The string this value has in the settings file and in element IDs.
    pub const fn key(self) -> &'static str {
        match self {
            Self::Compact => "compact",
            Self::Comfortable => "comfortable",
            Self::Spacious => "spacious",
        }
    }
}

/// Base text size: `small`, `normal` or `large`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FontSize {
    Small,
    Large,
    #[default]
    #[serde(other)]
    Normal,
}

impl FontSize {
    /// The string this value has in the settings file and in element IDs.
    pub const fn key(self) -> &'static str {
        match self {
            Self::Small => "small",
            Self::Normal => "normal",
            Self::Large => "large",
        }
    }
}

/// How image thumbnails scale inside their cells: `fit` or `fill`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThumbnailScale {
    Fill,
    #[default]
    #[serde(other)]
    Fit,
}

impl ThumbnailScale {
    /// The string this value has in the settings file and in element IDs.
    pub const fn key(self) -> &'static str {
        match self {
            Self::Fit => "fit",
            Self::Fill => "fill",
        }
    }
}

/// Action for an unmodified character key in a file listing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CharacterKeyAction {
    SelectTypedItem,
    TriggerHotkey,
    #[default]
    #[serde(other)]
    TypeInFilter,
}

/// Startup target: `last_session`, `folder` or `saved_layout`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StartupMode {
    Folder,
    SavedLayout,
    #[default]
    #[serde(other)]
    LastSession,
}

impl StartupMode {
    /// The string this value has in the settings file and in element IDs.
    pub const fn key(self) -> &'static str {
        match self {
            Self::LastSession => "last_session",
            Self::Folder => "folder",
            Self::SavedLayout => "saved_layout",
        }
    }
}

/// New tab target: `root`, `home` or `current`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NewTabShow {
    Root,
    Home,
    #[default]
    #[serde(other)]
    Current,
}

impl NewTabShow {
    /// The string this value has in the settings file and in element IDs.
    pub const fn key(self) -> &'static str {
        match self {
            Self::Root => "root",
            Self::Home => "home",
            Self::Current => "current",
        }
    }
}

/// Terminal opened by "Open in terminal".
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TerminalProfile {
    PowerShell,
    Cmd,
    Custom,
    #[default]
    #[serde(other)]
    WindowsTerminal,
}

impl TerminalProfile {
    /// The string this value has in the settings file and in element IDs.
    pub const fn key(self) -> &'static str {
        match self {
            Self::PowerShell => "powershell",
            Self::Cmd => "cmd",
            Self::Custom => "custom",
            Self::WindowsTerminal => "windows-terminal",
        }
    }
}

/// Persisted user settings.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Settings {
    /// Scheme name: "system" (Tidewater light or dark, following Windows),
    /// "tidewater", "tidewater-dark", "sirius", "altair", or a custom key in
    /// `schemes`.
    pub scheme: String,
    /// Row density: "compact", "comfortable" or "spacious".
    pub density: Density,
    /// Base text size, which also scales the UI's `rem`-sized spacing.
    #[serde(default = "default_font_size")]
    pub font_size: FontSize,
    /// Font family for the application interface; "system" leaves GPUI's default.
    #[serde(default = "default_app_font_family")]
    pub app_font_family: String,
    /// Whether GPUI component motion should use its normal durations.
    #[serde(default = "default_true")]
    pub animations_enabled: bool,
    /// Whether Drift attaches hover tooltips to controls.
    #[serde(default = "default_true")]
    pub tooltips_enabled: bool,
    /// Round the native window corners where the platform supports it.
    #[serde(default = "default_true")]
    pub round_corners: bool,
    /// Opacity for the contents of inactive panels (0.25..=1.0).
    #[serde(default = "default_inactive_panel_opacity")]
    pub inactive_panel_opacity: f32,
    /// User-favorited command palette action IDs shown in Quick Commands.
    #[serde(default)]
    pub favorite_commands: Vec<String>,
    /// Inspector text presentation preferences.
    #[serde(default)]
    pub inspector_word_wrap: bool,
    #[serde(default)]
    pub inspector_whitespace: bool,
    #[serde(default)]
    pub inspector_line_numbers: bool,
    /// Whether folder visits update the persistent Recents list.
    #[serde(default = "default_true")]
    pub track_recents: bool,
    /// Storage lifetime for recently accessed folders and items.
    /// `None` is accepted for older config files, where `track_recents` was
    /// the only control. New saves write `persistent`, `session`, or `never`.
    #[serde(default)]
    pub recent_storage: Option<String>,
    /// Mark recently opened files and folders in listings.
    #[serde(default)]
    pub highlight_recents: bool,
    /// Sort recently accessed files and folders before other listing entries.
    #[serde(default)]
    pub sort_recents_on_top: bool,
    /// Action for an unmodified character key in a file listing.
    #[serde(default = "default_character_key_action")]
    pub character_key_action: CharacterKeyAction,
    /// Whether recursive folder sizes are calculated on network locations.
    #[serde(default = "default_true")]
    pub calculate_network_folder_sizes: bool,
    /// Whether recursive folder sizes are calculated on local SSDs.
    #[serde(default = "default_true")]
    pub calculate_ssd_folder_sizes: bool,
    /// Whether recursive folder sizes are calculated on local HDDs.
    #[serde(default = "default_true")]
    pub calculate_hdd_folder_sizes: bool,
    /// Approximate decoded image asset cache budget in mebibytes.
    #[serde(default = "default_asset_cache_mb")]
    pub asset_cache_mb: u32,
    /// How image thumbnails scale inside their cells: "fit" or "fill".
    #[serde(default = "default_thumbnail_scale")]
    pub thumbnail_scale: ThumbnailScale,
    /// Whether image thumbnails load for files on local fixed disks.
    #[serde(default = "default_true")]
    pub load_thumbnails_local_disks: bool,
    #[serde(default = "default_true")]
    pub load_thumbnails_removable: bool,
    #[serde(default = "default_true")]
    pub load_thumbnails_network: bool,
    /// Font family for plain-text inspector previews; "system" leaves GPUI's default.
    #[serde(default = "default_inspector_text_font")]
    pub inspector_text_font: String,
    /// Font family for code inspector previews.
    #[serde(default = "default_inspector_code_font")]
    pub inspector_code_font: String,
    /// Show hidden files in listings.
    pub show_hidden: bool,
    /// Show Windows system files in listings.
    #[serde(default)]
    pub show_system_files: bool,
    /// Show Git status for files in visible panels.
    #[serde(default = "default_true")]
    pub show_git_status: bool,
    /// Show file extensions in file-name labels.
    #[serde(default = "default_true")]
    pub show_file_extensions: bool,
    /// Alternate Details row backgrounds for readability.
    #[serde(default = "default_true")]
    pub alternating_row_colors: bool,
    /// Show per-item selection checkbox affordances in file listings.
    #[serde(default = "default_true")]
    pub show_selection_boxes: bool,
    /// Open files and folders with one click instead of a double-click.
    #[serde(default)]
    pub single_click_to_open: bool,
    /// Run file-list item actions when the mouse button is pressed instead of released.
    #[serde(default)]
    pub act_on_press: bool,
    /// Navigate to the parent folder when double-clicking empty listing space.
    #[serde(default)]
    pub double_click_to_parent: bool,
    /// Open zip archives as read-only folders instead of handing them to Windows.
    #[serde(default = "default_true")]
    pub open_archives_in_drift: bool,
    /// Reverse the direction of mouse-wheel scrolling in Drift scroll areas.
    #[serde(default)]
    pub reverse_scroll_direction: bool,
    /// Allow vertical scrolling past the last listing row for extra space.
    #[serde(default)]
    pub scroll_beyond_last_item: bool,
    /// Retain previously visited subfolders after navigating to an ancestor.
    #[serde(default = "default_true")]
    pub show_path_breadcrumbs: bool,
    /// Trim paths from a recognized profile folder.
    /// Off by default so the full path shows.
    #[serde(default)]
    pub compact_paths: bool,
    /// Keep the navigation sidebar in its compact icon-only rail.
    #[serde(default)]
    pub sidebar_collapsed: bool,
    /// Whether the Quick Access/navigation sidebar is visible at all.
    #[serde(default = "default_true")]
    pub quick_access_visible: bool,
    /// Width of the expanded Quick Access sidebar, set by dragging its edge.
    #[serde(default = "default_sidebar_width")]
    pub sidebar_width: f32,
    /// Quick Access groups whose rows are collapsed under their header.
    #[serde(default)]
    pub sidebar_closed_groups: Vec<String>,
    #[serde(default)]
    pub sidebar_group_order: Vec<String>,
    #[serde(default)]
    pub sidebar_path_groups: Vec<String>,
    #[serde(default)]
    pub show_all_recents: bool,

    /// User overrides for action-to-keystroke bindings.
    #[serde(default)]
    pub keymap: HashMap<String, String>,
    /// Extra user schemes by name.
    #[serde(default)]
    pub schemes: HashMap<String, Palette>,
    /// Bookmarked folders shown in the Bookmarks group of the sidebar.
    #[serde(default)]
    pub bookmarks: Vec<String>,
    /// Custom sidebar labels for bookmarks, keyed by the stored bookmark path.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub bookmark_labels: HashMap<String, String>,
    /// Most recently visited real folders, newest first.
    #[serde(default)]
    pub recents: Vec<String>,
    /// Recently opened files and visited folders, newest first.
    #[serde(default)]
    pub recent_items: Vec<String>,
    /// UNC share roots successfully visited, retained independently of Recents.
    #[serde(default)]
    pub known_network_shares: Vec<String>,
    /// Recently closed tabs with enough view state to restore them.
    #[serde(default)]
    pub closed_tabs: Vec<ClosedTab>,
    /// Named split layouts that can be switched from the command palette.
    #[serde(default)]
    pub saved_layouts: Vec<SavedLayout>,
    /// Last named layout activated, used to keep its divider proportions live.
    #[serde(default)]
    pub active_saved_layout: Option<String>,
    /// Startup target: "last_session", "folder" or "saved_layout".
    #[serde(default = "default_startup_mode")]
    pub startup_mode: StartupMode,
    /// Folder opened when `startup_mode` is "folder".
    #[serde(default = "default_startup_folder")]
    pub startup_folder: String,
    /// Named layout opened when `startup_mode` is "saved_layout".
    #[serde(default)]
    pub startup_layout: String,
    /// New tab target: "root", "home" or "current".
    #[serde(default = "default_new_tab_show")]
    pub new_tab_show: NewTabShow,
    /// Last window placement, restored at the next launch.
    #[serde(default)]
    pub window_bounds: Option<SavedWindowBounds>,
    /// View preferences keyed by normalized folder path.
    #[serde(default)]
    pub folder_views: HashMap<String, FolderViewSettings>,
    /// System-wide view preferences used when no folder or hierarchy setting applies.
    #[serde(default)]
    pub default_folder_view: FolderViewSettings,
    /// Preferred terminal profile used by the Open in Terminal action.
    #[serde(default = "default_terminal_profile")]
    pub terminal_profile: TerminalProfile,
    /// Program path used when `terminal_profile` is `custom`.
    #[serde(default)]
    pub terminal_custom_program: String,
    /// User-defined commands shown in the file actions menu.
    #[serde(default)]
    pub shell_actions: Vec<ShellAction>,
    /// Windows shell verbs pinned into Drift's searchable context menu.
    #[serde(default)]
    pub pinned_shell_actions: Vec<PinnedShellAction>,
    /// How often each Windows shell command has run from the context menu. The most
    /// used ones are promoted next to the pins.
    #[serde(default)]
    pub shell_action_usage: Vec<ShellActionUsage>,
    /// Optional per-user Windows shell integrations.
    #[serde(default)]
    pub windows_shell: WindowsShellSettings,
}

/// Recently closed tab snapshot used by the reopen command.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ClosedTab {
    pub path: String,
    /// Deepest visited location on the tab's breadcrumb branch.
    #[serde(default)]
    pub breadcrumb_path: Option<String>,
    #[serde(default)]
    pub view: Option<String>,
    #[serde(default)]
    pub grid_size: Option<String>,
    #[serde(default)]
    pub group_by: Option<String>,
    #[serde(default)]
    pub sort_key: Option<String>,
    #[serde(default)]
    pub sort_ascending: Option<bool>,
    #[serde(default)]
    pub folder_order: Option<String>,
    #[serde(default)]
    pub filter: Option<String>,
    #[serde(default)]
    pub show_files: Option<bool>,
    #[serde(default)]
    pub show_folders: Option<bool>,
    #[serde(default)]
    pub file_query: Option<String>,
    #[serde(default)]
    pub include_subfolders: Option<bool>,
    #[serde(default)]
    pub filter_pinned: Option<bool>,
    #[serde(default)]
    pub content_zoom: Option<i32>,
    #[serde(default)]
    pub inspector_layout: Option<String>,

    #[serde(default)]
    pub selected_names: Vec<String>,
    #[serde(default)]
    pub selection_anchor_name: Option<String>,
    #[serde(default)]
    pub preview_name: Option<String>,
    #[serde(default)]
    pub preview_fit: Option<bool>,
    #[serde(default)]
    pub preview_expanded: Option<bool>,
    #[serde(default)]
    pub show_filter: Option<bool>,
    #[serde(default)]
    pub column_selection_parent: Option<String>,
    #[serde(default)]
    pub column_selected_paths: Vec<String>,
    #[serde(default)]
    pub column_selection_anchor: Option<String>,
    #[serde(default)]
    pub collapsed_groups: Vec<String>,
    #[serde(default)]
    pub details_column_order: Vec<String>,
    #[serde(default)]
    pub details_column_widths: HashMap<String, f32>,
    #[serde(default)]
    pub hidden_details_columns: Vec<String>,
    /// Expanded Tree folder paths for this tab's recently closed snapshot.
    #[serde(default)]
    pub expanded_tree_dirs: Vec<String>,
    /// Path-based Tree selection for this recently closed tab.
    #[serde(default)]
    pub tree_selected_paths: Vec<String>,
    #[serde(default)]
    pub tree_selection_anchor: Option<String>,
    #[serde(default)]
    pub history: Vec<String>,
    #[serde(default)]
    pub history_idx: Option<usize>,
    #[serde(default)]
    pub preview_ratio: Option<f32>,
    #[serde(default)]
    pub scroll_offsets: HashMap<String, [f32; 2]>,
}

/// A named snapshot of the panel split tree, tabs, and inspector proportions.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SavedLayout {
    pub name: String,
    pub tree: SerNode,
    #[serde(default)]
    pub active_panel: Option<u32>,
    /// Window placement when the layout was saved. `None` for layouts saved
    /// before Drift recorded it; loading those leaves the window alone.
    #[serde(default)]
    pub window: Option<LayoutWindow>,
    /// Sidebar state when the layout was saved (`None` for older layouts).
    #[serde(default)]
    pub sidebar: Option<LayoutSidebar>,
}

/// Where a saved layout's window sits.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LayoutWindow {
    /// Logical client bounds and mode, as GPUI reports them. Used at startup.
    pub bounds: SavedWindowBounds,
    /// GPUI display UUID of the monitor the window was on.
    #[serde(default)]
    pub display: Option<String>,
    /// Physical frame rectangle (`GetWindowPlacement` normal position, in
    /// workspace coordinates). Used to move the open window when loading.
    #[serde(default)]
    pub placement: Option<[i32; 4]>,
}

/// Quick Access sidebar state captured with a layout.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LayoutSidebar {
    pub visible: bool,
    #[serde(default)]
    pub collapsed: bool,
    #[serde(default = "default_sidebar_width")]
    pub width: f32,
    #[serde(default)]
    pub closed_groups: Vec<String>,
}

pub const DEFAULT_SIDEBAR_WIDTH: f32 = 208.0;
pub const MIN_SIDEBAR_WIDTH: f32 = 150.0;
pub const MAX_SIDEBAR_WIDTH: f32 = 480.0;

fn default_sidebar_width() -> f32 {
    DEFAULT_SIDEBAR_WIDTH
}

/// Clamp a stored sidebar width, treating junk as the default.
pub fn clamp_sidebar_width(width: f32) -> f32 {
    if width.is_finite() {
        width.clamp(MIN_SIDEBAR_WIDTH, MAX_SIDEBAR_WIDTH)
    } else {
        DEFAULT_SIDEBAR_WIDTH
    }
}

/// How [`SavedWindowBounds::to_window_bounds_within`] treats the work area.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FitMode {
    /// Keep the size; only keep part of the title bar on screen.
    Reachable,
    /// Shrink to fit and move fully inside: the saved monitor is attached.
    Nudge,
    /// Shrink to fit and centre unless already inside: the monitor is gone.
    Centre,
}

/// Window state saved between application launches.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedWindowBounds {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub mode: String,
}

impl SavedWindowBounds {
    pub fn from_window_bounds(window_bounds: WindowBounds) -> Self {
        let (bounds, mode) = match window_bounds {
            WindowBounds::Windowed(bounds) => (bounds, "windowed"),
            WindowBounds::Maximized(bounds) => (bounds, "maximized"),
            WindowBounds::Fullscreen(bounds) => (bounds, "fullscreen"),
        };
        Self {
            x: bounds.origin.x.as_f32(),
            y: bounds.origin.y.as_f32(),
            width: bounds.size.width.as_f32(),
            height: bounds.size.height.as_f32(),
            mode: mode.to_string(),
        }
    }

    pub fn to_window_bounds(&self, cx: &App) -> WindowBounds {
        self.to_window_bounds_within(
            cx.primary_display().map(|display| display.visible_bounds()),
            FitMode::Reachable,
        )
    }

    /// Bounds for opening a window on a display whose work area is `visible`.
    /// The origin is always kept reachable (part of the title bar on screen);
    /// `fit` says what else happens. See [`FitMode`].
    pub fn to_window_bounds_within(
        &self,
        visible: Option<Bounds<gpui_kit::Pixels>>,
        fit: FitMode,
    ) -> WindowBounds {
        let finite_clamped = |value: f32, min: f32, max: f32, fallback: f32| {
            if value.is_finite() {
                value.clamp(min, max)
            } else {
                fallback
            }
        };
        let mut bounds = Bounds::new(
            point(
                px(finite_clamped(self.x, -32_768.0, 32_768.0, 0.0)),
                px(finite_clamped(self.y, -32_768.0, 32_768.0, 0.0)),
            ),
            size(
                px(finite_clamped(self.width, 640.0, 16_000.0, 1_280.0)),
                px(finite_clamped(self.height, 480.0, 16_000.0, 800.0)),
            ),
        );
        if let Some(visible) = visible {
            let left = visible.origin.x.as_f32();
            let top = visible.origin.y.as_f32();
            let vis_width = visible.size.width.as_f32();
            let vis_height = visible.size.height.as_f32();
            let right = left + vis_width;
            let bottom = top + vis_height;
            if fit != FitMode::Reachable {
                let width = bounds.size.width.as_f32().min(vis_width).max(1.0);
                let height = bounds.size.height.as_f32().min(vis_height).max(1.0);
                bounds.size = size(px(width), px(height));
                let x = bounds.origin.x.as_f32();
                let y = bounds.origin.y.as_f32();
                bounds.origin = if fit == FitMode::Nudge {
                    point(
                        px(x.clamp(left, right - width)),
                        px(y.clamp(top, bottom - height)),
                    )
                } else {
                    let inside =
                        x >= left && y >= top && x + width <= right && y + height <= bottom;
                    if inside {
                        bounds.origin
                    } else {
                        point(
                            px(left + (vis_width - width) / 2.0),
                            px(top + (vis_height - height) / 2.0),
                        )
                    }
                };
            }
            let min_x = (left - bounds.size.width.as_f32() + 120.0).min((right - 120.0).max(left));
            let max_x = (right - 120.0).max(left);
            let min_y = top;
            let max_y = (bottom - 80.0).max(top);
            bounds.origin = point(
                px(bounds.origin.x.as_f32().clamp(min_x, max_x)),
                px(bounds.origin.y.as_f32().clamp(min_y, max_y)),
            );
        }
        match self.mode.as_str() {
            "maximized" => WindowBounds::Maximized(bounds),
            "fullscreen" => WindowBounds::Fullscreen(bounds),
            _ => WindowBounds::Windowed(bounds),
        }
    }
}

fn default_terminal_profile() -> TerminalProfile {
    TerminalProfile::WindowsTerminal
}

fn default_font_size() -> FontSize {
    FontSize::Normal
}

fn default_app_font_family() -> String {
    "system".to_string()
}

fn default_true() -> bool {
    true
}

fn default_inactive_panel_opacity() -> f32 {
    0.72
}

fn default_asset_cache_mb() -> u32 {
    64
}

fn default_thumbnail_scale() -> ThumbnailScale {
    ThumbnailScale::Fit
}

fn default_character_key_action() -> CharacterKeyAction {
    CharacterKeyAction::TypeInFilter
}

fn default_startup_mode() -> StartupMode {
    StartupMode::LastSession
}

fn default_new_tab_show() -> NewTabShow {
    NewTabShow::Current
}

fn default_startup_folder() -> String {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

fn default_inspector_text_font() -> String {
    "system".to_string()
}

fn default_inspector_code_font() -> String {
    "Consolas".to_string()
}

/// A command that can be run against the selected paths.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ShellAction {
    pub id: u64,
    pub name: String,
    pub program: String,
    /// Each entry is a single argument. `{paths}` expands to one argument per selected path.
    #[serde(default)]
    pub args: Vec<String>,
}

/// A canonical Windows shell verb pinned by the user.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PinnedShellAction {
    pub verb: String,
    pub label: String,
}

/// Use count for one shell command, keyed by its canonical verb or, when the extension
/// exposes none, by its submenu path and label.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ShellActionUsage {
    pub key: String,
    pub count: u32,
}

/// User-level Windows shell hooks. All hooks are disabled unless the user opts in.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct WindowsShellSettings {
    #[serde(default)]
    pub win_e: bool,
    #[serde(default)]
    pub open_folders: bool,
    #[serde(default)]
    pub context_menu: bool,
    #[serde(default)]
    pub add_to_path: bool,
}

/// Persisted view choice for a folder or its descendants.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct FolderViewSettings {
    #[serde(default)]
    pub scope: Option<String>,
    #[serde(default)]
    pub view: Option<String>,
    #[serde(default)]
    pub group_by: Option<String>,
    #[serde(default)]
    pub grid_size: Option<String>,
    #[serde(default)]
    pub sort_key: Option<String>,
    #[serde(default)]
    pub sort_ascending: Option<bool>,
    #[serde(default)]
    pub folder_order: Option<String>,
    #[serde(default)]
    pub show_files: Option<bool>,
    #[serde(default)]
    pub show_folders: Option<bool>,
    #[serde(default)]
    pub collapsed_groups: Option<Vec<String>>,
    #[serde(default)]
    pub details_column_order: Option<Vec<String>>,
    #[serde(default)]
    pub details_column_widths: Option<HashMap<String, f32>>,
    #[serde(default)]
    pub hidden_details_columns: Option<Vec<String>>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            scheme: "system".to_string(),
            density: Density::Comfortable,
            font_size: default_font_size(),
            app_font_family: default_app_font_family(),
            animations_enabled: true,
            tooltips_enabled: true,
            round_corners: true,
            inactive_panel_opacity: default_inactive_panel_opacity(),
            favorite_commands: Vec::new(),
            inspector_word_wrap: false,
            inspector_whitespace: false,
            inspector_line_numbers: true,
            track_recents: true,
            recent_storage: Some("persistent".to_string()),
            highlight_recents: false,
            sort_recents_on_top: false,
            character_key_action: default_character_key_action(),
            calculate_network_folder_sizes: true,
            calculate_ssd_folder_sizes: true,
            calculate_hdd_folder_sizes: true,
            asset_cache_mb: default_asset_cache_mb(),
            thumbnail_scale: default_thumbnail_scale(),
            load_thumbnails_local_disks: true,
            load_thumbnails_removable: true,
            load_thumbnails_network: true,
            inspector_text_font: default_inspector_text_font(),
            inspector_code_font: default_inspector_code_font(),
            show_hidden: false,
            show_system_files: false,
            show_git_status: true,
            show_file_extensions: true,
            alternating_row_colors: true,
            show_selection_boxes: true,
            single_click_to_open: false,
            act_on_press: false,
            double_click_to_parent: false,
            open_archives_in_drift: true,
            reverse_scroll_direction: false,
            scroll_beyond_last_item: false,
            show_path_breadcrumbs: true,
            compact_paths: false,
            sidebar_collapsed: false,
            quick_access_visible: true,
            sidebar_width: DEFAULT_SIDEBAR_WIDTH,
            sidebar_closed_groups: Vec::new(),
            sidebar_group_order: Vec::new(),
            sidebar_path_groups: Vec::new(),
            show_all_recents: false,
            keymap: HashMap::new(),
            schemes: HashMap::new(),
            bookmarks: Vec::new(),
            bookmark_labels: HashMap::new(),
            recents: Vec::new(),
            recent_items: Vec::new(),
            known_network_shares: Vec::new(),
            closed_tabs: Vec::new(),
            saved_layouts: Vec::new(),
            active_saved_layout: None,
            startup_mode: default_startup_mode(),
            startup_folder: default_startup_folder(),
            startup_layout: String::new(),
            new_tab_show: default_new_tab_show(),
            window_bounds: None,
            folder_views: HashMap::new(),
            default_folder_view: FolderViewSettings::default(),
            terminal_profile: default_terminal_profile(),
            terminal_custom_program: String::new(),
            shell_actions: Vec::new(),
            pinned_shell_actions: Vec::new(),
            shell_action_usage: Vec::new(),
            windows_shell: WindowsShellSettings::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecentStorage {
    Persistent,
    Session,
    Never,
}

impl RecentStorage {
    pub fn key(self) -> &'static str {
        match self {
            Self::Persistent => "persistent",
            Self::Session => "session",
            Self::Never => "never",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Persistent => "Persistent",
            Self::Session => "Session",
            Self::Never => "Never",
        }
    }
}

impl Settings {
    /// Read the new retention value, falling back to the legacy boolean.
    pub fn recent_storage(&self) -> RecentStorage {
        match self.recent_storage.as_deref() {
            Some("session") => RecentStorage::Session,
            Some("never") => RecentStorage::Never,
            Some("persistent") => RecentStorage::Persistent,
            _ if !self.track_recents => RecentStorage::Never,
            _ => RecentStorage::Persistent,
        }
    }

    pub fn set_recent_storage(&mut self, storage: RecentStorage) {
        self.recent_storage = Some(storage.key().to_string());
        self.track_recents = storage != RecentStorage::Never;
    }

    fn normalize_recent_storage(&mut self) {
        let storage = self.recent_storage();
        self.recent_storage = Some(storage.key().to_string());
        self.track_recents = storage != RecentStorage::Never;
        if storage == RecentStorage::Session {
            self.recents.clear();
            self.recent_items.clear();
        }
    }

    /// Base font size in pixels; GPUI resolves rem-based text and spacing from it.
    pub fn rem_size_px(&self) -> f32 {
        match self.font_size {
            FontSize::Small => 14.0,
            FontSize::Large => 18.0,
            FontSize::Normal => 16.0,
        }
    }

    /// Decoded image-cache budget, clamped to a safe, useful range.
    pub fn asset_cache_limit_bytes(&self) -> usize {
        (self.asset_cache_mb.clamp(16, 256) as usize).saturating_mul(1024 * 1024)
    }

    /// Row height in px for the current density.
    pub fn row_h(&self) -> f32 {
        match self.density {
            Density::Compact => 24.0,
            Density::Spacious => 34.0,
            Density::Comfortable => 28.0,
        }
    }

    /// Resolve the active palette (built-in or custom).
    pub fn palette(&self) -> Resolved {
        self.palette_for(system_prefers_dark())
    }

    /// The palette with Windows' light or dark preference given, so the
    /// "system" scheme can be resolved without reading the registry.
    pub fn palette_for(&self, system_dark: bool) -> Resolved {
        match self.scheme.as_str() {
            "altair" => Palette::altair().resolve(),
            "sirius" => Palette::sirius().resolve(),
            "tidewater-dark" => Palette::tidewater_dark().resolve(),
            "system" if system_dark => Palette::tidewater_dark().resolve(),
            "system" | "tidewater" => Palette::tidewater().resolve(),
            other => self
                .schemes
                .get(other)
                .map_or_else(|| Palette::tidewater().resolve(), |p| p.resolve()),
        }
    }

    /// True when the scheme is dark (inputs follow it).
    pub fn is_dark(&self) -> bool {
        self.is_dark_for(system_prefers_dark())
    }

    /// [`Settings::is_dark`] with Windows' preference given.
    pub fn is_dark_for(&self, system_dark: bool) -> bool {
        if self.scheme == "system" {
            return system_dark;
        }
        if matches!(self.scheme.as_str(), "altair" | "tidewater-dark") {
            return true;
        }
        if matches!(self.scheme.as_str(), "sirius" | "tidewater") {
            return false;
        }
        self.schemes
            .get(&self.scheme)
            .is_some_and(|p| luminance(&rgb(p.main)) < 0.4)
    }
}

pub fn system_prefers_dark() -> bool {
    #[cfg(windows)]
    {
        use winreg::{enums::HKEY_CURRENT_USER, RegKey};
        let apps_use_light_theme = RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize")
            .and_then(|key| key.get_value::<u32, _>("AppsUseLightTheme"))
            .ok();
        apps_use_light_theme == Some(0)
    }
    #[cfg(not(windows))]
    {
        false
    }
}

pub fn mix(base: Rgba, tint: Rgba, amount: f32) -> Rgba {
    let blend = |a: f32, b: f32| a + (b - a) * amount;
    Rgba {
        r: blend(base.r, tint.r),
        g: blend(base.g, tint.g),
        b: blend(base.b, tint.b),
        a: 1.0,
    }
}

fn luminance(c: &Rgba) -> f32 {
    0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b
}

/// Where settings.json and layouts.json live. Built once at startup and handed
/// to the app, so a test can point it at its own folder without touching the
/// process environment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigStore {
    dir: PathBuf,
}

impl ConfigStore {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    /// The folder from the environment: DRIFT_CONFIG_DIR, else %APPDATA%\Drift.
    pub fn from_env() -> Self {
        Self::new(config_dir())
    }

    pub fn settings_path(&self) -> PathBuf {
        self.dir.join("settings.json")
    }

    pub fn layouts_path(&self) -> PathBuf {
        self.dir.join("layouts.json")
    }

    /// Server (WebDAV and Nextcloud) accounts. Passwords are not stored here.
    pub fn server_accounts_path(&self) -> PathBuf {
        self.dir.join("servers.json")
    }
}

/// Folder holding settings.json and layouts.json.
/// Honors DRIFT_CONFIG_DIR for tests and portable setups.
fn config_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("DRIFT_CONFIG_DIR") {
        return PathBuf::from(dir);
    }
    if let Ok(appdata) = std::env::var("APPDATA") {
        PathBuf::from(appdata).join("Drift")
    } else if let Ok(home) = std::env::var("HOME") {
        PathBuf::from(home).join(".config").join("drift")
    } else {
        PathBuf::from(".drift")
    }
}

/// Write a default settings file at `path` without replacing existing user
/// data. Returns the path on success; callers can surface it to the user.
pub fn create_default_config(path: &Path) -> Result<(), crate::fs::FsError> {
    let parent = path
        .parent()
        .ok_or_else(|| "Configuration path has no parent directory".to_string())?;
    std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    let json =
        serde_json::to_vec_pretty(&Settings::default()).map_err(|error| error.to_string())?;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::AlreadyExists {
                format!("Configuration already exists at {}", path.display())
            } else {
                error.to_string()
            }
        })?;
    use std::io::Write;
    file.write_all(&json)
        .map_err(|error| crate::fs::FsError::failed(error.to_string()))
}

/// Serializable split tree: paths only, entities rebuild on load.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum SerNode {
    Leaf {
        path: Option<String>,
        tabs: Vec<String>,
        #[serde(default)]
        active_tab: usize,
        #[serde(default = "default_preview_ratio")]
        preview_ratio: f32,
        #[serde(default)]
        tab_states: Vec<Option<ClosedTab>>,
    },
    Split {
        dir: String,
        #[serde(default = "default_split_ratio")]
        ratio: f32,
        first: Box<SerNode>,
        second: Box<SerNode>,
    },
}

fn default_split_ratio() -> f32 {
    0.5
}

fn default_preview_ratio() -> f32 {
    DEFAULT_PREVIEW_RATIO
}

pub const DEFAULT_PREVIEW_RATIO: f32 = 0.34;

/// Older Drift layouts stored the old default as though it were a user choice.
/// Translate only that exact default so manually resized inspector panes keep
/// their saved proportions.
pub fn restore_preview_ratio(ratio: f32) -> f32 {
    let ratio = if (ratio - 0.48).abs() < 0.0001 {
        DEFAULT_PREVIEW_RATIO
    } else {
        ratio
    };
    ratio.clamp(0.15, 0.85)
}

#[cfg(test)]
mod config_creation_tests {
    use super::create_default_config;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn creates_defaults_and_never_overwrites_existing_config() {
        let id = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = crate::test_support::TestPath::new(
            std::env::temp_dir().join(format!("drift-config-test-{id}")),
        );
        let path = dir.join("settings.json");
        create_default_config(&path).unwrap();
        let first = std::fs::read(&path).unwrap();
        assert!(serde_json::from_slice::<super::Settings>(&first).is_ok());
        assert!(create_default_config(&path)
            .unwrap_err()
            .message()
            .contains("already exists"));
        assert_eq!(std::fs::read(&path).unwrap(), first);
    }
}

/// Load settings from a file. Missing or broken files give defaults.
pub fn load_from(path: &Path) -> Settings {
    let mut settings: Settings = std::fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    settings.normalize_recent_storage();
    // Stored paths may predate short-name expansion (e.g. `%TEMP%` expanding
    // to `C:\Users\SAMPLE~1\...`); expand them once so recents, bookmarks and
    // the breadcrumb show full folder names.
    normalize_stored_paths(&mut settings.recents);
    normalize_stored_paths(&mut settings.recent_items);
    normalize_bookmarks(&mut settings);
    settings
}

/// Expands short names in the bookmarks and keeps `bookmark_labels` in step:
/// a label follows its bookmark to the expanded path, a bookmark that merges
/// into an earlier one keeps that one's label, and labels that match no
/// bookmark (compared as Windows paths) are dropped.
pub(crate) fn normalize_bookmarks(settings: &mut Settings) {
    let mut labels = std::mem::take(&mut settings.bookmark_labels);
    let renamed = expand_stored_paths(&mut settings.bookmarks);
    if !renamed.is_empty() {
        let mut seen = std::collections::HashSet::new();
        let mut moved = HashMap::new();
        for (original, kept) in renamed {
            let label = labels.remove(&original);
            if seen.insert(kept.clone()) {
                if let Some(label) = label {
                    moved.insert(kept, label);
                }
            }
        }
        labels.extend(moved);
    }
    settings.bookmark_labels = settings
        .bookmarks
        .iter()
        .filter_map(|bookmark| {
            let label = labels.get(bookmark).or_else(|| {
                labels
                    .iter()
                    .find(|(key, _)| crate::recent_locations::same_bookmark_path(key, bookmark))
                    .map(|(_, label)| label)
            })?;
            Some((bookmark.clone(), label.clone()))
        })
        .collect();
}

/// Expand 8.3 short components in persisted path lists, preserving order and
/// dropping entries that converge on the same long path.
fn normalize_stored_paths(items: &mut Vec<String>) {
    expand_stored_paths(items);
}

/// `normalize_stored_paths`, returning each original entry with the entry it
/// became (the same one for duplicates). Empty when nothing needed expanding.
fn expand_stored_paths(items: &mut Vec<String>) -> Vec<(String, String)> {
    if !items.iter().any(|item| item.contains('~')) {
        return Vec::new();
    }
    let mut seen = std::collections::HashSet::new();
    let mut normalized = Vec::with_capacity(items.len());
    let mut renamed = Vec::with_capacity(items.len());
    for item in items.drain(..) {
        let expanded = crate::fs::long_path_for(Path::new(&item))
            .to_string_lossy()
            .into_owned();
        let kept = if expanded == item {
            item.clone()
        } else {
            expanded
        };
        renamed.push((item, kept.clone()));
        if seen.insert(kept.clone()) {
            normalized.push(kept);
        }
    }
    *items = normalized;
    renamed
}

/// Save settings to a file (creates parent folders).
pub fn save_to(path: &Path, settings: &Settings) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut persisted = settings.clone();
    persisted.normalize_recent_storage();
    if persisted.recent_storage() == RecentStorage::Session {
        persisted.recents.clear();
        persisted.recent_items.clear();
    }
    if let Ok(text) = serde_json::to_string_pretty(&persisted) {
        let _ = std::fs::write(path, text);
    }
}

/// Load a saved layout tree, if any.
pub fn load_layout_from(path: &Path) -> Option<SerNode> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
}

/// Save a layout tree (creates parent folders).
pub fn save_layout_to(path: &Path, root: &SerNode) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string_pretty(root) {
        let _ = std::fs::write(path, text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layouts_saved_before_window_and_sidebar_state_still_load() {
        let json = r#"{"name":"Old","tree":{"Leaf":{"path":"C:\\","tabs":[]}}}"#;
        let layout: SavedLayout = serde_json::from_str(json).unwrap();
        assert_eq!(layout.name, "Old");
        assert!(layout.window.is_none());
        assert!(layout.sidebar.is_none());
        let json = r#"{"visible":false}"#;
        let sidebar: LayoutSidebar = serde_json::from_str(json).unwrap();
        assert_eq!(sidebar.width, DEFAULT_SIDEBAR_WIDTH);
        assert!(sidebar.closed_groups.is_empty());
        assert_eq!(clamp_sidebar_width(f32::NAN), DEFAULT_SIDEBAR_WIDTH);
        assert_eq!(clamp_sidebar_width(10.0), MIN_SIDEBAR_WIDTH);
    }

    #[test]
    fn window_bounds_fit_onto_another_monitor_when_asked() {
        let saved = SavedWindowBounds {
            x: 2400.0,
            y: 100.0,
            width: 2200.0,
            height: 900.0,
            mode: "maximized".into(),
        };
        let primary = Bounds::new(point(px(0.0), px(0.0)), size(px(1920.0), px(1040.0)));
        let WindowBounds::Maximized(fitted) =
            saved.to_window_bounds_within(Some(primary), FitMode::Centre)
        else {
            panic!("mode should be kept");
        };
        assert_eq!(fitted.size, size(px(1920.0), px(900.0)));
        assert_eq!(fitted.origin, point(px(0.0), px(70.0)));
        // Nudging keeps the vertical position and pulls the window inside.
        let WindowBounds::Maximized(nudged) =
            saved.to_window_bounds_within(Some(primary), FitMode::Nudge)
        else {
            panic!("mode should be kept");
        };
        assert_eq!(nudged.size, size(px(1920.0), px(900.0)));
        assert_eq!(nudged.origin, point(px(0.0), px(100.0)));
        // A window hanging off the left keeps its size and only slides in,
        // so GPUI accepts it (its centre must be on the display).
        let left_hang = SavedWindowBounds {
            x: -600.0,
            width: 1000.0,
            mode: "windowed".into(),
            ..saved.clone()
        };
        let WindowBounds::Windowed(slid) =
            left_hang.to_window_bounds_within(Some(primary), FitMode::Nudge)
        else {
            panic!("mode should be kept");
        };
        assert_eq!(slid.origin, point(px(0.0), px(100.0)));
        assert_eq!(slid.size.width, px(1000.0));
        // Reachable only pulls the origin back into reach.
        let WindowBounds::Maximized(kept) =
            saved.to_window_bounds_within(Some(primary), FitMode::Reachable)
        else {
            panic!("mode should be kept");
        };
        assert_eq!(kept.size.width, px(2200.0));
        assert_eq!(kept.origin.x, px(1800.0));
    }

    #[test]
    fn system_scheme_follows_the_windows_preference() {
        let settings = Settings::default();
        assert_eq!(settings.scheme, "system");
        assert_eq!(settings.palette_for(false), Palette::tidewater().resolve());
        assert_eq!(
            settings.palette_for(true),
            Palette::tidewater_dark().resolve()
        );
        assert!(!settings.is_dark_for(false));
        assert!(settings.is_dark_for(true));
        // A named scheme ignores the preference.
        let fixed = Settings {
            scheme: "tidewater".to_string(),
            ..Settings::default()
        };
        assert_eq!(fixed.palette_for(true), Palette::tidewater().resolve());
        assert!(!fixed.is_dark_for(true));
        let dark = Settings {
            scheme: "tidewater-dark".to_string(),
            ..Settings::default()
        };
        assert!(dark.is_dark_for(false));

        // An unknown scheme name falls back to tidewater.
        let unknown = Settings {
            scheme: "no-such-scheme".to_string(),
            ..Settings::default()
        };
        assert_eq!(unknown.palette_for(true), Palette::tidewater().resolve());
    }

    #[test]
    fn custom_scheme_without_card_colors_still_loads() {
        // Custom schemes written before ground, selection and folder_tab
        // existed must keep loading, filling those from older fields.
        let json = r#"{"main":16777215,"sidebar":15790320,"tabbar":15132390,
            "tab_active":16777215,"hover":15461355,"border":14540253,"text":1118481,
            "dim":5592405,"faint":10066329,"accent":948677,"folder":14262305}"#;
        let palette: Palette = serde_json::from_str(json).expect("old palette parses");
        let resolved = palette.resolve();
        assert_eq!(resolved.ground, rgb(palette.sidebar));
        assert_eq!(resolved.folder_tab, rgb(palette.folder));
        assert_eq!(
            resolved.selection,
            mix(rgb(palette.main), rgb(palette.accent), 0.16)
        );
    }

    #[test]
    fn settings_round_trip() {
        let dir = crate::test_support::TestPath::new(
            std::env::temp_dir().join(format!("drift-cfg-{}", std::process::id())),
        );
        let path = dir.join("settings.json");
        let defaults = Settings::default();
        assert!(defaults.show_path_breadcrumbs);
        assert!(!defaults.compact_paths);
        let s = Settings {
            scheme: "altair".to_string(),
            show_hidden: true,
            ..Settings::default()
        };
        save_to(&path, &s);
        let back = load_from(&path);
        assert_eq!(back.scheme, "altair");
        assert!(back.show_hidden);
        assert!(back.show_git_status);
        assert!(back.palette().text.r > 0.8);
    }

    #[test]
    fn git_status_defaults_on_for_new_and_existing_settings() {
        assert!(Settings::default().show_git_status);

        let mut legacy = serde_json::to_value(Settings::default()).unwrap();
        let settings = legacy.as_object_mut().unwrap();
        settings.remove("show_git_status");
        let loaded: Settings = serde_json::from_value(legacy).unwrap();
        assert!(loaded.show_git_status);

        let disabled = Settings {
            show_git_status: false,
            ..Settings::default()
        };
        let encoded = serde_json::to_value(disabled).unwrap();
        let loaded: Settings = serde_json::from_value(encoded).unwrap();
        assert!(!loaded.show_git_status);
    }

    #[test]
    fn broken_settings_give_defaults() {
        let dir = crate::test_support::TestPath::new(
            std::env::temp_dir().join(format!("drift-cfg-bad-{}", std::process::id())),
        );
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        std::fs::write(&path, "{not json").unwrap();
        let back = load_from(&path);
        assert_eq!(back.scheme, "system");
    }

    #[test]
    fn recents_retention_migrates_legacy_setting_preserves_never_and_omits_session_history() {
        let dir = crate::test_support::TestPath::new(
            std::env::temp_dir().join(format!("drift-recents-cfg-{}", std::process::id())),
        );
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");

        let mut legacy = serde_json::to_value(Settings::default()).unwrap();
        let object = legacy.as_object_mut().unwrap();
        object.remove("recent_storage");
        object.insert("track_recents".to_string(), serde_json::Value::Bool(false));
        object.insert("recents".to_string(), serde_json::json!(["C:/old-folder"]));
        object.insert(
            "recent_items".to_string(),
            serde_json::json!(["C:/old-file.txt"]),
        );
        std::fs::write(&path, serde_json::to_vec(&legacy).unwrap()).unwrap();
        let migrated = load_from(&path);
        assert_eq!(migrated.recent_storage(), RecentStorage::Never);
        assert_eq!(migrated.recents, vec!["C:/old-folder".to_string()]);
        assert_eq!(migrated.recent_items, vec!["C:/old-file.txt".to_string()]);
        assert!(!migrated.track_recents);
        save_to(&path, &migrated);
        let never_json: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(never_json["recent_storage"], "never");
        assert_eq!(never_json["recents"], serde_json::json!(["C:/old-folder"]));
        assert_eq!(
            never_json["recent_items"],
            serde_json::json!(["C:/old-file.txt"])
        );

        let mut session = Settings::default();
        assert_eq!(session.recent_storage(), RecentStorage::Persistent);
        session.set_recent_storage(RecentStorage::Session);
        session.recents.push("C:/session-folder".to_string());
        session.recent_items.push("C:/session-file.txt".to_string());
        save_to(&path, &session);
        let session_json: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(session_json["recent_storage"], "session");
        assert_eq!(session_json["recents"], serde_json::json!([]));
        assert_eq!(session_json["recent_items"], serde_json::json!([]));
        let reopened = load_from(&path);
        assert_eq!(reopened.recent_storage(), RecentStorage::Session);
        assert!(reopened.recents.is_empty());
        assert!(reopened.recent_items.is_empty());
    }
}

#[cfg(test)]
mod settings_fixture_tests {
    use super::*;

    const FIXTURE: &str = include_str!("../fixtures/settings_current.json");

    #[test]
    fn fixture_written_by_the_previous_build_loads_every_setting() {
        let loaded: Settings = serde_json::from_str(FIXTURE).expect("fixture parses");
        assert_eq!(loaded.scheme, "altair");
        assert_eq!(loaded.density, Density::Compact);
        assert_eq!(loaded.font_size, FontSize::Large);
        assert_eq!(loaded.app_font_family, "Segoe UI");
        assert_eq!(loaded.recent_storage.as_deref(), Some("session"));
        assert_eq!(
            loaded.character_key_action,
            CharacterKeyAction::SelectTypedItem
        );
        assert_eq!(loaded.thumbnail_scale, ThumbnailScale::Fill);
        assert_eq!(loaded.inspector_text_font, "Cascadia Mono");
        assert_eq!(loaded.inspector_code_font, "Consolas");
        assert_eq!(loaded.startup_mode, StartupMode::SavedLayout);
        assert_eq!(loaded.startup_folder, "C:/Users/test/Documents");
        assert_eq!(loaded.startup_layout, "Work");
        assert_eq!(loaded.new_tab_show, NewTabShow::Home);
        assert_eq!(loaded.terminal_profile, TerminalProfile::Custom);
        assert_eq!(loaded.terminal_custom_program, "C:/tools/term.exe");
        assert_eq!(loaded.active_saved_layout.as_deref(), Some("Work"));
        assert!(loaded.inspector_word_wrap);
        assert!(loaded.show_hidden);
        assert!(loaded.single_click_to_open);
        assert_eq!(loaded.inactive_panel_opacity, 0.5);
        assert_eq!(loaded.asset_cache_mb, 128);
        assert_eq!(loaded.sidebar_width, 260.0);
        assert_eq!(loaded.favorite_commands, vec!["file.copy".to_string()]);
    }

    #[test]
    fn fixture_round_trips_to_identical_bytes() {
        let loaded: Settings = serde_json::from_str(FIXTURE).expect("fixture parses");
        let written = serde_json::to_string_pretty(&loaded).unwrap();
        assert_eq!(written, FIXTURE.trim_end());
    }

    #[test]
    fn unknown_closed_set_values_load_as_the_default() {
        let density: Density = serde_json::from_str("\"huge\"").unwrap();
        assert_eq!(density, Density::Comfortable);
        let mode: StartupMode = serde_json::from_str("\"nowhere\"").unwrap();
        assert_eq!(mode, StartupMode::LastSession);
        let tab: NewTabShow = serde_json::from_str("\"elsewhere\"").unwrap();
        assert_eq!(tab, NewTabShow::Current);
        let profile: TerminalProfile = serde_json::from_str("\"zsh\"").unwrap();
        assert_eq!(profile, TerminalProfile::WindowsTerminal);
    }
}

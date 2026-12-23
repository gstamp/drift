//! Resolve command icons and tints together so their semantic rules stay consistent.
use super::*;

pub(super) fn context_menu_appearance(
    entry: &ContextMenuEntry,
    palette: config::Resolved,
) -> (IconName, Rgba) {
    let normal = text_dim(palette);
    match &entry.action {
        ContextMenuAction::Submenu(_) => match entry.label.as_str() {
            "View" => (IconName::List, normal),
            "Sort by" | "Group by" => (IconName::ArrowUpDown, normal),
            "New" => (IconName::Plus, normal),
            super::entries::MORE_ACTIONS_LABEL => (IconName::Layers, normal),
            _ => shell_appearance(&entry.label, palette),
        },
        ContextMenuAction::Drift(action) => match action.as_str() {
            "file.open" => (IconName::ExternalLink, normal),
            "file.new-folder" => (IconName::FolderPlus, rgb(0xd3a13b)),
            "file.new-file" => (IconName::FilePlus, normal),
            "file.pin" | "bookmark.toggle" => (IconName::Bookmark, rgb(0xd3a13b)),
            "file.terminal" => (IconName::SquareTerminal, rgb(0x32855e)),
            "file.cut" => (IconName::Scissors, normal),
            "file.copy" => (IconName::Copy, normal),
            "file.duplicate" => (IconName::CopyPlus, normal),
            "file.extract-here" | "file.extract-folder" | "file.compress" => {
                (IconName::FileArchive, rgb(0x9a6b3f))
            }
            "file.paste" => (IconName::ClipboardPaste, normal),
            "file.copy-path" => (IconName::Link, normal),
            "file.delete" | "file.empty-trash" => (IconName::Trash, rgb(0xc65353)),
            "file.restore-trash" | "file.restore-trash-all" => {
                (IconName::ArchiveRestore, rgb(0x32855e))
            }
            "rename.open" => (IconName::TextCursorInput, normal),
            "file.properties" => (IconName::Info, normal),
            "file.reveal" => (IconName::FolderOpen, normal),
            "refresh" => (IconName::RefreshCw, normal),
            action if action.starts_with("sort.") || action.starts_with("group.") => {
                (IconName::ArrowUpDown, normal)
            }
            "view.grid" | "view.photos" | "view.columns" => (IconName::LayoutGrid, normal),
            "view.list" | "view.details" | "view.tree" => (IconName::List, normal),
            _ => (IconName::File, normal),
        },
        ContextMenuAction::Shell(command) => {
            shell_appearance(&format!("{} {}", command.label, command.category), palette)
        }
        ContextMenuAction::BackgroundProperties(_) => (IconName::Info, normal),
        ContextMenuAction::LoadShellActions => (IconName::RefreshCw, normal),
        ContextMenuAction::Saved(_) | ContextMenuAction::NativeMenu => {
            (IconName::AppWindow, normal)
        }
        ContextMenuAction::Location(_, _, action) => (
            match action.as_str() {
                "open" => IconName::FolderOpen,
                "file" => IconName::File,
                _ => IconName::AppWindow,
            },
            normal,
        ),
    }
}

fn shell_appearance(label: &str, palette: config::Resolved) -> (IconName, Rgba) {
    let label = label.to_lowercase();
    if ["7-zip", "archive", "zip"]
        .iter()
        .any(|word| label.contains(word))
    {
        (IconName::FileArchive, text_dim(palette))
    } else if label.contains("git") {
        (IconName::FileCode, rgb(0xe45b36))
    } else if ["terminal", "shell", "bash", "wezterm", "warp"]
        .iter()
        .any(|word| label.contains(word))
    {
        (IconName::SquareTerminal, rgb(0x7566b5))
    } else if label.contains("vlc") || label.contains("video") {
        (IconName::Clapperboard, rgb(0xe67e22))
    } else if label.contains("sharex") || label.contains("screenshot") {
        (IconName::Image, rgb(0x3b78c4))
    } else if label.contains("upload") || label.contains("sunshine") {
        (IconName::Cloud, rgb(0x398a72))
    } else {
        (IconName::AppWindow, text_dim(palette))
    }
}

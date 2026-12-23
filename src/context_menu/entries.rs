//! Build a file-menu snapshot from the selection, settings, and shell result.
use super::*;
use crate::{GroupBy, SortKey, ViewMode};

impl Drift {
    pub(crate) fn rebuild_file_context_menu(&mut self) {
        if self
            .context_menus
            .menu
            .as_ref()
            .is_some_and(|menu| menu.breadcrumb.is_none())
        {
            let entries = self.build_file_context_menu_entries();
            let Some(menu) = self.context_menus.menu.as_mut() else {
                return;
            };
            menu.file_entries = entries;
            menu.expanded.clear();
            self.context_menus.sel = 0;
            self.context_menus.scroll.scroll_to_item(0);
        }
    }

    fn build_file_context_menu_entries(&self) -> Vec<ContextMenuEntry> {
        let Some(menu) = self.context_menus.menu.as_ref() else {
            return Vec::new();
        };
        let background = menu.background.is_some();
        let panel_in_bin = self
            .panels
            .get(&self.active)
            .and_then(|panel| panel.current_path.as_deref())
            .is_some_and(fs::is_recycle_bin_path);
        if panel_in_bin
            || menu
                .background
                .as_deref()
                .is_some_and(fs::is_recycle_bin_path)
        {
            let mut entries = if background {
                vec![self.context_menu_builtin("file.restore-trash-all", "Restore all items")]
            } else {
                vec![self.context_menu_builtin("file.restore-trash", "Restore")]
            };
            entries.push(self.context_menu_builtin("file.empty-trash", "Empty Recycle Bin..."));
            if panel_in_bin {
                entries.push(self.context_menu_builtin("refresh", "Refresh"));
            }
            return entries;
        }
        if !background
            && self
                .panels
                .get(&self.active)
                .and_then(|panel| panel.current_path.as_deref())
                .is_some_and(|path| fs::unc_server_path(path).is_some())
        {
            let mut entries = vec![self.context_menu_builtin("file.open", "Open")];
            if let Some(label) = menu
                .single_selected_folder
                .then(|| self.selected_folder_bookmark_label())
                .flatten()
            {
                entries.push(self.context_menu_builtin("file.pin", label));
            }
            entries.extend([
                self.context_menu_builtin("file.copy-path", "Copy as path"),
                self.context_menu_builtin("file.reveal", "Show in File Explorer"),
                self.context_menu_builtin("refresh", "Refresh shares"),
            ]);
            return entries;
        }

        if let Some(here) = self.panel_portable_location(self.active) {
            return self.build_portable_file_menu_entries(&here);
        }

        // Archives are read-only, so commands that would change one are left out.
        let in_archive = self
            .panels
            .get(&self.active)
            .and_then(|panel| panel.current_path.as_deref())
            .is_some_and(crate::archives::is_location);
        let mut entries = if background {
            let mut entries = self.background_context_menu_groups();
            entries.push(self.context_menu_builtin("refresh", "Refresh folder"));
            if !in_archive {
                entries.push(self.context_menu_builtin("file.paste", "Paste"));
            }
            if let Some(path) = self.bookmark_target(self.active) {
                let label =
                    crate::recent_locations::bookmark_toggle_label(self.is_bookmarked(&path));
                entries.push(self.context_menu_builtin("bookmark.toggle", label));
            }
            entries.push(self.context_menu_builtin("file.terminal", "Open in Terminal"));
            entries
        } else {
            vec![self.context_menu_builtin("file.open", "Open")]
        };

        let commands = match &menu.shell_actions {
            ShellActions::Ready(commands) => commands.as_slice(),
            ShellActions::Failed(_) => {
                entries.push(ContextMenuEntry::new(
                    "Retry Windows shell actions…",
                    String::new(),
                    MenuSection::More,
                    ContextMenuAction::LoadShellActions,
                ));
                &[]
            }
            _ => &[],
        };
        let leaves = fs::ShellContextCommand::enabled_leaves(commands);
        let pinned: Vec<_> = self
            .settings
            .pinned_shell_actions
            .iter()
            .filter_map(|pin| {
                leaves.iter().copied().find(|command| {
                    command
                        .verb
                        .as_ref()
                        .is_some_and(|verb| verb.eq_ignore_ascii_case(&pin.verb))
                })
            })
            .collect();
        let frequent = frequent_shell_commands(&leaves, &pinned, &self.settings.shell_action_usage);
        entries.extend(pinned.iter().chain(&frequent).map(|command| {
            let mut entry = ContextMenuEntry::shell((*command).clone());
            entry.section = MenuSection::Pinned;
            entry
        }));
        let pinned: Vec<_> = pinned.into_iter().chain(frequent).collect();
        entries.extend(
            commands
                .iter()
                .filter(|command| {
                    let duplicate_pin = command.children.is_none()
                        && pinned
                            .iter()
                            .any(|pin| pin.command_offset == command.command_offset);
                    let label = command.label.trim().to_lowercase();
                    let replaced = if background {
                        matches!(
                            label.as_str(),
                            "view"
                                | "sort by"
                                | "group by"
                                | "refresh"
                                | "paste"
                                | "new"
                                | "properties"
                        )
                    } else {
                        label == "open"
                    };
                    !duplicate_pin && !replaced
                })
                .cloned()
                .map(ContextMenuEntry::shell),
        );
        entries.extend(self.settings.shell_actions.iter().map(|action| {
            ContextMenuEntry::new(
                &action.name,
                String::new(),
                MenuSection::Saved,
                ContextMenuAction::Saved(action.id),
            )
        }));

        if let Some(folder) = &menu.background {
            if !in_archive {
                entries.push(self.background_new_menu(commands));
            }
            entries.push(ContextMenuEntry::new(
                "Properties",
                String::new(),
                MenuSection::Builtin,
                ContextMenuAction::BackgroundProperties(folder.clone()),
            ));
        } else {
            let supplied: HashSet<_> = entries
                .iter()
                .filter(|entry| matches!(&entry.action, ContextMenuAction::Shell(_)))
                .map(|entry| entry.label.to_lowercase())
                .collect();
            let mut extras: Vec<(&str, String)> = Vec::new();
            if let Some(label) = menu
                .single_selected_folder
                .then(|| self.selected_folder_bookmark_label())
                .flatten()
            {
                extras.push(("file.pin", label.into()));
            }
            let selected_archives: Vec<PathBuf> = self
                .panel_selected_rows(self.active)
                .into_iter()
                .filter(|(path, is_folder)| {
                    !is_folder
                        && path.file_name().is_some_and(|name| {
                            crate::archives::is_archive_name(&name.to_string_lossy())
                        })
                })
                .map(|(path, _)| path)
                .collect();
            if !in_archive && !selected_archives.is_empty() {
                extras.push(("file.extract-here", "Extract here".into()));
                let folder_label = match selected_archives.as_slice() {
                    // Reading the index is quick on a local disk; elsewhere the
                    // label falls back to the archive's own name.
                    [archive] if fs::volume::is_local_disk_path(archive) => format!(
                        "Extract to \"{}\\\"",
                        crate::archives::extract_folder_name(archive)
                    ),
                    [_] => "Extract to a new folder".into(),
                    _ => "Extract each to its own folder".into(),
                };
                extras.push(("file.extract-folder", folder_label));
            }
            if !in_archive {
                extras.push(("file.compress", "Compress to ZIP file".into()));
            }
            extras.extend(
                [
                    ("file.terminal", "Open in Terminal"),
                    ("file.copy-path", "Copy as path"),
                    ("file.cut", "Cut"),
                    ("file.copy", "Copy"),
                    ("file.duplicate", "Duplicate"),
                    ("file.delete", "Delete"),
                    ("rename.open", "Rename"),
                    ("file.properties", "Properties"),
                    ("file.reveal", "Show in File Explorer"),
                ]
                .map(|(action, label)| (action, label.to_string())),
            );
            entries.extend(
                extras
                    .into_iter()
                    .filter(|(_, label)| !supplied.contains(&label.to_lowercase()))
                    .filter(|(action, _)| {
                        !in_archive || crate::archive_location_allows_action(action)
                    })
                    .map(|(action, label)| self.context_menu_builtin(action, &label)),
            );
        }
        #[cfg(windows)]
        if !in_archive {
            entries.push(ContextMenuEntry::new(
                "Open full Windows shell menu...",
                String::new(),
                MenuSection::More,
                ContextMenuAction::NativeMenu,
            ));
        }

        for entry in &mut entries {
            if !entry.enabled || !matches!(&entry.action, ContextMenuAction::Shell(_)) {
                continue;
            }
            if let Some(action) = standard_shell_action(&entry.label) {
                // Metadata stays on the entry when Drift owns clipboard/history/sidebar dispatch.
                entry.action = ContextMenuAction::Drift(action.into());
                if entry.shortcut.is_empty() {
                    entry.shortcut = self
                        .keymap
                        .binding_for_id(action)
                        .cloned()
                        .unwrap_or_default();
                }
            }
        }
        arrange_file_menu(entries, background)
    }

    fn build_portable_file_menu_entries(
        &self,
        here: &crate::portable_devices::PortableItemRef,
    ) -> Vec<ContextMenuEntry> {
        let menu = self.context_menus.menu.as_ref();
        let background = menu.is_some_and(|menu| menu.background.is_some());
        if background {
            return Vec::new();
        }
        let sources = self.panel_selected_portable(self.active);
        if sources.is_empty() {
            return Vec::new();
        }
        let on_server = crate::webdav::is_server_device(&here.device_id);
        let selected_archives: Vec<_> = sources
            .iter()
            .filter(|source| {
                !source.is_folder && crate::archives::is_archive_name(&source.item.name)
            })
            .collect();
        let mut entries = vec![self.context_menu_builtin("file.open", "Open")];
        let mut extras: Vec<(&str, String)> = Vec::new();
        if on_server && !selected_archives.is_empty() {
            extras.push(("file.extract-here", "Extract here".into()));
            let folder_label = match selected_archives.as_slice() {
                [_] => "Extract to a new folder".into(),
                _ => "Extract each to its own folder".into(),
            };
            extras.push(("file.extract-folder", folder_label));
        }
        extras.extend([
            ("file.copy-path", "Copy as path".into()),
            ("file.cut", "Cut".into()),
            ("file.copy", "Copy".into()),
        ]);
        if on_server {
            extras.extend([
                ("file.compress", "Compress to ZIP file".into()),
                ("file.duplicate", "Duplicate".into()),
            ]);
        }
        extras.extend([
            ("file.delete", "Delete".into()),
            ("rename.open", "Rename".into()),
        ]);
        if on_server {
            extras.push(("file.properties", "Properties".into()));
        }
        entries.extend(
            extras
                .into_iter()
                .map(|(action, label)| self.context_menu_builtin(action, &label)),
        );
        arrange_file_menu(entries, false)
    }

    /// The label for the single selected folder: bookmarking it or removing
    /// its bookmark. `None` when it cannot be bookmarked, such as a folder
    /// inside an archive.
    fn selected_folder_bookmark_label(&self) -> Option<&'static str> {
        let rows = self.panel_selected_rows(self.active);
        let (path, _) = rows
            .first()
            .filter(|(path, is_dir)| *is_dir && crate::recent_locations::can_bookmark(path))?;
        Some(crate::recent_locations::bookmark_toggle_label(
            self.is_bookmarked(path),
        ))
    }

    fn context_menu_builtin(&self, action: &str, label: &str) -> ContextMenuEntry {
        ContextMenuEntry::new(
            label,
            self.keymap
                .binding_for_id(action)
                .cloned()
                .unwrap_or_default(),
            MenuSection::Builtin,
            ContextMenuAction::Drift(action.into()),
        )
    }

    fn background_new_menu(&self, commands: &[fs::ShellContextCommand]) -> ContextMenuEntry {
        let mut children = vec![
            self.context_menu_builtin("file.new-folder", "Folder"),
            self.context_menu_builtin("file.new-file", "File..."),
        ];
        if let Some(native) = commands
            .iter()
            .find(|command| command.label.eq_ignore_ascii_case("New"))
        {
            children.extend(
                native
                    .children
                    .iter()
                    .flatten()
                    .filter(|command| !command.label.eq_ignore_ascii_case("Folder"))
                    .cloned()
                    .map(ContextMenuEntry::shell),
            );
        }
        ContextMenuEntry::submenu("New", MenuSection::Create, children)
    }

    fn background_context_menu_groups(&self) -> Vec<ContextMenuEntry> {
        let panel = &self.panels[&self.active];
        let view = [
            ("view.details", "Details", ViewMode::Details),
            ("view.tree", "Tree", ViewMode::Tree),
            ("view.list", "List", ViewMode::List),
            ("view.grid", "Icons", ViewMode::Grid),
            ("view.photos", "Photos", ViewMode::Photos),
            ("view.columns", "Columns", ViewMode::Columns),
        ]
        .into_iter()
        .map(|(action, label, value)| {
            let mut entry = self.context_menu_builtin(action, label);
            entry.checked = panel.view_options.view == value;
            entry
        })
        .collect();
        let sort = [
            ("sort.name", "Name", SortKey::Name),
            ("sort.type", "Type", SortKey::Type),
            ("sort.date", "Date modified", SortKey::Modified),
            ("sort.created", "Date created", SortKey::Created),
            ("sort.accessed", "Date accessed", SortKey::Accessed),
            ("sort.size", "Size", SortKey::Size),
        ]
        .into_iter()
        .map(|(action, label, value)| {
            let mut entry = self.context_menu_builtin(action, label);
            entry.checked = panel.view_options.sort_key == value;
            entry
        })
        .collect();
        let group = [
            ("group.none", "None", GroupBy::None),
            ("group.name", "Name", GroupBy::Name),
            ("group.type", "Type", GroupBy::Type),
            ("group.size", "Size", GroupBy::Size),
            ("group.modified", "Date modified", GroupBy::Modified),
            ("group.created", "Date created", GroupBy::Created),
            ("group.accessed", "Date accessed", GroupBy::Accessed),
        ]
        .into_iter()
        .map(|(action, label, value)| {
            let mut entry = self.context_menu_builtin(action, label);
            entry.checked = panel.view_options.group_by == value;
            entry
        })
        .collect();
        vec![
            ContextMenuEntry::submenu("View", MenuSection::Layout, view),
            ContextMenuEntry::submenu("Sort by", MenuSection::Layout, sort),
            ContextMenuEntry::submenu("Group by", MenuSection::Layout, group),
        ]
    }
}

fn standard_shell_action(label: &str) -> Option<&'static str> {
    match label.to_lowercase().as_str() {
        "cut" => Some("file.cut"),
        "copy" => Some("file.copy"),
        "copy as path" => Some("file.copy-path"),
        "delete" => Some("file.delete"),
        "rename" => Some("rename.open"),
        "properties" => Some("file.properties"),
        // Windows 11's own entry; Drift's compressor is faster and shows progress.
        "compress to zip file" => Some("file.compress"),
        _ => None,
    }
}

/// Commands with this many uses or more can be promoted beside the pins.
const FREQUENT_MIN_USES: u32 = 2;
/// Promoted rows move as usage changes, so keep the set small and predictable.
const FREQUENT_LIMIT: usize = 3;
/// Below this many extension rows, folding them saves nothing.
const FOLD_MIN_ENTRIES: usize = 3;
pub(super) const MORE_ACTIONS_LABEL: &str = "More actions";

/// Stable identity for usage counts. Command offsets change between queries.
pub(super) fn shell_usage_key(command: &fs::ShellContextCommand) -> String {
    match &command.verb {
        Some(verb) => verb.to_lowercase(),
        None => format!("{}|{}", command.category, command.label).to_lowercase(),
    }
}

fn frequent_shell_commands<'a>(
    leaves: &[&'a fs::ShellContextCommand],
    pinned: &[&'a fs::ShellContextCommand],
    usage: &[config::ShellActionUsage],
) -> Vec<&'a fs::ShellContextCommand> {
    let mut used: Vec<_> = usage
        .iter()
        .filter(|usage| usage.count >= FREQUENT_MIN_USES)
        .collect();
    used.sort_by_key(|usage| std::cmp::Reverse(usage.count));
    used.iter()
        .filter_map(|usage| {
            leaves.iter().copied().find(|command| {
                shell_usage_key(command) == usage.key
                    && !pinned
                        .iter()
                        .any(|pin| pin.command_offset == command.command_offset)
            })
        })
        .take(FREQUENT_LIMIT)
        .collect()
}

/// Drift actions shown as icons above the list, in strip order. Shell placement varies
/// by extension, so the strip keeps its own order for muscle memory.
const SELECTION_STRIP: [&str; 7] = [
    "file.cut",
    "file.copy",
    "rename.open",
    "file.duplicate",
    "file.copy-path",
    "file.delete",
    "file.properties",
];
const BACKGROUND_STRIP: [&str; 2] = ["file.paste", "refresh"];

fn strip_position(entry: &ContextMenuEntry, background: bool) -> Option<usize> {
    match &entry.action {
        ContextMenuAction::Drift(action) if background => {
            BACKGROUND_STRIP.iter().position(|a| a == action)
        }
        ContextMenuAction::Drift(action) => SELECTION_STRIP.iter().position(|a| a == action),
        ContextMenuAction::BackgroundProperties(_) => Some(BACKGROUND_STRIP.len()),
        _ => None,
    }
}

/// Windows shell rows kept at the top level. Everything else from the shell folds into
/// one expandable group so installed extensions do not stretch the menu.
fn shell_placement(label: &str) -> Option<MenuSection> {
    match label.trim().to_lowercase().as_str() {
        "open with" => Some(MenuSection::Builtin),
        "send to" | "share" | "create shortcut" => Some(MenuSection::Shell),
        _ => None,
    }
}

/// Order the flat entry list into fixed sections: icon strip, layout, open, pinned and
/// frequent, send and share, saved commands, then the folded extensions and fallbacks.
/// Each section change draws one separator, so the order here is the menu's shape.
pub(super) fn arrange_file_menu(
    entries: Vec<ContextMenuEntry>,
    background: bool,
) -> Vec<ContextMenuEntry> {
    let (mut strip, mut layout, mut open, mut promoted) = (vec![], vec![], vec![], vec![]);
    let (mut share, mut saved, mut apps, mut footer) = (vec![], vec![], vec![], vec![]);
    for mut entry in entries {
        let bucket = match (&entry.action, entry.section) {
            (_, MenuSection::Pinned) => &mut promoted,
            (_, MenuSection::Layout) => &mut layout,
            (_, MenuSection::Saved) => &mut saved,
            (_, MenuSection::More) => &mut footer,
            _ if strip_position(&entry, background).is_some() => {
                entry.section = MenuSection::Strip;
                &mut strip
            }
            (ContextMenuAction::Shell(_) | ContextMenuAction::Submenu(_), MenuSection::Shell) => {
                match shell_placement(&entry.label) {
                    Some(MenuSection::Builtin) => {
                        entry.section = MenuSection::Builtin;
                        &mut open
                    }
                    Some(_) => &mut share,
                    None => &mut apps,
                }
            }
            _ => {
                entry.section = MenuSection::Builtin;
                &mut open
            }
        };
        bucket.push(entry);
    }
    strip.sort_by_key(|entry| strip_position(entry, background));
    if apps.len() < FOLD_MIN_ENTRIES {
        share.append(&mut apps);
    } else {
        let count = apps.len().to_string();
        let mut group = ContextMenuEntry::submenu(MORE_ACTIONS_LABEL, MenuSection::More, apps);
        group.shortcut = count;
        footer.insert(0, group);
    }
    [strip, layout, open, promoted, share, saved, footer]
        .into_iter()
        .flatten()
        .collect()
}

#[cfg(test)]
mod arrange_tests {
    // Explicit imports: the parent glob brings in gpui_kit's `test` macro.
    use super::super::tree::{visible_rows, ContextMenuRow};
    use super::{
        arrange_file_menu, config, frequent_shell_commands, fs, shell_usage_key, ContextMenuAction,
        ContextMenuEntry, MenuSection, MORE_ACTIONS_LABEL,
    };
    use std::collections::HashMap;

    fn shell(label: &str) -> ContextMenuEntry {
        ContextMenuEntry::shell(fs::ShellContextCommand {
            label: label.into(),
            shortcut: None,
            verb: None,
            command_offset: 1,
            category: String::new(),
            children: None,
            enabled: true,
            checked: false,
            separator_before: true,
            icon_png: None,
        })
    }

    fn drift(action: &str, label: &str) -> ContextMenuEntry {
        ContextMenuEntry::new(
            label,
            String::new(),
            MenuSection::Builtin,
            ContextMenuAction::Drift(action.into()),
        )
    }

    fn labels(entries: &[ContextMenuEntry]) -> Vec<&str> {
        entries.iter().map(|entry| entry.label.as_str()).collect()
    }

    #[test]
    fn extensions_fold_and_clipboard_actions_move_to_the_strip() {
        let entries = arrange_file_menu(
            vec![
                drift("file.open", "Open"),
                shell("Send with NordVPN Meshnet"),
                shell("Share with Skype"),
                shell("Open with"),
                shell("Upload with ShareX"),
                shell("Send to"),
                drift("rename.open", "Rename"),
                drift("file.cut", "Cut"),
                drift("file.terminal", "Open in Terminal"),
                ContextMenuEntry::new(
                    "Open full Windows shell menu...",
                    String::new(),
                    MenuSection::More,
                    ContextMenuAction::NativeMenu,
                ),
            ],
            false,
        );
        assert_eq!(
            labels(&entries),
            [
                "Cut",
                "Rename",
                "Open",
                "Open with",
                "Open in Terminal",
                "Send to",
                MORE_ACTIONS_LABEL,
                "Open full Windows shell menu...",
            ]
        );
        let group = entries
            .iter()
            .find(|entry| entry.label == MORE_ACTIONS_LABEL)
            .unwrap();
        assert_eq!(group.shortcut, "3");
        assert_eq!(group.children().unwrap().len(), 3);
        // Top-level rows: strip hidden, one line before Send to and one before the group.
        let rows = visible_rows(&entries, &HashMap::new(), "");
        assert_eq!(rows.len(), 6);
        assert_eq!(rows.iter().filter(|row| row.separator_before).count(), 2);
        // Searching surfaces both a strip action and a folded extension.
        let found = visible_rows(&entries, &HashMap::new(), "s");
        assert!(found
            .iter()
            .any(|row| row.entry.label == "Upload with ShareX"));
        let found = visible_rows(&entries, &HashMap::new(), "cut");
        assert_eq!(labels_of(&found), ["Cut"]);
    }

    fn labels_of<'a>(rows: &'a [ContextMenuRow<'a>]) -> Vec<&'a str> {
        rows.iter().map(|row| row.entry.label.as_str()).collect()
    }

    #[test]
    fn two_extensions_stay_at_the_top_level() {
        let entries = arrange_file_menu(vec![shell("Scan"), shell("Unlock")], false);
        assert_eq!(labels(&entries), ["Scan", "Unlock"]);
    }

    #[test]
    fn frequent_commands_skip_pins_and_rare_use() {
        let command = |label: &str, offset| fs::ShellContextCommand {
            label: label.into(),
            shortcut: None,
            verb: None,
            command_offset: offset,
            category: String::new(),
            children: None,
            enabled: true,
            checked: false,
            separator_before: false,
            icon_png: None,
        };
        let (a, b, c) = (command("A", 1), command("B", 2), command("C", 3));
        let usage = |label: &str, count| config::ShellActionUsage {
            key: shell_usage_key(&command(label, 0)),
            count,
        };
        let promoted = frequent_shell_commands(
            &[&a, &b, &c],
            &[&a],
            &[usage("A", 9), usage("B", 1), usage("C", 4)],
        );
        assert_eq!(
            promoted
                .iter()
                .map(|c| c.label.as_str())
                .collect::<Vec<_>>(),
            ["C"]
        );
    }
}

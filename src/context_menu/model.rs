//! Normalized menu data. Presentation metadata is independent of command dispatch.
use super::{fs, PanelId, PathBuf};
use gpui_kit::{Image, ImageFormat};
use std::sync::Arc;

#[derive(Clone)]
pub(super) enum ContextMenuAction {
    Submenu(Vec<ContextMenuEntry>),
    Drift(String),
    BackgroundProperties(PathBuf),
    Saved(u64),
    Shell(fs::ShellContextCommand),
    LoadShellActions,
    NativeMenu,
    Location(PanelId, String, String),
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command(label: &str) -> fs::ShellContextCommand {
        fs::ShellContextCommand {
            label: label.into(),
            shortcut: None,
            verb: None,
            command_offset: 1,
            category: String::new(),
            children: None,
            enabled: true,
            checked: false,
            separator_before: false,
            icon_png: None,
        }
    }

    #[test]
    fn changing_dispatch_preserves_shell_metadata_and_search_context() {
        let mut source = command("Copy");
        source.checked = true;
        source.separator_before = true;
        source.category = "Parent submenu".into();
        let mut entry = ContextMenuEntry::shell(source);
        entry.action = ContextMenuAction::Drift("file.copy".into());
        assert!(entry.checked && entry.separator_before && entry.enabled);
        assert!(entry.matches_query("parent submenu"));
    }

    #[test]
    fn a_disabled_parent_disables_descendants_in_both_menu_and_invocation() {
        let mut parent = command("Unavailable extension");
        parent.enabled = false;
        parent.children = Some(vec![command("Copy")]);
        assert!(fs::ShellContextCommand::enabled_leaves(std::slice::from_ref(&parent)).is_empty());
        let entry = ContextMenuEntry::shell(parent);
        assert!(!entry.enabled);
        assert!(!entry.children().unwrap()[0].enabled);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum MenuSection {
    /// Icon buttons above the list. They become ordinary rows while searching.
    Strip,
    Builtin,
    Layout,
    Shell,
    Pinned,
    Saved,
    Create,
    More,
}

impl MenuSection {
    fn search_label(self) -> &'static str {
        match self {
            Self::Builtin | Self::Strip => "",
            Self::Layout => "Layout",
            Self::Create => "Create",
            Self::Shell => "Windows shell",
            Self::Pinned => "Pinned and frequent commands",
            Self::Saved => "Saved commands",
            Self::More => "More actions",
        }
    }
}

#[derive(Clone)]
pub(crate) struct ContextMenuEntry {
    pub label: String,
    pub shortcut: String,
    pub(super) section: MenuSection,
    pub(super) action: ContextMenuAction,
    pub(super) enabled: bool,
    pub(super) checked: bool,
    pub(super) separator_before: bool,
    /// The icon Windows drew for a shell command, decoded once when the entry is built.
    pub(super) icon: Option<Arc<Image>>,
    search_context: String,
}

impl ContextMenuEntry {
    pub(super) fn new(
        label: impl Into<String>,
        shortcut: String,
        section: MenuSection,
        action: ContextMenuAction,
    ) -> Self {
        Self {
            label: label.into(),
            shortcut,
            section,
            action,
            enabled: true,
            checked: false,
            separator_before: false,
            icon: None,
            search_context: String::new(),
        }
    }

    pub(super) fn submenu(label: &str, section: MenuSection, children: Vec<Self>) -> Self {
        Self::new(
            label,
            String::new(),
            section,
            ContextMenuAction::Submenu(children),
        )
    }

    pub(super) fn shell(mut command: fs::ShellContextCommand) -> Self {
        let label = command.label.clone();
        let shortcut = command.shortcut.clone().unwrap_or_default();
        let enabled = command.enabled;
        let checked = command.checked;
        let separator_before = command.separator_before;
        let search_context = command.category.clone();
        let icon = command
            .icon_png
            .take()
            .map(|png| Arc::new(Image::from_bytes(ImageFormat::Png, png)));
        let action = match command.children.take() {
            Some(children) => ContextMenuAction::Submenu(
                children
                    .into_iter()
                    .map(|mut child| {
                        child.enabled &= enabled;
                        Self::shell(child)
                    })
                    .collect(),
            ),
            None => ContextMenuAction::Shell(command),
        };
        Self {
            label,
            shortcut,
            section: MenuSection::Shell,
            action,
            enabled,
            checked,
            separator_before,
            icon,
            search_context,
        }
    }

    pub(super) fn children(&self) -> Option<&[Self]> {
        match &self.action {
            ContextMenuAction::Submenu(children) => Some(children),
            _ => None,
        }
    }

    pub(super) fn pin_command(&self) -> Option<&fs::ShellContextCommand> {
        match &self.action {
            ContextMenuAction::Shell(command) if self.enabled && command.verb.is_some() => {
                Some(command)
            }
            _ => None,
        }
    }

    pub(super) fn matches_query(&self, query: &str) -> bool {
        [
            &self.label,
            &self.shortcut,
            &self.search_context,
            self.section.search_label(),
        ]
        .iter()
        .any(|text| text.to_lowercase().contains(query))
    }
}

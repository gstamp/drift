//! Searchable context menu state, actions, and overlay presentation.
use crate::panels::PanelId;
use crate::scroll::DriftScrollableElement as _;
use crate::{accent, bg_main, border_c, config, fs, text_dim, text_faint, text_main, Drift};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::Input;
use gpui_kit::component::{Icon, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::TestSupportExt as _;
use gpui_kit::*;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

mod appearance;
mod breadcrumb;
mod entries;
mod model;
pub(super) use model::ContextMenuEntry;
use model::{ContextMenuAction, MenuSection};
mod presentation;
use appearance::context_menu_appearance;
mod tree;
use tree::{visible_rows, ContextMenuRow};

enum FileMenuTarget {
    Selection {
        paths: Vec<PathBuf>,
        single_selected_folder: bool,
    },
    Background(PathBuf),
}

pub(crate) struct SearchableContextMenu {
    paths: Vec<PathBuf>,
    background: Option<PathBuf>,
    single_selected_folder: bool,
    anchor_x: f32,
    anchor_y: f32,
    shell_actions: ShellActions,
    breadcrumb: Option<(PanelId, String, bool)>,
    breadcrumb_initial_selection: bool,
    breadcrumb_reveal_selection: bool,
    breadcrumb_count: Option<usize>,
    breadcrumb_restore_target: Option<String>,
    breadcrumb_scroll: ScrollHandle,
    expanded: HashMap<Vec<usize>, bool>,
    popup_top: Option<f32>,
    pointer_position: Point<Pixels>,
    file_entries: Vec<ContextMenuEntry>,
}

#[cfg(test)]
impl SearchableContextMenu {
    pub(super) fn test_background(folder: PathBuf) -> Self {
        Self {
            paths: Vec::new(),
            background: Some(folder),
            single_selected_folder: false,
            anchor_x: 300.0,
            anchor_y: 200.0,
            shell_actions: ShellActions::Ready(Vec::new()),
            breadcrumb: None,
            breadcrumb_initial_selection: false,
            breadcrumb_reveal_selection: false,
            breadcrumb_count: None,
            breadcrumb_restore_target: None,
            breadcrumb_scroll: ScrollHandle::new(),
            expanded: HashMap::new(),
            popup_top: None,
            pointer_position: point(px(0.0), px(0.0)),
            file_entries: Vec::new(),
        }
    }

    pub(super) fn with_test_shell_commands(
        mut self,
        commands: Vec<fs::ShellContextCommand>,
    ) -> Self {
        self.shell_actions = ShellActions::Ready(commands);
        self
    }
}

enum ShellActions {
    Pending,
    Loading(Arc<()>),
    Ready(Vec<fs::ShellContextCommand>),
    Failed(String),
}

impl ShellActions {
    fn complete(
        &mut self,
        request: &Arc<()>,
        result: Result<Vec<fs::ShellContextCommand>, fs::FsError>,
    ) -> bool {
        if !matches!(self, Self::Loading(current) if Arc::ptr_eq(current, request)) {
            return false;
        }
        *self = match result {
            Ok(commands) => Self::Ready(commands),
            Err(error) => Self::Failed(error.to_string()),
        };
        true
    }
}

impl Drift {
    pub(super) fn context_menu_filter_changed(&mut self) {
        self.context_menus.sel = 0;
        self.context_menus.scroll.scroll_to_item(0);
        if let Some(menu) = &mut self.context_menus.menu {
            menu.expanded.clear();
        }
        // A match inside a group appears under its parent; select the command itself
        // so Enter runs it instead of collapsing the group.
        if !self.context.text().trim().is_empty() {
            if let Some(index) = self
                .context_menu_rows()
                .iter()
                .position(|row| row.entry.enabled && row.entry.children().is_none())
            {
                self.context_menus.sel = index;
            }
        }
        self.breadcrumb_filter_changed();
    }

    pub(super) fn show_file_context_menu(
        &mut self,
        id: PanelId,
        paths: Vec<PathBuf>,
        single_selected_folder: bool,
        position: (f32, f32),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_context_menu(
            id,
            FileMenuTarget::Selection {
                paths,
                single_selected_folder,
            },
            position,
            window,
            cx,
        );
    }

    pub(super) fn show_background_context_menu(
        &mut self,
        id: PanelId,
        folder: PathBuf,
        position: (f32, f32),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_context_menu(id, FileMenuTarget::Background(folder), position, window, cx);
    }

    fn show_context_menu(
        &mut self,
        id: PanelId,
        target: FileMenuTarget,
        position: (f32, f32),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Recycle Bin rows are shell item IDs, not files, so their menu holds
        // only Drift's restore and empty commands and skips the shell query.
        let recycle_bin = match &target {
            FileMenuTarget::Background(folder) => fs::is_recycle_bin_path(folder),
            FileMenuTarget::Selection { .. } => false,
        } || self
            .panels
            .get(&id)
            .and_then(|panel| panel.current_path.as_deref())
            .is_some_and(fs::is_recycle_bin_path);
        let portable = self.panel_portable_location(id).is_some();
        self.pending_context_menu = None;
        self.active = id;
        if let Some(panel) = self.panels.get_mut(&id) {
            panel.show_menu = false;
        }
        let (paths, background, single_selected_folder) = match target {
            FileMenuTarget::Selection {
                paths,
                single_selected_folder,
            } => (paths, None, single_selected_folder),
            FileMenuTarget::Background(folder) => (Vec::new(), Some(folder), false),
        };
        self.set_context_menu(Some(SearchableContextMenu {
            paths,
            background,
            single_selected_folder,
            anchor_x: position.0,
            anchor_y: position.1,
            shell_actions: if recycle_bin || portable {
                ShellActions::Ready(Vec::new())
            } else {
                ShellActions::Pending
            },
            breadcrumb: None,
            breadcrumb_initial_selection: false,
            breadcrumb_reveal_selection: false,
            breadcrumb_count: None,
            breadcrumb_restore_target: None,
            breadcrumb_scroll: ScrollHandle::new(),
            expanded: HashMap::new(),
            popup_top: None,
            pointer_position: window.mouse_position(),
            file_entries: Vec::new(),
        }));
        self.context.reset_text();
        self.context_menus.sel = 0;
        self.context_menus.scroll.scroll_to_item(0);
        self.context
            .input
            .update(cx, |state, cx| state.set_value("", window, cx));
        let focus = self.context.input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        self.context.input.update(cx, |state, cx| {
            state.set_placeholder("Select a system command...", window, cx)
        });
        if recycle_bin || portable {
            self.rebuild_file_context_menu();
        } else {
            self.load_context_menu_shell_actions(cx);
        }
    }

    fn dismiss_context_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_context_menu(None);
        self.pending_context_menu = None;
        window.focus(&self.chrome.focus_handle, cx);
        cx.notify();
    }

    fn load_context_menu_shell_actions(&mut self, cx: &mut Context<Self>) {
        // Third-party shell extensions may be slow, so enumerate them asynchronously while the
        // context menu is already open.
        let Some(menu) = self.context_menus.menu.as_mut() else {
            return;
        };
        if !matches!(
            menu.shell_actions,
            ShellActions::Pending | ShellActions::Failed(_)
        ) {
            return;
        }
        let request = Arc::new(());
        menu.shell_actions = ShellActions::Loading(request.clone());
        let paths = menu.paths.clone();
        let background = menu.background.clone();
        self.rebuild_file_context_menu();
        cx.notify();

        let query = cx.background_executor().spawn(async move {
            crate::shell_worker::list_shell_actions(&paths, background.as_deref())
        });
        cx.spawn(async move |this, cx| {
            let result = query.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(menu) = this.context_menus.menu.as_mut() {
                    if menu.shell_actions.complete(&request, result) {
                        this.rebuild_file_context_menu();
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    pub(super) fn filtered_context_menu_entries(&self) -> Vec<ContextMenuEntry> {
        if self
            .context_menus
            .menu
            .as_ref()
            .is_some_and(|menu| menu.breadcrumb.is_none())
        {
            return self
                .context_menu_rows()
                .into_iter()
                .map(|row| row.entry.clone())
                .collect();
        }
        let query = self.context.text().trim().to_lowercase();
        self.breadcrumb_menu_entries()
            .into_iter()
            .filter(|entry| query.is_empty() || entry.matches_query(&query))
            .collect()
    }

    fn context_menu_rows(&self) -> Vec<ContextMenuRow<'_>> {
        let Some(menu) = &self.context_menus.menu else {
            return Vec::new();
        };
        visible_rows(
            &menu.file_entries,
            &menu.expanded,
            &self.context.text().trim().to_lowercase(),
        )
    }

    fn toggle_shell_action_pin(&mut self, command: &fs::ShellContextCommand) {
        let Some(verb) = command.verb.as_ref() else {
            return;
        };
        if let Some(index) = self
            .settings
            .pinned_shell_actions
            .iter()
            .position(|pinned| pinned.verb.eq_ignore_ascii_case(verb))
        {
            self.settings.pinned_shell_actions.remove(index);
        } else {
            self.settings
                .pinned_shell_actions
                .push(config::PinnedShellAction {
                    verb: verb.clone(),
                    label: command.label.clone(),
                });
        }
        self.save_settings();
        self.rebuild_file_context_menu();
    }

    fn record_shell_action_use(&mut self, command: &fs::ShellContextCommand) {
        let key = entries::shell_usage_key(command);
        let usage = &mut self.settings.shell_action_usage;
        match usage.iter_mut().find(|usage| usage.key == key) {
            Some(usage) => usage.count = usage.count.saturating_add(1),
            None => usage.push(config::ShellActionUsage { key, count: 1 }),
        }
        // Halve old counts so a command used heavily months ago does not hold its spot.
        if usage.iter().any(|usage| usage.count > 64) {
            for usage in usage.iter_mut() {
                usage.count /= 2;
            }
            usage.retain(|usage| usage.count > 0);
        }
        self.save_settings();
    }

    pub(super) fn run_context_menu_item(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let entry = if self
            .context_menus
            .menu
            .as_ref()
            .is_some_and(|menu| menu.breadcrumb.is_some())
        {
            self.filtered_context_menu_entries().get(index).cloned()
        } else {
            let rows = self.context_menu_rows();
            let Some(row) = rows.get(index) else {
                return;
            };
            if !row.entry.enabled {
                return;
            }
            if row.entry.children().is_some() {
                let path = row.path.clone();
                let expanded = !row.expanded;
                if let Some(menu) = self.context_menus.menu.as_mut() {
                    menu.expanded.insert(path, expanded);
                }
                self.context_menus.sel = index;
                window.focus(&self.context.input.read(cx).focus_handle(cx), cx);
                cx.notify();
                return;
            }
            Some(row.entry.clone())
        };
        let Some(entry) = entry.filter(|entry| entry.enabled) else {
            return;
        };
        self.invoke_context_menu_entry(entry, window, cx);
    }

    /// Run a leaf entry from a list row or the icon strip and close the menu.
    pub(super) fn invoke_context_menu_entry(
        &mut self,
        entry: ContextMenuEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !entry.enabled {
            return;
        }
        if matches!(&entry.action, ContextMenuAction::LoadShellActions) {
            self.load_context_menu_shell_actions(cx);
            return;
        }
        let Some(menu) = self.take_context_menu() else {
            return;
        };
        self.context.reset_text();
        self.context
            .input
            .update(cx, |state, cx| state.set_value("", window, cx));
        window.focus(&self.chrome.focus_handle, cx);
        match entry.action {
            // Submenus open from the row, so a click never reaches a command here.
            ContextMenuAction::Submenu(_) => return,
            ContextMenuAction::Location(id, key, action) => {
                self.active = id;
                match action.as_str() {
                    "open" => self.navigate_breadcrumb(id, &key, cx),
                    "file" => self.open_path_with_default_app(PathBuf::from(&key), cx),
                    "tab" => self.open_location_tab(id, &key, window, cx),
                    "copy" => cx.write_to_clipboard(ClipboardItem::new_string(key)),
                    "edit" => {
                        self.open_address_selector(id, &key, window, cx);
                    }
                    "compact" | "breadcrumbs" => {
                        if action == "compact" {
                            self.settings.compact_paths = !self.settings.compact_paths;
                        } else {
                            self.settings.show_path_breadcrumbs =
                                !self.settings.show_path_breadcrumbs;
                        }
                        self.save_settings();
                    }
                    "right" | "bottom" => {
                        let edge = if action == "right" {
                            crate::TabSplitEdge::Right
                        } else {
                            crate::TabSplitEdge::Bottom
                        };
                        if let Err(error) = self.apply_tab_placement(
                            None,
                            Some(Self::empty_tab_snapshot(key)),
                            crate::TabPlacement::Split { panel: id, edge },
                            true,
                            window,
                            cx,
                        ) {
                            self.chrome.status_message = Some(error.to_string());
                        }
                    }
                    "window" => {
                        self.open_tab_snapshot_in_new_window(Self::empty_tab_snapshot(key), cx)
                    }
                    _ => {}
                }
            }
            ContextMenuAction::Drift(action) => self.run_action(&action, window, cx),
            ContextMenuAction::BackgroundProperties(path) => {
                if let Err(error) = fs::show_properties(&path) {
                    self.chrome.status_message = Some(error.to_string());
                }
            }
            ContextMenuAction::Saved(id) => self.run_shell_action(id, cx),
            ContextMenuAction::LoadShellActions => {}
            ContextMenuAction::Shell(command) => {
                self.record_shell_action_use(&command);
                let paths = menu.paths;
                let background = menu.background;
                cx.spawn(async move |this, cx| {
                    let result = if let Some(folder) = background.as_deref() {
                        fs::invoke_shell_background_command(folder, &command)
                    } else {
                        fs::invoke_shell_context_command(&paths, &command)
                    };
                    let _ = this.update(cx, |this, cx| {
                        match result {
                            Ok(()) => this.refresh_after_shell_action(&paths),
                            Err(error) => this.chrome.status_message = Some(error.to_string()),
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            ContextMenuAction::NativeMenu => {
                let paths = menu.paths;
                let background = menu.background;
                cx.spawn(async move |this, cx| {
                    let result = if let Some(folder) = background.as_deref() {
                        fs::show_shell_background_context_menu(folder)
                    } else {
                        fs::show_shell_context_menu(&paths)
                    };
                    let _ = this.update(cx, |this, cx| {
                        match result {
                            Ok(true) => this.refresh_after_shell_action(&paths),
                            Ok(false) => {}
                            Err(error) => this.chrome.status_message = Some(error.to_string()),
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
        }
        cx.notify();
    }

    fn context_menu_strip(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if self
            .context_menus
            .menu
            .as_ref()
            .is_some_and(|menu| menu.breadcrumb.is_some())
        {
            self.breadcrumb_menu_strip(window, cx)
        } else {
            self.file_context_menu_strip(window, cx)
        }
    }
    pub(super) fn context_menu_overlay(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.context_menus.menu.as_ref()?;
        let catcher = crate::overlay::dismiss_layer("context-menu-dismiss-surface")
            .test_support()
            .on_click(cx.listener(|this, _, window, cx| {
                cx.stop_propagation();
                this.dismiss_context_menu(window, cx);
            }))
            .on_mouse_up(
                MouseButton::Right,
                cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    this.dismiss_context_menu(window, cx);
                }),
            )
            .on_mouse_up(
                MouseButton::Middle,
                cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    this.dismiss_context_menu(window, cx);
                }),
            )
            .into_any_element();
        Some(
            div()
                .absolute()
                .inset_0()
                .child(catcher)
                .child(self.context_menu_strip(window, cx))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::ShellActions;
    use std::sync::Arc;

    #[test]
    fn a_reopened_menu_rejects_the_previous_query_result() {
        let old_request = Arc::new(());
        let current_request = Arc::new(());
        let mut state = ShellActions::Loading(current_request.clone());
        assert!(!state.complete(&old_request, Ok(Vec::new())));
        assert!(
            matches!(&state, ShellActions::Loading(request) if Arc::ptr_eq(request, &current_request))
        );
        assert!(state.complete(&current_request, Ok(Vec::new())));
        assert!(matches!(state, ShellActions::Ready(commands) if commands.is_empty()));
    }

    #[test]
    fn a_retry_cannot_be_overwritten_by_an_earlier_completion() {
        let first = Arc::new(());
        let mut state = ShellActions::Loading(first.clone());
        assert!(state.complete(&first, Err("extension failed".into())));
        assert!(matches!(&state, ShellActions::Failed(error) if error == "extension failed"));
        let retry = Arc::new(());
        state = ShellActions::Loading(retry.clone());
        assert!(!state.complete(&first, Ok(Vec::new())));
        assert!(state.complete(&retry, Ok(Vec::new())));
        assert!(!state.complete(&retry, Err("duplicate completion".into())));
        assert!(matches!(state, ShellActions::Ready(_)));
    }
}

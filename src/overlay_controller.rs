use super::*;

impl Drift {
    pub(super) fn close_overlays(&mut self) {
        self.cancel_inline_rename();
        self.close_other_overlays();
    }

    pub(super) fn close_other_overlays(&mut self) {
        self.breadcrumb_press = None;
        self.breadcrumb_hold_task = None;
        // One popup at a time: closing the current overlay clears its data.
        self.close_overlay();
        self.sidebar_state.group_menu = None;
        self.sidebar_state.bookmark_menu = None;
        self.servers.menu = None;
        self.view_peek = None;
        self.set_context_menu(None);
        self.details_columns_menu_open = None;
        for panel in self.panels.values_mut() {
            panel.listing.show_filter = false;
        }
        self.gestures.column_resize_drag = None;
        self.pickers.quick_commands_anchor = None;
        self.goto_state.inline = None;
        self.invalidate_goto_search_query();
        self.close_search_overlay();
        self.rename.prompt = None;
        self.rename.error = None;
        self.session.layout_save = layout_save::LayoutSaveState::default();
        self.settings_ui.advanced_open = false;
        self.keys.capturing = None;
    }

    pub(super) fn toggle_quick_commands(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_quick_commands_at(None, window, cx);
    }

    pub(super) fn toggle_quick_commands_at(
        &mut self,
        anchor: Option<(f32, f32)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let open = !self.overlays.is(Overlay::QuickCommands);
        self.close_overlays();
        self.set_overlay(Overlay::QuickCommands, open);
        self.pickers.quick_commands_anchor = open.then_some(anchor).flatten();
        if open {
            self.pickers.quick_commands_sel = 0;
            self.pickers.quick_commands_scroll.scroll_to_item(0);
        }
        window.focus(&self.chrome.focus_handle, cx);
        cx.notify();
    }
}

impl Drift {
    /// Opens `overlay`, replacing any other popup. The replaced popup's data is cleared.
    pub(crate) fn open_overlay(&mut self, overlay: Overlay) {
        if let Some(replaced) = self.overlays.open(overlay) {
            self.discard_overlay_data(replaced);
        }
    }

    /// Opens or closes `overlay`, as a boolean state would be set.
    pub(crate) fn set_overlay(&mut self, overlay: Overlay, open: bool) {
        if open {
            self.open_overlay(overlay);
        } else {
            self.close_overlay_if(overlay);
        }
    }

    /// Opens `overlay` when closed, and closes it when open.
    pub(crate) fn toggle_overlay(&mut self, overlay: Overlay) {
        if self.overlays.is(overlay) {
            self.close_overlay();
        } else {
            self.open_overlay(overlay);
        }
    }

    /// Closes whatever popup is open, clearing its data.
    pub(crate) fn close_overlay(&mut self) {
        if let Some(closed) = self.overlays.close() {
            self.discard_overlay_data(closed);
        }
    }

    /// Closes `overlay` when it is the one open. Returns whether it was.
    pub(crate) fn close_overlay_if(&mut self, overlay: Overlay) -> bool {
        self.close_overlay_matching(|open| open == overlay)
    }

    /// Closes the open popup when `matches` accepts it. Returns whether it did.
    pub(crate) fn close_overlay_matching(&mut self, matches: impl Fn(Overlay) -> bool) -> bool {
        match self.overlays.current() {
            Some(open) if matches(open) => {
                self.close_overlay();
                true
            }
            _ => false,
        }
    }

    /// Clears the data a popup keeps outside `Overlays`. Popups that hold only
    /// their panel id have nothing to clear.
    fn discard_overlay_data(&mut self, overlay: Overlay) {
        match overlay {
            Overlay::ContextMenu => self.context_menus.menu = None,
            Overlay::NamePrompt => self.rename.prompt = None,
            Overlay::DeleteConfirm => self.discard_delete_confirm(),
            Overlay::Setup => self.chrome.setup = None,
            Overlay::ServerProperties => self.servers.properties = None,
            Overlay::OperationDetails => self.operations_hub.report_copied = false,
            Overlay::LayoutSave => {
                self.session.layout_save = layout_save::LayoutSaveState::default()
            }
            Overlay::SidebarGroupMenu => self.sidebar_state.group_menu = None,
            Overlay::SidebarBookmarkMenu => self.sidebar_state.bookmark_menu = None,
            Overlay::DetailsColumns => self.details_columns_menu_open = None,
            Overlay::CommandPalette
            | Overlay::QuickCommands
            | Overlay::GoTo
            | Overlay::Search
            | Overlay::Rename
            | Overlay::Options
            | Overlay::AppMenu
            | Overlay::ZoomMenu(_)
            | Overlay::TabSwitcher(_)
            | Overlay::ClosedTabHistory(_)
            | Overlay::FolderViewMenu(_)
            | Overlay::TabOptions(_)
            | Overlay::OperationList
            | Overlay::ViewSelector(_) => {}
        }
    }

    /// Opens the context menu with `menu`, or closes it when `menu` is `None`.
    pub(crate) fn set_context_menu(&mut self, menu: Option<SearchableContextMenu>) {
        match menu {
            Some(menu) => {
                self.open_overlay(Overlay::ContextMenu);
                self.context_menus.menu = Some(menu);
            }
            None => {
                self.close_overlay_if(Overlay::ContextMenu);
                self.context_menus.menu = None;
            }
        }
    }

    /// Opens the name prompt with `prompt`, or closes it when `prompt` is `None`.
    pub(crate) fn set_name_prompt(&mut self, prompt: Option<NamePrompt>) {
        match prompt {
            Some(prompt) => {
                self.open_overlay(Overlay::NamePrompt);
                self.rename.prompt = Some(prompt);
            }
            None => {
                self.close_overlay_if(Overlay::NamePrompt);
                self.rename.prompt = None;
            }
        }
    }

    /// Opens the sidebar group menu with `menu`, or closes it when `menu` is `None`.
    pub(crate) fn set_sidebar_group_menu(&mut self, menu: Option<(String, Point<Pixels>)>) {
        match menu {
            Some(menu) => {
                self.open_overlay(Overlay::SidebarGroupMenu);
                self.sidebar_state.group_menu = Some(menu);
            }
            None => {
                self.close_overlay_if(Overlay::SidebarGroupMenu);
                self.sidebar_state.group_menu = None;
            }
        }
    }

    /// Opens the sidebar bookmark menu for a stored path, or closes it.
    pub(crate) fn set_sidebar_bookmark_menu(&mut self, menu: Option<(String, Point<Pixels>)>) {
        match menu {
            Some(menu) => {
                self.open_overlay(Overlay::SidebarBookmarkMenu);
                self.sidebar_state.bookmark_menu = Some(menu);
            }
            None => {
                self.close_overlay_if(Overlay::SidebarBookmarkMenu);
                self.sidebar_state.bookmark_menu = None;
            }
        }
    }

    /// Opens the details columns menu with `menu`, or closes it when `menu` is `None`.
    pub(crate) fn set_details_columns_menu(&mut self, menu: Option<DetailsColumnMenu>) {
        match menu {
            Some(menu) => {
                self.open_overlay(Overlay::DetailsColumns);
                self.details_columns_menu_open = Some(menu);
            }
            None => {
                self.close_overlay_if(Overlay::DetailsColumns);
                self.details_columns_menu_open = None;
            }
        }
    }

    /// Closes the view selector, whether it is a hover peek or an open overlay.
    pub(crate) fn close_view_selector(&mut self) {
        self.view_peek = None;
        self.close_overlay_matching(|o| matches!(o, Overlay::ViewSelector(_)));
    }

    /// Whether the view selector for `id` is showing: the overlay for it is
    /// open, or its hover peek is up while no popup is open.
    pub(crate) fn view_popup_open(&self, id: PanelId) -> bool {
        self.overlays.is(Overlay::ViewSelector(id))
            || (self.view_peek == Some(id) && self.overlays.current().is_none())
    }

    /// Takes the context menu's data and closes it.
    pub(crate) fn take_context_menu(&mut self) -> Option<SearchableContextMenu> {
        self.overlays.close_if(Overlay::ContextMenu);
        self.context_menus.menu.take()
    }
}

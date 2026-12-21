//! Pointer boundaries shared by popup content and its dismiss layer.
use gpui_kit::*;

use crate::panels::PanelId;

/// Covers the available parent bounds. Callers attach dismissal and focus restoration.
pub(crate) fn dismiss_layer(id: impl Into<ElementId>) -> Stateful<Div> {
    div()
        .id(id)
        .absolute()
        .inset_0()
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
        .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
}

/// Keeps content input from bubbling into dismissal or underlying controls.
pub(crate) fn popup_surface(id: impl Into<ElementId>) -> Stateful<Div> {
    div()
        .id(id)
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
        .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
        .on_mouse_up(MouseButton::Right, |_, _, cx| cx.stop_propagation())
        .on_mouse_up(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
        .on_click(|_, _, cx| cx.stop_propagation())
}

/// A popup that is open at most once at a time. Only the popups that hold no
/// data of their own are listed so far. Each one moves here as its opener and
/// its cleanup are migrated (architecture P1.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Overlay {
    CommandPalette,
    QuickCommands,
    GoTo,
    Search,
    Rename,
    Options,
    AppMenu,
    OperationDetails,
    /// The Drift Setup dialog. Its state lives on `Chrome::setup`.
    Setup,
    /// The confirmation before a permanent delete or emptying the Recycle
    /// Bin. Its data lives on `OperationsHub::confirm`.
    DeleteConfirm,
    /// The context menu. Its data lives on `Drift::context_menu`.
    ContextMenu,
    /// The name prompt. Its data lives on `Drift::name_prompt`.
    NamePrompt,
    /// The sidebar group menu. Its data lives on `Drift::sidebar_group_menu`.
    SidebarGroupMenu,
    /// The sidebar bookmark menu. Its data lives on `Sidebar::bookmark_menu`.
    SidebarBookmarkMenu,
    /// The details columns menu. Its data lives on `Drift::details_columns_menu_open`.
    DetailsColumns,
    /// The operation list. It holds no data of its own.
    OperationList,
    /// The view selector for one panel, opened by a click. Hover uses the
    /// peek state on `Drift::view_peek` instead.
    ViewSelector(PanelId),
    /// The layout save popup. Its data lives on `Drift::layout_save`.
    LayoutSave,
    /// The zoom popup for one panel's header.
    ZoomMenu(PanelId),
    /// The tab switcher for one panel.
    TabSwitcher(PanelId),
    /// The closed-tab history for one panel.
    ClosedTabHistory(PanelId),
    /// The folder view menu for one panel.
    FolderViewMenu(PanelId),
    /// The tab options menu for one panel.
    TabOptions(PanelId),
    /// The Properties dialog for a server file or folder.
    ServerProperties,
}

/// The one open popup, if any. Opening a popup replaces the previous one.
#[derive(Debug, Default)]
pub(crate) struct Overlays {
    current: Option<Overlay>,
}

impl Overlays {
    /// Opens `overlay`, returning the popup it replaced when that was a
    /// different one.
    pub(crate) fn open(&mut self, overlay: Overlay) -> Option<Overlay> {
        self.current
            .replace(overlay)
            .filter(|previous| *previous != overlay)
    }

    /// Closes whatever is open. Returns it, if anything was open.
    pub(crate) fn close(&mut self) -> Option<Overlay> {
        self.current.take()
    }

    /// Closes `overlay` only when it is the one open. Returns whether it was.
    pub(crate) fn close_if(&mut self, overlay: Overlay) -> bool {
        if self.current == Some(overlay) {
            self.current = None;
            true
        } else {
            false
        }
    }

    /// Opens or closes `overlay`, as a boolean state would be set.
    pub(crate) fn set(&mut self, overlay: Overlay, open: bool) {
        if open {
            self.open(overlay);
        } else {
            self.close_if(overlay);
        }
    }

    /// Closes the open popup when `matches` accepts it. Returns whether it did.
    pub(crate) fn close_if_matches(&mut self, matches: impl Fn(Overlay) -> bool) -> bool {
        match self.current {
            Some(overlay) if matches(overlay) => {
                self.current = None;
                true
            }
            _ => false,
        }
    }

    pub(crate) fn is(&self, overlay: Overlay) -> bool {
        self.current == Some(overlay)
    }

    pub(crate) fn current(&self) -> Option<Overlay> {
        self.current
    }

    /// The panel whose tab switcher is open, if it is.
    pub(crate) fn tab_switcher(&self) -> Option<PanelId> {
        match self.current {
            Some(Overlay::TabSwitcher(panel)) => Some(panel),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Overlay, Overlays};

    const ALL: [Overlay; 13] = [
        Overlay::OperationList,
        Overlay::ContextMenu,
        Overlay::NamePrompt,
        Overlay::SidebarGroupMenu,
        Overlay::DetailsColumns,
        Overlay::CommandPalette,
        Overlay::QuickCommands,
        Overlay::GoTo,
        Overlay::Search,
        Overlay::Rename,
        Overlay::Options,
        Overlay::AppMenu,
        Overlay::OperationDetails,
    ];

    #[test]
    fn every_pair_of_overlays_leaves_only_the_second_open() {
        for first in ALL {
            for second in ALL {
                let mut overlays = Overlays::default();
                overlays.open(first);
                let replaced = overlays.open(second);
                assert!(overlays.is(second), "{second:?} after {first:?}");
                if first == second {
                    assert_eq!(replaced, None, "reopening {first:?} replaces nothing");
                } else {
                    assert_eq!(replaced, Some(first));
                    assert!(!overlays.is(first), "{first:?} still open after {second:?}");
                }
                assert_eq!(overlays.current(), Some(second));
            }
        }
    }

    #[test]
    fn close_if_ignores_an_overlay_that_is_not_open() {
        let mut overlays = Overlays::default();
        overlays.open(Overlay::GoTo);
        assert!(!overlays.close_if(Overlay::Search));
        assert!(overlays.is(Overlay::GoTo));
        assert!(overlays.close_if(Overlay::GoTo));
        assert_eq!(overlays.current(), None);
    }
}

//! Spring-loaded folders: a file drag that rests on a folder opens it.
//!
//! As in Explorer, holding a drag over a folder row or an address-bar
//! segment for `SPRING_DELAY` opens that folder in its panel, so the drag
//! can continue into it. In Tree view a folder row expands instead. Moving
//! off the folder, or ending the drag, cancels the timer. Folders that are
//! themselves being dragged never spring open.
//!
//! Folder targets report the hover from their mouse-move handlers (GPUI
//! turns OLE drag-over into mouse moves too); the root's mouse-move, which
//! runs last, clears the target when nothing claimed the move.

use super::*;
use crate::right_drag::DropTarget;

pub(crate) const SPRING_DELAY: Duration = Duration::from_millis(800);

pub(crate) struct SpringTarget {
    panel: PanelId,
    target: DropTarget,
    /// The press came from the address bar, which always navigates.
    from_path_bar: bool,
    /// Set when a folder claimed the current mouse move.
    claimed: bool,
    _timer: Task<()>,
}

impl Drift {
    fn file_drag_in_progress(&self, cx: &App) -> bool {
        cx.has_active_drag() || self.right_drag_active()
    }

    fn drop_target_is_being_dragged(&self, target: &DropTarget) -> bool {
        match target {
            DropTarget::Folder(folder) => {
                self.gestures.drag_sources.iter().any(|path| path == folder)
                    || self.right_drag_paths().iter().any(|path| path == folder)
            }
            DropTarget::Portable(item) => {
                self.gestures
                    .drag_portable_sources
                    .iter()
                    .any(|source| source.key() == item.key())
                    || self
                        .right_drag_portable()
                        .iter()
                        .any(|source| source.item.key() == item.key())
            }
        }
    }

    /// A folder target under a drag, native or on a device/server.
    pub(super) fn hover_spring_drop_target(
        &mut self,
        id: PanelId,
        target: DropTarget,
        from_path_bar: bool,
        cx: &mut Context<Self>,
    ) {
        if !self.file_drag_in_progress(cx) {
            return;
        }
        if let Some(spring) = self.gestures.spring.as_mut() {
            if spring.panel == id && spring.target == target {
                spring.claimed = true;
                return;
            }
        }
        let already_open = match &target {
            DropTarget::Folder(folder) => self
                .panels
                .get(&id)
                .and_then(|panel| panel.current_path.as_deref())
                .is_some_and(|current| current == folder),
            DropTarget::Portable(item) => self
                .panels
                .get(&id)
                .is_some_and(|panel| panel.current == item.key()),
        };
        if already_open || self.drop_target_is_being_dragged(&target) {
            self.gestures.spring = None;
            return;
        }
        let hovered = target.clone();
        let timer = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SPRING_DELAY).await;
            let _ = this.update(cx, |this, cx| this.spring_open(id, &hovered, cx));
        });
        self.gestures.spring = Some(SpringTarget {
            panel: id,
            target,
            from_path_bar,
            claimed: true,
            _timer: timer,
        });
    }

    /// Root mouse-move, after the targets: forget a target nothing claimed.
    pub(super) fn settle_spring_target(&mut self, cx: &App) {
        if !self.file_drag_in_progress(cx) {
            self.gestures.spring = None;
            return;
        }
        match self.gestures.spring.as_mut() {
            Some(spring) if spring.claimed => spring.claimed = false,
            Some(_) => self.gestures.spring = None,
            None => {}
        }
    }

    fn spring_open(&mut self, id: PanelId, target: &DropTarget, cx: &mut Context<Self>) {
        let Some(spring) = self.gestures.spring.take() else {
            return;
        };
        if spring.panel != id || spring.target != *target || !self.file_drag_in_progress(cx) {
            return;
        }
        match target {
            DropTarget::Folder(folder) => {
                let tree = self
                    .panels
                    .get(&id)
                    .is_some_and(|panel| panel.view_options.view == ViewMode::Tree);
                if tree && !spring.from_path_bar {
                    let expanded = self
                        .panels
                        .get(&id)
                        .is_some_and(|panel| panel.expanded_tree_dirs.contains(folder));
                    if !expanded {
                        self.toggle_tree_dir(id, folder.to_path_buf(), cx);
                    }
                } else {
                    self.panel_navigate_path(id, folder, cx);
                }
            }
            DropTarget::Portable(item) => {
                self.panel_navigate(id, &item.key(), cx);
            }
        }
        cx.notify();
    }
}

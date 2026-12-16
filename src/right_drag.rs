//! Right-button file drags and the drop menu they open.
//!
//! As in Explorer, dragging files with the right mouse button
//! does not transfer anything on release. It opens a menu at the pointer:
//! Move here, Copy here, Create shortcuts here, Cancel. The bold item is what
//! a left-button drag would have done (Move inside Drift, Copy from another
//! app).
//!
//! GPUI only starts drags from the left button, so Drift tracks right drags
//! itself. A right press on a row already defers the context menu to the
//! release (`pending_context_menu`); moving far enough turns that press into
//! a drag instead. Folder rows and panel backgrounds report themselves as
//! the target from their mouse-move handlers, which run before the root's.
//! Incoming right-button drags from other apps arrive through OLE; the
//! platform layer records the button, and the drop opens the same menu.

use super::*;
use crate::drag_cue::DropEffect;

/// Pointer travel, in logical pixels, before a right press becomes a drag.
const RIGHT_DRAG_THRESHOLD: f32 = 6.0;

pub(crate) struct RightDrag {
    origin: Point<Pixels>,
    position: Point<Pixels>,
    started: bool,
    source_panel: PanelId,
    paths: Vec<PathBuf>,
    /// The folder under the pointer, with the panel that shows it.
    target: Option<(PanelId, PathBuf)>,
    /// Set when a row or background claimed this mouse move.
    claimed: bool,
}

pub(crate) struct DropMenu {
    paths: Vec<PathBuf>,
    destination: PathBuf,
    position: Point<Pixels>,
    /// What a left-button drop would have done; shown bold, run by Enter.
    default: fs::TransferMode,
}

impl DropMenu {
    /// Effect, label, accelerator key and element id of each menu item.
    fn items(&self) -> [(DropEffect, &'static str, &'static str, &'static str); 3] {
        [
            (DropEffect::Move, "Move here", "m", "drop-menu-move"),
            (DropEffect::Copy, "Copy here", "c", "drop-menu-copy"),
            (
                DropEffect::Shortcut,
                "Create shortcuts here",
                "s",
                "drop-menu-shortcut",
            ),
        ]
    }

    fn default_effect(&self) -> DropEffect {
        DropEffect::for_modifiers(Modifiers::default(), self.default)
    }
}

impl Drift {
    /// Paths of the right drag in progress (empty when there is none).
    pub(super) fn right_drag_paths(&self) -> &[PathBuf] {
        self.gestures
            .right_drag
            .as_ref()
            .filter(|drag| drag.started)
            .map_or(&[], |drag| drag.paths.as_slice())
    }

    pub(super) fn right_drag_active(&self) -> bool {
        self.gestures
            .right_drag
            .as_ref()
            .is_some_and(|drag| drag.started)
    }

    /// Root mouse-move: start, follow or end a right-button drag.
    pub(super) fn update_right_drag(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        self.gestures.pointer_position = event.position;
        if event.pressed_button != Some(MouseButton::Right) {
            if self
                .gestures
                .right_drag
                .take()
                .is_some_and(|drag| drag.started)
            {
                cx.notify();
            }
            return;
        }
        let Some(drag) = self.gestures.right_drag.as_mut() else {
            // Only a press on an item can become a drag; a press on blank
            // space keeps its background context menu.
            if let Some(pending) = self
                .pending_context_menu
                .as_ref()
                .filter(|pending| pending.background.is_none())
            {
                self.gestures.right_drag = Some(RightDrag {
                    origin: event.position,
                    position: event.position,
                    started: false,
                    source_panel: pending.panel_id,
                    paths: Vec::new(),
                    target: None,
                    claimed: false,
                });
            }
            return;
        };
        drag.position = event.position;
        if !std::mem::take(&mut drag.claimed) {
            drag.target = None;
        }
        if drag.started {
            cx.notify();
            return;
        }
        let travel = event.position - drag.origin;
        if f32::from(travel.x).abs() <= RIGHT_DRAG_THRESHOLD
            && f32::from(travel.y).abs() <= RIGHT_DRAG_THRESHOLD
        {
            return;
        }
        let panel = drag.source_panel;
        let from_recycle_bin = self
            .panels
            .get(&panel)
            .and_then(|panel| panel.current_path.as_deref())
            .is_some_and(fs::is_recycle_bin_path);
        let paths: Vec<PathBuf> = if from_recycle_bin {
            Vec::new()
        } else {
            self.panel_selected_rows(panel)
                .into_iter()
                .map(|(path, _)| path)
                .collect()
        };
        if paths.is_empty() {
            self.gestures.right_drag = None;
            return;
        }
        if let Some(drag) = self.gestures.right_drag.as_mut() {
            drag.paths = paths;
            drag.started = true;
        }
        // The press became a drag, so its release must not open the
        // item context menu.
        self.pending_context_menu = None;
        cx.notify();
    }

    /// A folder row or panel background under a right drag claims the move.
    fn claim_right_drop_target(&mut self, id: PanelId, folder: PathBuf, cx: &mut Context<Self>) {
        let Some(drag) = self
            .gestures
            .right_drag
            .as_mut()
            .filter(|drag| drag.started)
        else {
            return;
        };
        if drag.claimed {
            return;
        }
        drag.claimed = true;
        let target = Some((id, folder));
        if drag.target != target {
            drag.target = target;
            cx.notify();
        }
    }

    fn right_drop_target_is(&self, id: PanelId, folder: &Path) -> bool {
        self.gestures
            .right_drag
            .as_ref()
            .and_then(|drag| drag.target.as_ref())
            .is_some_and(|(panel, target)| *panel == id && target == folder)
    }

    /// Make a row a right-drag target: folders highlight and claim the drop,
    /// other rows let it fall through to the panel background.
    pub(super) fn right_drop_row<E: InteractiveElement + Styled>(
        &self,
        element: E,
        id: PanelId,
        target: Option<PathBuf>,
        is_folder: bool,
        cx: &mut Context<Self>,
    ) -> E {
        self.folder_drop_target(element, id, target, is_folder, false, cx)
    }

    /// A folder drop target shared by rows and address-bar segments: the
    /// right-drag highlight and claim, and spring-loading (`spring_folders`).
    pub(super) fn folder_drop_target<E: InteractiveElement + Styled>(
        &self,
        element: E,
        id: PanelId,
        target: Option<PathBuf>,
        is_folder: bool,
        from_path_bar: bool,
        cx: &mut Context<Self>,
    ) -> E {
        let Some(folder) = target.filter(|_| is_folder) else {
            return element;
        };
        let element = if self.right_drop_target_is(id, &folder) {
            element
                .bg(accent(self.palette).alpha(0.12))
                .border_color(accent(self.palette))
        } else {
            element
        };
        element.on_mouse_move(cx.listener(move |this, _: &MouseMoveEvent, _, cx| {
            this.claim_right_drop_target(id, folder.clone(), cx);
            this.hover_spring_folder(id, folder.clone(), from_path_bar, cx);
        }))
    }

    /// Make a panel's content area a right-drag target for its directory.
    pub(super) fn right_drop_background<E: InteractiveElement>(
        &self,
        element: E,
        id: PanelId,
        cx: &mut Context<Self>,
    ) -> E {
        element.on_mouse_move(cx.listener(move |this, _: &MouseMoveEvent, _, cx| {
            if this.right_drag_active() {
                if let Some(folder) = this.panel_directory(id) {
                    this.claim_right_drop_target(id, folder, cx);
                }
            }
        }))
    }

    /// Root right-button release: end a drag with the drop menu, or open the
    /// context menu a plain right click deferred.
    pub(super) fn finish_right_press(
        &mut self,
        event: &MouseUpEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(drag) = self.gestures.right_drag.take().filter(|drag| drag.started) {
            self.pending_context_menu = None;
            if let Some((_, destination)) = drag.target {
                self.open_drop_menu(
                    drag.paths,
                    destination,
                    fs::TransferMode::Move,
                    event.position,
                );
            }
            cx.notify();
            return;
        }
        self.open_pending_context_menu(
            (f32::from(event.position.x), f32::from(event.position.y)),
            window,
            cx,
        );
    }

    pub(super) fn open_drop_menu(
        &mut self,
        paths: Vec<PathBuf>,
        destination: PathBuf,
        default: fs::TransferMode,
        position: Point<Pixels>,
    ) {
        if paths.is_empty() {
            return;
        }
        self.set_context_menu(None);
        self.gestures.drop_menu = Some(DropMenu {
            paths,
            destination,
            position,
            default,
        });
    }

    /// A drop the user still has to choose for: a right-button drag from
    /// another app. Opens the menu at the pointer.
    pub(super) fn ask_drop_effect(&mut self, paths: Vec<PathBuf>, destination: PathBuf) {
        let position = self.gestures.pointer_position;
        self.open_drop_menu(paths, destination, fs::TransferMode::Copy, position);
    }

    fn choose_drop_effect(&mut self, effect: Option<DropEffect>, cx: &mut Context<Self>) {
        if let Some(menu) = self.gestures.drop_menu.take() {
            if let Some(effect) = effect {
                self.queue_drag_drop(menu.paths, menu.destination, effect);
            }
        }
        cx.notify();
    }

    /// Keys while the drop menu is open, or Escape during a right drag.
    pub(super) fn drop_menu_key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        if self.gestures.drop_menu.is_none() {
            if key == "escape" && self.right_drag_active() {
                self.gestures.right_drag = None;
                self.pending_context_menu = None;
                cx.notify();
                return true;
            }
            return false;
        }
        let effect = match key {
            "escape" => None,
            "enter" => self
                .gestures
                .drop_menu
                .as_ref()
                .map(DropMenu::default_effect),
            key => match self.gestures.drop_menu.as_ref().and_then(|menu| {
                menu.items()
                    .into_iter()
                    .find(|(_, _, accelerator, _)| *accelerator == key)
            }) {
                Some((effect, ..)) => Some(effect),
                None => return true,
            },
        };
        self.choose_drop_effect(effect, cx);
        true
    }

    /// Status-bar text for the panel a right drag is over.
    pub(super) fn right_drag_hint(&self, id: PanelId) -> Option<String> {
        let drag = self
            .gestures
            .right_drag
            .as_ref()
            .filter(|drag| drag.started)?;
        let (panel, _) = drag.target.as_ref()?;
        (*panel == id).then(|| crate::drag_cue::choose_hint(drag.paths.len()))
    }

    /// The ghost that follows a right drag (GPUI draws left-drag ghosts).
    pub(super) fn right_drag_ghost(&self) -> Option<AnyElement> {
        let drag = self
            .gestures
            .right_drag
            .as_ref()
            .filter(|drag| drag.started)?;
        let noun = if drag.paths.len() == 1 {
            "item"
        } else {
            "items"
        };
        Some(
            div()
                .id("right-drag-ghost")
                .test_support()
                .absolute()
                .left(drag.position.x + px(12.0))
                .top(drag.position.y + px(12.0))
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .px_3()
                .py_1()
                .rounded_md()
                .bg(accent(self.palette))
                .text_color(rgb(0xffffff))
                .text_sm()
                .child(Icon::new(IconName::Menu).small())
                .child(format!("{} {noun}", drag.paths.len()))
                .into_any_element(),
        )
    }

    pub(super) fn drop_menu_overlay(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let menu = self.gestures.drop_menu.as_ref()?;
        let default = menu.default_effect();
        let width = 220.0;
        let height = 4.0 * 30.0 + 9.0 + 8.0;
        let viewport = window.viewport_size();
        let left = f32::from(menu.position.x)
            .min(f32::from(viewport.width) - width - 4.0)
            .max(0.0);
        let top = f32::from(menu.position.y)
            .min(f32::from(viewport.height) - height - 4.0)
            .max(0.0);
        let item = |id: &'static str,
                    icon: IconName,
                    label: &'static str,
                    bold: bool,
                    effect: Option<DropEffect>,
                    cx: &mut Context<Self>| {
            div()
                .id(id)
                .test_support()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .h(px(30.0))
                .px_3()
                .rounded_md()
                .cursor_pointer()
                .hover(|style| style.bg(bg_hover(self.palette)))
                .when(bold, |element| element.font_weight(FontWeight::BOLD))
                .child(Icon::new(icon).small())
                .child(label)
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.choose_drop_effect(effect, cx);
                    window.focus(&this.chrome.focus_handle, cx);
                }))
        };
        let mut list = crate::overlay::popup_surface("drop-menu")
            .test_support()
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(width))
            .p_1()
            .flex()
            .flex_col()
            .bg(bg_main(self.palette))
            .border_1()
            .border_color(border_c(self.palette))
            .rounded_md()
            .shadow_lg()
            .text_sm();
        for (effect, label, _, id) in menu.items() {
            list = list.child(item(
                id,
                effect.icon(),
                label,
                effect == default,
                Some(effect),
                cx,
            ));
        }
        list = list
            .child(div().my_1().h(px(1.0)).bg(border_c(self.palette)))
            .child(item(
                "drop-menu-cancel",
                IconName::X,
                "Cancel",
                false,
                None,
                cx,
            ));
        let catcher = crate::overlay::dismiss_layer("drop-menu-dismiss-surface")
            .on_click(cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.choose_drop_effect(None, cx);
            }))
            .on_mouse_up(
                MouseButton::Right,
                cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.choose_drop_effect(None, cx);
                }),
            );
        Some(
            div()
                .absolute()
                .inset_0()
                .child(catcher)
                .child(list)
                .into_any_element(),
        )
    }
}

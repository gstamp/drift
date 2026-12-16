//! What a file drop will do, and how Drift shows it before the drop.
//!
//! The held modifiers pick the effect, the same way for internal drags and
//! for drags arriving from other apps:
//!
//! - Alt creates shortcuts (it wins over every other modifier).
//! - Ctrl copies (it wins over Shift).
//! - Shift moves.
//! - With no modifier, the source decides: drags that start in Drift move,
//!   drags from other apps copy.
//!
//! A right-button drag ignores the modifiers and asks with a drop menu
//! instead (`DropEffect::Choose`, see `right_drag`).
//!
//! The drag ghost and the hovered panel's status bar read the same function
//! the drop handlers use, so the cue shown is the operation that runs.

use crate::fs;
use gpui_kit::assets::IconName;
use gpui_kit::Modifiers;

use crate::fs::TransferMode;
use crate::panels::PanelId;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropEffect {
    Copy,
    Move,
    Shortcut,
    /// A right-button drop: ask with the drop menu (see `right_drag`).
    Choose,
}

impl DropEffect {
    pub fn for_modifiers(modifiers: Modifiers, default: TransferMode) -> Self {
        if modifiers.alt {
            Self::Shortcut
        } else if modifiers.control {
            Self::Copy
        } else if modifiers.shift {
            Self::Move
        } else {
            match default {
                TransferMode::Copy => Self::Copy,
                TransferMode::Move => Self::Move,
            }
        }
    }

    pub fn icon(self) -> IconName {
        match self {
            Self::Copy => IconName::CopyPlus,
            Self::Move => IconName::CornerDownRight,
            Self::Shortcut => IconName::Link,
            Self::Choose => IconName::Menu,
        }
    }

    /// Short label for the drag ghost, e.g. "Move 3 items".
    pub fn ghost_label(self, items: usize) -> String {
        let noun = if items == 1 { "item" } else { "items" };
        match self {
            Self::Copy => format!("Copy {items} {noun}"),
            Self::Move => format!("Move {items} {noun}"),
            Self::Shortcut => format!("Shortcut to {items} {noun}"),
            Self::Choose => format!("{items} {noun}"),
        }
    }

    /// Status-bar hint naming the drop effect and how to change it.
    pub fn status_hint(self, items: usize) -> String {
        let noun = if items == 1 { "item" } else { "items" };
        let action = match self {
            Self::Copy => format!("Drop to copy {items} {noun}"),
            Self::Move => format!("Drop to move {items} {noun}"),
            Self::Shortcut => format!("Drop to create shortcuts to {items} {noun}"),
            Self::Choose => return choose_hint(items),
        };
        let others = [
            (Self::Copy, "Ctrl to copy"),
            (Self::Move, "Shift to move"),
            (Self::Shortcut, "Alt for shortcuts"),
        ]
        .into_iter()
        .filter(|(effect, _)| *effect != self)
        .map(|(_, hint)| hint)
        .collect::<Vec<_>>()
        .join(" · ");
        format!("{action} · {others}")
    }
}

/// Status-bar hint for a right-button drag, which asks on release.
pub fn choose_hint(items: usize) -> String {
    let noun = if items == 1 { "item" } else { "items" };
    format!("Release to choose what to do with {items} {noun}: move, copy or create shortcuts")
}

/// The file drag currently over a panel. GPUI does not expose the active
/// drag payload, so panels record it from drag-move events.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DragCue {
    pub panel: PanelId,
    pub items: usize,
    pub default: TransferMode,
}

impl DragCue {
    pub fn effect(&self, modifiers: Modifiers) -> DropEffect {
        DropEffect::for_modifiers(modifiers, self.default)
    }
}

/// The ghost that follows the pointer during an internal file drag. It reads
/// the live modifiers on each frame, so holding Ctrl, Shift or Alt changes it.
pub struct FileDragGhost {
    pub items: usize,
    pub palette: crate::config::Resolved,
}

pub(crate) fn drag_effect(modifiers: Modifiers, default: fs::TransferMode) -> DropEffect {
    // Drags from other apps (default Copy) made with the right button ask
    // what to do, as Explorer does.
    if default == fs::TransferMode::Copy && platform_right_button_file_drag() {
        return DropEffect::Choose;
    }
    DropEffect::for_modifiers(modifiers, default)
}

/// Whether the current or last file drag from another app used the right
/// mouse button. The Windows OLE drop target records it.
pub(crate) fn platform_right_button_file_drag() -> bool {
    #[cfg(windows)]
    {
        gpui_windows::right_button_file_drag()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(control: bool, shift: bool, alt: bool) -> Modifiers {
        Modifiers {
            control,
            shift,
            alt,
            ..Default::default()
        }
    }

    #[test]
    fn modifiers_pick_the_effect_with_documented_precedence() {
        use DropEffect::*;
        use TransferMode as T;
        for (default, control, shift, alt, expected) in [
            (T::Move, false, false, false, Move),
            (T::Copy, false, false, false, Copy),
            (T::Move, true, false, false, Copy),
            (T::Copy, false, true, false, Move),
            (T::Move, true, true, false, Copy),
            (T::Move, false, false, true, Shortcut),
            (T::Copy, true, true, true, Shortcut),
        ] {
            assert_eq!(
                DropEffect::for_modifiers(keys(control, shift, alt), default),
                expected,
                "default {default:?}, ctrl {control}, shift {shift}, alt {alt}"
            );
        }
    }

    #[test]
    fn cue_text_names_the_effect_and_the_alternatives() {
        assert_eq!(DropEffect::Move.ghost_label(1), "Move 1 item");
        assert_eq!(DropEffect::Copy.ghost_label(3), "Copy 3 items");
        assert_eq!(DropEffect::Shortcut.ghost_label(2), "Shortcut to 2 items");
        assert_eq!(
            DropEffect::Move.status_hint(2),
            "Drop to move 2 items · Ctrl to copy · Alt for shortcuts"
        );
        assert_eq!(
            DropEffect::Copy.status_hint(1),
            "Drop to copy 1 item · Shift to move · Alt for shortcuts"
        );
        assert_eq!(
            DropEffect::Shortcut.status_hint(1),
            "Drop to create shortcuts to 1 item · Ctrl to copy · Shift to move"
        );
    }
}

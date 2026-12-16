//! Keep native focused-input navigation and IME, while moving every filename's
//! lightweight selection with the same semantic action.
use crate::rename_text::{Deletion, Movement};
use crate::Drift;
use gpui_kit::base::actions::{SelectLeft, SelectRight};
use gpui_kit::component::input;
use gpui_kit::{Context, InteractiveElement};

pub(crate) fn bind<E: InteractiveElement>(element: E, cx: &mut Context<Drift>) -> E {
    macro_rules! movement {
        ($element:expr, $action:ty, $movement:expr, $extend:expr) => {
            $element.capture_action(cx.listener(|app, _: &$action, window, cx| {
                app.move_inline_cursors($movement, $extend, window, cx);
            }))
        };
    }
    macro_rules! deletion {
        ($element:expr, $action:ty, $deletion:expr) => {
            $element.capture_action(cx.listener(|app, _: &$action, window, cx| {
                if app.delete_inline_text($deletion, window, cx) {
                    cx.stop_propagation();
                }
            }))
        };
    }
    let element = movement!(element, input::MoveLeft, Movement::Left, false);
    let element = movement!(element, input::MoveRight, Movement::Right, false);
    let element = movement!(element, SelectLeft, Movement::Left, true);
    let element = movement!(element, SelectRight, Movement::Right, true);
    let element = movement!(
        element,
        input::MoveToPreviousWord,
        Movement::WordLeft,
        false
    );
    let element = movement!(element, input::MoveToNextWord, Movement::WordRight, false);
    let element = movement!(
        element,
        input::SelectToPreviousWordStart,
        Movement::WordLeft,
        true
    );
    let element = movement!(
        element,
        input::SelectToNextWordEnd,
        Movement::WordRight,
        true
    );
    let element = movement!(element, input::MoveHome, Movement::Start, false);
    let element = movement!(element, input::MoveEnd, Movement::End, false);
    let element = movement!(element, input::MoveToStartOfLine, Movement::Start, false);
    let element = movement!(element, input::MoveToEndOfLine, Movement::End, false);
    let element = movement!(element, input::MoveToStart, Movement::Start, false);
    let element = movement!(element, input::MoveToEnd, Movement::End, false);
    let element = movement!(element, input::SelectToStart, Movement::Start, true);
    let element = movement!(element, input::SelectToEnd, Movement::End, true);
    let element = movement!(element, input::SelectToStartOfLine, Movement::Start, true);
    let element = movement!(element, input::SelectToEndOfLine, Movement::End, true);
    let element = movement!(element, input::SelectAll, Movement::All, false);
    let element = deletion!(element, input::Backspace, Deletion::Backward);
    let element = deletion!(element, input::Delete, Deletion::Forward);
    let element = deletion!(
        element,
        input::DeleteToPreviousWordStart,
        Deletion::WordBackward
    );
    let element = deletion!(element, input::DeleteToNextWordEnd, Deletion::WordForward);
    let element = deletion!(element, input::DeleteToBeginningOfLine, Deletion::ToStart);
    let element = deletion!(element, input::DeleteToEndOfLine, Deletion::ToEnd);
    element
        .capture_action(cx.listener(|app, _: &input::Cut, window, cx| {
            if app.cut_inline_text(window, cx) {
                cx.stop_propagation();
            }
        }))
        .capture_action(cx.listener(|app, _: &input::Undo, window, cx| {
            if app.undo_inline_text(false, window, cx) {
                cx.stop_propagation();
            }
        }))
        .capture_action(cx.listener(|app, _: &input::Redo, window, cx| {
            if app.undo_inline_text(true, window, cx) {
                cx.stop_propagation();
            }
        }))
}

//! A single-line input and the text it holds, kept together.
//!
//! The window used to hold an `Entity<InputState>` and a `String` mirror of its
//! value as two fields. The input's change subscription updates the mirror, so the
//! two never drift apart. This type owns both, so a field is one thing.

use gpui_kit::component::input::InputState;
use gpui_kit::Entity;

pub(crate) struct TextField {
    /// The input entity. Its change events update `text` through `set_text`.
    pub(crate) input: Entity<InputState>,
    text: String,
}

impl TextField {
    pub(crate) fn new(input: Entity<InputState>) -> Self {
        Self {
            input,
            text: String::new(),
        }
    }

    pub(crate) fn with_text(input: Entity<InputState>, text: String) -> Self {
        Self { input, text }
    }

    /// The text last reported by the input's change subscription.
    pub(crate) fn text(&self) -> &str {
        &self.text
    }

    /// Records the input's new value. Called from the change subscription.
    pub(crate) fn set_text(&mut self, value: String) {
        self.text = value;
    }

    /// Forgets the text. Clear the input as well: its change event lands after the
    /// clear, so the text is reset here rather than waiting for that event.
    pub(crate) fn reset_text(&mut self) {
        self.text.clear();
    }
}

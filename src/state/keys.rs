//! Key input state: the keymap capture in the options panel, the key sequence
//! being matched, and the type-to-select buffer.

use std::time::Instant;

use crate::commands::Command;

pub(crate) struct KeyInput {
    /// The keymap capture in progress, if any: the command being rebound.
    pub(crate) capturing: Option<Command>,
    pub(crate) capturing_alias: bool,
    pub(crate) captured_sequence: Vec<String>,
    pub(crate) pending_key_sequence: Option<(String, Instant)>,
    pub(crate) type_select_buffer: String,
    pub(crate) type_select_started_at: Option<Instant>,
}

impl KeyInput {
    pub(crate) fn new() -> Self {
        Self {
            capturing: None,
            capturing_alias: false,
            captured_sequence: Vec::new(),
            pending_key_sequence: None,
            type_select_buffer: String::new(),
            type_select_started_at: None,
        }
    }
}

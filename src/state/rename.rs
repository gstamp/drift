//! Rename state: the rename options and find/replace inputs, the rename session,
//! the name prompt for a new item, and the inline rename editor.

use crate::inline_rename;
use crate::rename_session::RenameSession;
use crate::text_field::TextField;
use crate::NamePrompt;
use gpui_kit::component::input::InputState;
use gpui_kit::Entity;

pub(crate) struct Rename {
    pub(crate) use_date: bool,
    pub(crate) use_id: bool,
    /// The find and replace inputs of the batch rename dialog.
    pub(crate) find: TextField,
    pub(crate) replace: TextField,
    /// The name typed into the name prompt for a new item.
    pub(crate) name: TextField,
    pub(crate) error: Option<String>,
    pub(crate) pending: bool,
    pub(crate) prompt: Option<NamePrompt>,
    pub(crate) inline: Option<inline_rename::Session>,
    pub(crate) session: RenameSession,
}

impl Rename {
    pub(crate) fn new(
        find: Entity<InputState>,
        replace: Entity<InputState>,
        name: Entity<InputState>,
    ) -> Self {
        Self {
            use_date: false,
            use_id: false,
            find: TextField::new(find),
            replace: TextField::new(replace),
            name: TextField::new(name),
            error: None,
            pending: false,
            prompt: None,
            inline: None,
            session: RenameSession::default(),
        }
    }
}

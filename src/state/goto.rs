//! Go-to state: the query input, the folder read that previews a typed path,
//! the selection in the go-to list, and which of its sections are collapsed.

use crate::navigation::{new_goto_read_worker, GoToReadWorker};
use crate::panels::PanelId;
use crate::text_field::TextField;
use crate::GoToSection;
use gpui_kit::ScrollHandle;
use std::collections::HashSet;
use std::path::PathBuf;

pub(crate) struct GoTo {
    pub(crate) query: TextField,
    pub(crate) read: GoToReadWorker,
    pub(crate) read_generation: u64,
    pub(crate) read_pending: Option<(PathBuf, u64, bool, bool)>,
    pub(crate) confirm_generation: u64,
    pub(crate) inline: Option<PanelId>,
    pub(crate) sel: usize,
    pub(crate) selection_active: bool,
    pub(crate) scroll: ScrollHandle,
    pub(crate) collapsed_sections: HashSet<GoToSection>,
}

impl GoTo {
    pub(crate) fn new(query: TextField, scroll: ScrollHandle) -> Self {
        Self {
            query,
            read: new_goto_read_worker(),
            read_generation: 1,
            read_pending: None,
            confirm_generation: 0,
            inline: None,
            sel: 0,
            selection_active: false,
            scroll,
            collapsed_sections: HashSet::new(),
        }
    }
}

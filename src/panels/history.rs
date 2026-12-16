//! Back and forward history of one panel: the folders it has shown, and the
//! position of the one on screen.

/// The folders a panel has visited, oldest first, and the index of the current one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct History {
    pub entries: Vec<String>,
    pub index: usize,
}

impl History {
    /// A history holding only the starting folder.
    pub fn new(start_key: String) -> Self {
        Self {
            entries: vec![start_key],
            index: 0,
        }
    }
}

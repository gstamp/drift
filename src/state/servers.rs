//! Server accounts state: the account manager, the add-server dialog, the
//! sidebar row menu and the sign-out confirmation.

use std::sync::Arc;

use crate::server_dialog::AddServer;
use crate::webdav::accounts::DavAccount;
use crate::webdav::manager::ServerManager;
use gpui_kit::component::input::InputState;
use gpui_kit::{Entity, Pixels, Point, Subscription, Task};

pub(crate) struct Servers {
    pub(crate) manager: Arc<ServerManager>,
    pub(crate) dialog: Option<ServerDialog>,
    /// The sidebar menu for a server row: its device ID and where it opened.
    pub(crate) menu: Option<(String, Point<Pixels>)>,
    pub(crate) remove: Option<RemoveConfirm>,
    /// The device ID of the account added last, whose sidebar row plays an
    /// entrance the first time it is drawn.
    pub(crate) added: Option<String>,
    /// The in-app Properties dialog for a server item.
    pub(crate) properties: Option<LocationProperties>,
}

impl Servers {
    pub(crate) fn new(manager: Arc<ServerManager>) -> Self {
        Self {
            manager,
            dialog: None,
            menu: None,
            remove: None,
            added: None,
            properties: None,
        }
    }
}

/// Details shown by the Properties dialog for a server file or folder.
#[derive(Clone)]
pub(crate) struct LocationProperties {
    pub(crate) title: String,
    pub(crate) subtitle: String,
    pub(crate) rows: Vec<(String, String)>,
}

/// The open add-server dialog. Its inputs are made when it opens and
/// dropped when it closes, so startup builds none of them.
pub(crate) struct ServerDialog {
    pub(crate) model: AddServer,
    pub(crate) address: Entity<InputState>,
    pub(crate) login: Entity<InputState>,
    pub(crate) password: Entity<InputState>,
    /// The running request or browser poll. Dropping it cancels it.
    pub(crate) task: Option<Task<()>>,
    pub(crate) _subscriptions: Vec<Subscription>,
}

/// "Sign out and remove?" for one account.
pub(crate) struct RemoveConfirm {
    pub(crate) account: DavAccount,
    /// Signing out is under way.
    pub(crate) pending: bool,
    pub(crate) task: Option<Task<()>>,
}

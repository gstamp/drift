//! Server accounts in the window: the add-server dialog's background work
//! and browser polling, signing out, and the commands and sidebar menu that
//! lead there. The dialog's steps live in `server_dialog`; drawing it is in
//! `render/server_ui.rs`.

use super::*;
use crate::portable_devices::{PortableError, PortableItemRef};
use crate::server_dialog::{AddServer, PollNext, Step, Work};
use crate::state::servers::{RemoveConfirm, ServerDialog};
use crate::webdav::accounts::DavAccount;
use crate::webdav::login_flow::{LoginFlow, ServerProbe, POLL_INTERVAL};
use crate::webdav::manager::{Removed, ServerManager};

/// A finished piece of dialog work.
enum Outcome {
    Probed(Result<ServerProbe, PortableError>),
    BrowserStarted(Result<LoginFlow, PortableError>),
    Saved(Result<DavAccount, PortableError>),
}

fn perform(manager: &ServerManager, work: Work) -> Outcome {
    match work {
        Work::Probe { address } => Outcome::Probed(manager.probe(&address)),
        Work::StartBrowser { server_url } => {
            Outcome::BrowserStarted(manager.start_browser_sign_in(&server_url))
        }
        Work::SignIn {
            server_url,
            kind,
            login_name,
            password,
            replace,
        } => Outcome::Saved(manager.sign_in_with_password(
            &server_url,
            kind,
            &login_name,
            &password,
            replace.as_deref(),
        )),
        Work::FinishBrowser { grant, replace } => {
            Outcome::Saved(manager.finish_browser_sign_in(&grant, replace.as_deref()))
        }
    }
}

/// The Files location of a server device, which its sidebar row opens.
pub(crate) fn server_files_location(device: &portable_devices::PortableDevice) -> PortableItemRef {
    crate::webdav::files_location(device)
}

impl Drift {
    /// Open the add-server dialog, or the sign-in-again dialog for `again`.
    pub(crate) fn open_add_server(
        &mut self,
        again: Option<DavAccount>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_overlays();
        self.servers.menu = None;
        self.servers.remove = None;
        let (model, work) = match &again {
            Some(account) => {
                let (model, work) = AddServer::sign_in_again(account);
                (model, Some(work))
            }
            None => (AddServer::new(), None),
        };
        let address_text = again.as_ref().map(|account| match account.kind {
            crate::webdav::accounts::AccountKind::Nextcloud => account.server_url.clone(),
            crate::webdav::accounts::AccountKind::Webdav => account.dav_url.clone(),
        });
        let address = cx.new(|cx| {
            let input =
                InputState::new(window, cx).placeholder("cloud.example.com or https://nas/dav");
            match &address_text {
                Some(text) => input.default_value(text.clone()),
                None => input,
            }
        });
        let login = cx.new(|cx| {
            let input = InputState::new(window, cx).placeholder("User name");
            match model.suggested_login() {
                Some(name) => input.default_value(name.to_string()),
                None => input,
            }
        });
        let password = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Password")
                .masked(true)
        });
        let subscriptions = [&address, &login, &password]
            .into_iter()
            .map(|input| {
                cx.subscribe_in(
                    input,
                    window,
                    |this: &mut Drift, _, event: &InputEvent, _, cx| {
                        if matches!(event, InputEvent::Change) {
                            if let Some(dialog) = this.servers.dialog.as_mut() {
                                if dialog.model.error().is_some() {
                                    dialog.model.clear_error();
                                    cx.notify();
                                }
                            }
                        }
                    },
                )
            })
            .collect();
        self.servers.dialog = Some(ServerDialog {
            model,
            address,
            login,
            password,
            task: None,
            _subscriptions: subscriptions,
        });
        match work {
            Some(work) => self.run_server_work(work, window, cx),
            None => self.focus_server_dialog(window, cx),
        }
        cx.notify();
    }

    /// Put the caret in the first field the current step shows, or on the
    /// window when the step has no field, so Enter and Esc still reach it.
    pub(crate) fn focus_server_dialog(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = self.servers.dialog.as_ref() else {
            window.focus(&self.chrome.focus_handle, cx);
            return;
        };
        let target = match dialog.model.step() {
            Step::Address => Some(&dialog.address),
            Step::Password { .. } => {
                if dialog.login.read(cx).value().trim().is_empty() {
                    Some(&dialog.login)
                } else {
                    Some(&dialog.password)
                }
            }
            _ => None,
        };
        match target {
            Some(input) => {
                let handle = input.read(cx).focus_handle(cx);
                window.focus(&handle, cx);
            }
            None => window.focus(&self.chrome.focus_handle, cx),
        }
    }

    pub(crate) fn close_server_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Dropping the dialog drops its task, which stops a running poll.
        self.servers.dialog = None;
        window.focus(&self.chrome.focus_handle, cx);
        cx.notify();
    }

    /// Enter, or the dialog's main button.
    pub(crate) fn server_dialog_submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = self.servers.dialog.as_mut() else {
            return;
        };
        let address = dialog.address.read(cx).value().to_string();
        let login = dialog.login.read(cx).value().to_string();
        let password = dialog.password.read(cx).value().to_string();
        match dialog.model.submit(&address, &login, &password) {
            Some(work) => self.run_server_work(work, window, cx),
            None => self.focus_server_dialog(window, cx),
        }
        cx.notify();
    }

    /// Cancel or Back: step back inside the dialog, or close it.
    pub(crate) fn server_dialog_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = self.servers.dialog.as_mut() else {
            return;
        };
        if dialog.model.back() {
            dialog.task = None;
            self.focus_server_dialog(window, cx);
            cx.notify();
        } else {
            self.close_server_dialog(window, cx);
        }
    }

    pub(crate) fn server_dialog_use_app_password(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(dialog) = self.servers.dialog.as_mut() {
            dialog.model.choose_app_password();
            self.focus_server_dialog(window, cx);
            cx.notify();
        }
    }

    /// Open the waiting sign-in's page in the browser again.
    pub(crate) fn server_dialog_reopen_browser(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = self.servers.dialog.as_mut() else {
            return;
        };
        if let Step::Browser { login_url, .. } = dialog.model.step() {
            if let Err(error) = open_in_browser(login_url) {
                dialog.model.browser_not_opened(&error);
            }
            cx.notify();
        }
    }

    /// Copy the waiting sign-in's link, for a browser Drift could not open.
    pub(crate) fn server_dialog_copy_link(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = self.servers.dialog.as_ref() else {
            return;
        };
        if let Step::Browser { login_url, .. } = dialog.model.step() {
            cx.write_to_clipboard(ClipboardItem::new_string(login_url.clone()));
            self.chrome.status_message = Some("Copied the sign-in link".into());
            cx.notify();
        }
    }

    fn run_server_work(&mut self, work: Work, window: &mut Window, cx: &mut Context<Self>) {
        let manager = self.servers.manager.clone();
        let Some(dialog) = self.servers.dialog.as_mut() else {
            return;
        };
        let generation = dialog.model.generation();
        dialog.task = Some(cx.spawn_in(window, async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move { perform(&manager, work) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.server_work_done(generation, outcome, window, cx);
            });
        }));
        // Fields are read-only while busy; Enter and Esc go to the window.
        window.focus(&self.chrome.focus_handle, cx);
    }

    fn server_work_done(
        &mut self,
        generation: u64,
        outcome: Outcome,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(dialog) = self.servers.dialog.as_mut() else {
            return;
        };
        match outcome {
            Outcome::Probed(result) => dialog.model.probe_done(generation, result),
            Outcome::BrowserStarted(result) => {
                if let Some(flow) =
                    dialog
                        .model
                        .browser_started(generation, self.clock.now(), result)
                {
                    if let Err(error) = open_in_browser(&flow.login_url) {
                        dialog.model.browser_not_opened(&error);
                    }
                    self.poll_browser_sign_in(flow, window, cx);
                }
            }
            Outcome::Saved(result) => {
                if let Some(account) = dialog.model.saved(generation, result) {
                    self.server_signed_in(account, window, cx);
                    return;
                }
            }
        }
        self.focus_server_dialog(window, cx);
        cx.notify();
    }

    /// Ask the server every two seconds whether the user approved Drift.
    fn poll_browser_sign_in(
        &mut self,
        flow: LoginFlow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let manager = self.servers.manager.clone();
        let Some(dialog) = self.servers.dialog.as_mut() else {
            return;
        };
        let generation = dialog.model.generation();
        dialog.task = Some(cx.spawn_in(window, async move |this, cx| loop {
            cx.background_executor().timer(POLL_INTERVAL).await;
            let poll_manager = manager.clone();
            let poll_flow = flow.clone();
            let result = cx
                .background_executor()
                .spawn(async move { poll_manager.poll(&poll_flow) })
                .await;
            let next = this
                .update_in(cx, |this, _, cx| {
                    let now = this.clock.now();
                    let dialog = this.servers.dialog.as_mut()?;
                    let next = dialog.model.poll_done(generation, now, result);
                    if next != PollNext::Again {
                        cx.notify();
                    }
                    Some((next, dialog.model.generation()))
                })
                .ok()
                .flatten();
            match next {
                Some((PollNext::Again, _)) => continue,
                Some((PollNext::Finish(work), saving)) => {
                    let finished = cx
                        .background_executor()
                        .spawn({
                            let manager = manager.clone();
                            async move { perform(&manager, work) }
                        })
                        .await;
                    let _ = this.update_in(cx, |this, window, cx| {
                        this.server_work_done(saving, finished, window, cx);
                    });
                    break;
                }
                Some((PollNext::Stop, _)) | None => break,
            }
        }));
    }

    /// The dialog signed in: show the account, open its files, close.
    fn server_signed_in(
        &mut self,
        account: DavAccount,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let again = self
            .servers
            .dialog
            .as_ref()
            .is_some_and(|dialog| dialog.model.again().is_some());
        self.servers.dialog = None;
        let device = crate::webdav::device_for(&account);
        let worker = &mut self.locations.portable_device_worker;
        worker.add_known_device(device.clone());
        worker.request_fresh_discovery();
        let files = server_files_location(&device);
        let active = self.active;
        let showing: Vec<(PanelId, String)> = self
            .panels
            .iter()
            .filter(|(_, panel)| {
                portable_devices::parse_location_key(&panel.current)
                    .is_some_and(|location| location.device_id == device.id)
            })
            .map(|(id, panel)| (*id, panel.current.clone()))
            .collect();
        // Panels that showed the sign-in error read their folder again.
        for (_, key) in &showing {
            self.locations.portable_device_worker.reload(key);
        }
        if !showing.iter().any(|(id, _)| *id == active) {
            self.panel_navigate(active, &files.key(), cx);
        }
        if !again {
            self.servers.added = Some(device.id.clone());
        }
        self.chrome.status_message = Some(if again {
            format!("Signed in to {} again", account.display_name)
        } else {
            format!("Added {}", account.display_name)
        });
        window.focus(&self.chrome.focus_handle, cx);
        cx.notify();
    }

    /// The server account the active panel shows, if any.
    pub(crate) fn current_server_account(&self) -> Option<DavAccount> {
        let panel = self.panels.get(&self.active)?;
        let location = portable_devices::parse_location_key(&panel.current)?;
        self.servers.manager.account_for_device(&location.device_id)
    }

    /// Ask before signing out of the account behind `device_id`.
    pub(crate) fn ask_remove_server(&mut self, device_id: &str, cx: &mut Context<Self>) {
        self.servers.menu = None;
        let Some(account) = self.servers.manager.account_for_device(device_id) else {
            self.chrome.status_message = Some("That server is already removed".into());
            cx.notify();
            return;
        };
        self.close_overlays();
        self.servers.remove = Some(RemoveConfirm {
            account,
            pending: false,
            task: None,
        });
        cx.notify();
    }

    pub(crate) fn cancel_remove_server(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .servers
            .remove
            .as_ref()
            .is_some_and(|confirm| !confirm.pending)
        {
            self.servers.remove = None;
            window.focus(&self.chrome.focus_handle, cx);
            cx.notify();
        }
    }

    /// Sign out: revoke the app password, forget the password and account.
    pub(crate) fn confirm_remove_server(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let manager = self.servers.manager.clone();
        let Some(confirm) = self.servers.remove.as_mut() else {
            return;
        };
        if confirm.pending {
            return;
        }
        confirm.pending = true;
        let id = confirm.account.id.clone();
        confirm.task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { manager.remove(&id) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.server_removed(result, window, cx);
            });
        }));
        cx.notify();
    }

    fn server_removed(
        &mut self,
        result: Result<Removed, PortableError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = self
            .servers
            .remove
            .take()
            .map(|confirm| confirm.account.display_name)
            .unwrap_or_default();
        self.chrome.status_message = Some(match result {
            Ok(Removed {
                account,
                warning: Some(warning),
            }) => format!("Signed out of {}. {warning}", account.display_name),
            Ok(Removed { account, .. }) => format!("Signed out of {}", account.display_name),
            Err(error) => format!("Could not remove {name}: {error}"),
        });
        self.locations
            .portable_device_worker
            .request_fresh_discovery();
        window.focus(&self.chrome.focus_handle, cx);
        cx.notify();
    }

    /// Open the right-click menu of a server row in the sidebar.
    pub(crate) fn open_server_menu(
        &mut self,
        device_id: String,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_overlays();
        self.servers.menu = Some((device_id, position));
        window.focus(&self.chrome.focus_handle, cx);
        cx.notify();
    }

    /// Run one of the server row menu's items.
    pub(crate) fn server_menu_action(
        &mut self,
        action: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((device_id, _)) = self.servers.menu.take() else {
            return;
        };
        let device = self
            .locations
            .portable_device_worker
            .devices()
            .iter()
            .find(|device| device.id == device_id)
            .cloned();
        match action {
            "open" | "open-tab" => {
                if let Some(device) = device {
                    let key = server_files_location(&device).key();
                    let active = self.active;
                    if action == "open" {
                        self.panel_navigate(active, &key, cx);
                    } else {
                        self.open_location_tab(active, &key, window, cx);
                    }
                }
            }
            "sign-in" => {
                if let Some(account) = self.servers.manager.account_for_device(&device_id) {
                    self.open_add_server(Some(account), window, cx);
                }
            }
            "remove" => self.ask_remove_server(&device_id, cx),
            _ => {}
        }
        window.focus(&self.chrome.focus_handle, cx);
        cx.notify();
    }

    /// The server commands in the command system.
    pub(crate) fn run_server_command(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match id {
            "server.add" => self.open_add_server(None, window, cx),
            "server.sign-in" | "server.remove" => match self.current_server_account() {
                Some(account) if id == "server.sign-in" => {
                    self.open_add_server(Some(account), window, cx)
                }
                Some(account) => self.ask_remove_server(&account.device_id(), cx),
                None => {
                    self.chrome.status_message =
                        Some("Open a server from the sidebar first".into());
                    cx.notify();
                }
            },
            _ => return false,
        }
        true
    }

    /// Keys while a server dialog, confirmation or menu is open. Returns
    /// `None` when none is open; otherwise whether the key was used. Other
    /// keys go to the focused field and never reach Drift's shortcuts.
    pub(crate) fn server_overlay_key(
        &mut self,
        key: &str,
        shift: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<bool> {
        if self.servers.menu.is_some() {
            if key == "escape" {
                self.servers.menu = None;
                window.focus(&self.chrome.focus_handle, cx);
                cx.notify();
                return Some(true);
            }
            return None;
        }
        if self.servers.remove.is_some() {
            match key {
                "escape" => self.cancel_remove_server(window, cx),
                "enter" => self.confirm_remove_server(window, cx),
                _ => {}
            }
            return Some(true);
        }
        let dialog = self.servers.dialog.as_ref()?;
        match key {
            "escape" => self.server_dialog_back(window, cx),
            "enter" => self.server_dialog_submit(window, cx),
            "tab" => {
                if matches!(dialog.model.step(), Step::Password { .. }) {
                    let login = dialog.login.read(cx).focus_handle(cx);
                    let password = dialog.password.read(cx).focus_handle(cx);
                    let next = if login.is_focused(window) != shift {
                        password
                    } else {
                        login
                    };
                    window.focus(&next, cx);
                }
            }
            _ => return Some(false),
        }
        Some(true)
    }
}

/// Open a sign-in page. Errors come back as plain text for the dialog.
fn open_in_browser(url: &str) -> Result<(), String> {
    // Tests drive the sign-in without a browser.
    #[cfg(test)]
    {
        let _ = url;
        Ok(())
    }
    #[cfg(all(windows, not(test)))]
    {
        crate::platform::win32::web_link::open_in_browser(url).map_err(|error| error.to_string())
    }
    #[cfg(all(not(windows), not(test)))]
    {
        let _ = url;
        Err("opening a browser is not supported here".into())
    }
}

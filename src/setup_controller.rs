//! Drift Setup's dialog state: opening it with what is installed now, toggling
//! the choices, applying them in the background, and cancelling. The dialog
//! itself is drawn in `render/setup_ui.rs`.

use super::*;
use crate::setup::{self, SetupChoices, SetupDraft, SetupFailure, SetupSuccess};

impl Drift {
    pub(crate) fn open_setup_dialog(&mut self, cx: &mut Context<Self>) {
        if self.chrome.setup_running {
            self.chrome.status_message = Some("Drift Setup is still applying changes".into());
            cx.notify();
            return;
        }
        let installed = setup::installed(
            self.settings.windows_shell.context_menu,
            self.settings.windows_shell.add_to_path,
        );
        self.chrome.setup = Some(SetupDraft {
            initial: installed,
            choices: installed,
            error: None,
        });
        self.open_overlay(Overlay::Setup);
        cx.notify();
    }

    /// Changes the draft's choices. Ignored while the changes are being applied.
    pub(crate) fn edit_setup_choices(
        &mut self,
        edit: impl FnOnce(&mut SetupChoices),
        cx: &mut Context<Self>,
    ) {
        if self.chrome.setup_running {
            return;
        }
        if let Some(draft) = self.chrome.setup.as_mut() {
            edit(&mut draft.choices);
            draft.error = None;
        }
        cx.notify();
    }

    pub(crate) fn cancel_setup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.chrome.setup_running {
            return;
        }
        self.close_overlay_if(Overlay::Setup);
        window.focus(&self.chrome.focus_handle, cx);
        cx.notify();
    }

    /// Applies the draft's choices on the background executor. The dialog
    /// stays open, with its controls disabled, until the result arrives.
    pub(crate) fn submit_setup(&mut self, cx: &mut Context<Self>) {
        if self.chrome.setup_running {
            return;
        }
        let Some(draft) = self.chrome.setup.as_mut() else {
            return;
        };
        let (initial, choices) = (draft.initial, draft.choices);
        if choices == initial {
            self.chrome.status_message = Some("Nothing to change in Drift Setup".into());
            cx.notify();
            return;
        }
        draft.error = None;
        // `draft` ends here; the state below is set on the app.
        self.chrome.setup_running = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { setup::apply(initial, choices) })
                .await;
            let _ = this.update(cx, |this, cx| this.finish_setup(result, cx));
        })
        .detach();
    }

    fn finish_setup(&mut self, result: Result<SetupSuccess, SetupFailure>, cx: &mut Context<Self>) {
        self.chrome.setup_running = false;
        match result {
            Ok(success) => {
                self.save_registry_choices(success.choices);
                self.close_overlay_if(Overlay::Setup);
                self.chrome.setup = None;
                self.chrome.status_message = Some("Drift Setup applied".into());
            }
            Err(error) => {
                if let Some(settled) = error.settled {
                    self.save_registry_choices(settled);
                }
                if let Some(draft) = self.chrome.setup.as_mut() {
                    draft.error = Some(error.message.clone());
                }
                self.chrome.status_message = Some(format!("Drift Setup failed: {}", error.message));
            }
        }
        cx.notify();
    }

    /// Saves the context-menu and PATH choices, which the settings keep too.
    fn save_registry_choices(&mut self, choices: SetupChoices) {
        self.settings.windows_shell.context_menu = choices.context_menu;
        self.settings.windows_shell.add_to_path = choices.add_to_path;
        self.save_settings();
    }
}

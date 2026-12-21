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
        let installed = setup::installed(&self.settings.windows_shell);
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
                    apply_settled_setup_choices(
                        &mut self.settings.windows_shell,
                        self.chrome.setup.as_mut(),
                        settled,
                    );
                    self.save_settings();
                }
                if let Some(draft) = self.chrome.setup.as_mut() {
                    draft.error = Some(error.message.clone());
                }
                self.chrome.status_message = Some(format!("Drift Setup failed: {}", error.message));
            }
        }
        cx.notify();
    }

    /// Saves the shell-hook choices, which the settings keep too.
    fn save_registry_choices(&mut self, choices: SetupChoices) {
        save_setup_shell_choices(&mut self.settings.windows_shell, choices);
        self.save_settings();
    }
}

fn save_setup_shell_choices(
    windows_shell: &mut config::WindowsShellSettings,
    choices: SetupChoices,
) {
    windows_shell.win_e = choices.win_e;
    windows_shell.open_folders = choices.open_folders;
    windows_shell.context_menu = choices.context_menu;
    windows_shell.add_to_path = choices.add_to_path;
}

/// Keeps the dialog's baseline and the saved settings in step with the hook
/// state a failed Apply left behind.
fn apply_settled_setup_choices(
    windows_shell: &mut config::WindowsShellSettings,
    draft: Option<&mut SetupDraft>,
    settled: SetupChoices,
) {
    save_setup_shell_choices(windows_shell, settled);
    if let Some(draft) = draft {
        draft.initial = settled;
    }
}

#[cfg(test)]
mod tests {
    use super::{apply_settled_setup_choices, config, save_setup_shell_choices};
    use crate::setup::{SetupChoices, SetupDraft};

    #[test]
    fn saving_setup_choices_persists_all_four_shell_hooks() {
        let mut settings = config::WindowsShellSettings::default();
        save_setup_shell_choices(
            &mut settings,
            SetupChoices {
                desktop: true,
                start_menu: true,
                win_e: true,
                open_folders: false,
                context_menu: true,
                add_to_path: true,
            },
        );

        assert!(settings.win_e);
        assert!(!settings.open_folders);
        assert!(settings.context_menu);
        assert!(settings.add_to_path);
    }

    #[test]
    fn settled_failure_updates_both_settings_and_dialog_baseline() {
        let mut settings = config::WindowsShellSettings {
            win_e: true,
            open_folders: true,
            context_menu: true,
            add_to_path: false,
        };
        let settled = SetupChoices {
            desktop: false,
            start_menu: false,
            win_e: true,
            open_folders: false,
            context_menu: true,
            add_to_path: false,
        };
        let mut draft = SetupDraft {
            initial: SetupChoices {
                desktop: true,
                start_menu: true,
                win_e: true,
                open_folders: true,
                context_menu: true,
                add_to_path: false,
            },
            choices: SetupChoices {
                win_e: false,
                open_folders: false,
                ..SetupChoices::default()
            },
            error: None,
        };

        apply_settled_setup_choices(&mut settings, Some(&mut draft), settled);

        assert_eq!(draft.initial, settled);
        assert!(settings.win_e);
        assert!(!settings.open_folders);
        assert!(settings.context_menu);
        assert!(!settings.add_to_path);
    }
}

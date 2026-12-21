use super::*;

impl Drift {
    /// The listing options the settings select. Every folder read is passed these.
    pub(crate) fn listing_options(&self) -> fs::ListingOptions {
        fs::ListingOptions {
            show_hidden: self.settings.show_hidden,
            show_system_files: self.settings.show_system_files,
        }
    }

    pub(super) fn save_settings(&self) {
        config::save_to(&self.config_store.settings_path(), &self.settings);
    }

    pub(super) fn poll_system_theme(&mut self, cx: &mut Context<Self>) -> bool {
        let now = self.clock.now();
        if !clock::theme_check_due(self.next_system_theme_check, now) {
            return false;
        }
        self.next_system_theme_check = now + clock::SYSTEM_THEME_POLL_INTERVAL;
        if self.settings.scheme != "system" {
            return false;
        }

        let current_dark = config::system_prefers_dark();
        if !system_theme_changed("system", self.system_theme_is_dark, current_dark) {
            return false;
        }

        self.system_theme_is_dark = current_dark;
        self.palette = self.settings.palette();
        apply_kit_theme(current_dark, self.palette, cx);
        cx.notify();
        true
    }

    pub(super) fn set_recent_storage(
        &mut self,
        storage: config::RecentStorage,
        cx: &mut Context<Self>,
    ) {
        self.settings.set_recent_storage(storage);
        self.save_settings();
        cx.notify();
    }

    pub(super) fn apply_clear(&mut self, category: &'static str, cx: &mut Context<Self>) {
        clear_saved_state(&mut self.settings, category);
        if category == "folder-views" {
            for id in self.panels.keys().copied().collect::<Vec<_>>() {
                self.apply_folder_preferences(id);
            }
        }
        self.confirm_clear = None;
        self.save_settings();
        cx.notify();
    }

    /// The settings-derived width. `render()` samples this into
    /// `sidebar_display_width`, which is what the rest of the frame uses.
    pub(super) fn sidebar_target_width(&self) -> f32 {
        if !self.settings.quick_access_visible {
            0.0
        } else if self.sidebar_state.collapsed {
            SIDEBAR_COLLAPSED_WIDTH
        } else {
            self.sidebar_expanded_width()
        }
    }

    /// Width painted this frame. Geometry and hit-testing use this value too,
    /// so the sidebar and workspace stay consistent while it slides.
    pub(super) fn sidebar_width(&self) -> f32 {
        self.sidebar_state.display_width
    }

    /// Apply scheme, inputs theme and hidden flag after a settings change.
    pub(super) fn apply_settings(&mut self, cx: &mut Context<Self>) {
        self.system_theme_is_dark = config::system_prefers_dark();
        self.palette = self.settings.palette();
        apply_kit_theme(self.settings.is_dark(), self.palette, cx);
        apply_motion_setting(cx, self.settings.animations_enabled);
        self.backend
            .set_calculate_network_folder_sizes(self.settings.calculate_network_folder_sizes);
        self.backend.set_calculate_local_folder_sizes(
            self.settings.calculate_ssd_folder_sizes,
            self.settings.calculate_hdd_folder_sizes,
        );
        self.refresh_panel_data();
        self.save_settings();
        cx.notify();
    }

    pub(super) fn set_windows_hook(
        &mut self,
        hook: shell_integration::Hook,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        match apply_windows_hook_change(
            &mut self.settings.windows_shell,
            hook,
            enabled,
            shell_integration::set_hook,
        ) {
            Ok(()) => {
                self.save_settings();
                self.chrome.status_message = Some(if enabled {
                    "Windows shell integration enabled".into()
                } else {
                    "Windows shell integration removed".into()
                });
            }
            Err(error) => self.chrome.status_message = Some(error.to_string()),
        }
        cx.notify();
    }
}

/// Applies one hook change, keeping the saved setting in step only when the
/// registry change succeeded. Turning a hook off restores what Drift changed.
pub(super) fn apply_windows_hook_change(
    windows_shell: &mut config::WindowsShellSettings,
    hook: shell_integration::Hook,
    enabled: bool,
    set_hook: impl FnOnce(shell_integration::Hook, bool) -> Result<(), shell_integration::ShellError>,
) -> Result<(), shell_integration::ShellError> {
    set_hook(hook, enabled)?;
    match hook {
        shell_integration::Hook::WinE => windows_shell.win_e = enabled,
        shell_integration::Hook::OpenFolders => windows_shell.open_folders = enabled,
        shell_integration::Hook::ContextMenu => windows_shell.context_menu = enabled,
        shell_integration::Hook::AddToPath => windows_shell.add_to_path = enabled,
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{apply_windows_hook_change, config, shell_integration};

    #[test]
    fn turning_off_explorer_hooks_disables_each_hook_and_clears_settings() {
        let mut settings = config::WindowsShellSettings {
            win_e: true,
            open_folders: true,
            context_menu: true,
            add_to_path: true,
        };
        let hooks = [
            shell_integration::Hook::WinE,
            shell_integration::Hook::OpenFolders,
            shell_integration::Hook::ContextMenu,
            shell_integration::Hook::AddToPath,
        ];
        let mut calls = Vec::new();

        for hook in hooks {
            apply_windows_hook_change(&mut settings, hook, false, |hook, enabled| {
                calls.push((hook, enabled));
                Ok(())
            })
            .unwrap();
        }

        assert_eq!(
            calls,
            [
                (shell_integration::Hook::WinE, false),
                (shell_integration::Hook::OpenFolders, false),
                (shell_integration::Hook::ContextMenu, false),
                (shell_integration::Hook::AddToPath, false),
            ]
        );
        assert!(!settings.win_e);
        assert!(!settings.open_folders);
        assert!(!settings.context_menu);
        assert!(!settings.add_to_path);
    }

    #[test]
    fn failed_hook_change_keeps_the_saved_setting() {
        let mut settings = config::WindowsShellSettings {
            open_folders: true,
            ..config::WindowsShellSettings::default()
        };

        let result = apply_windows_hook_change(
            &mut settings,
            shell_integration::Hook::OpenFolders,
            false,
            |_, _| Err(shell_integration::ShellError::failed("boom")),
        );

        assert!(result.is_err());
        assert!(settings.open_folders);
    }
}

//! Drift Setup: the per-user Desktop and Start menu shortcuts and the Windows
//! shell hooks (Win+E/File Explorer, opening folders, folder context menus and
//! PATH). The dialog in `render/setup_ui.rs` collects the choices. `apply`
//! changes only what differs from what is installed now, and rolls back the
//! shortcuts and shell hooks it already changed when a later step fails.

use std::path::PathBuf;

#[cfg(windows)]
use crate::{fs, shell_integration};

/// The items Drift Setup can add for the current user.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) struct SetupChoices {
    pub(crate) desktop: bool,
    pub(crate) start_menu: bool,
    pub(crate) win_e: bool,
    pub(crate) open_folders: bool,
    pub(crate) context_menu: bool,
    pub(crate) add_to_path: bool,
}

/// The items a change must touch. `None` leaves an item as it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) struct SetupPlan {
    pub(crate) desktop: Option<bool>,
    pub(crate) start_menu: Option<bool>,
    pub(crate) win_e: Option<bool>,
    pub(crate) open_folders: Option<bool>,
    pub(crate) context_menu: Option<bool>,
    pub(crate) add_to_path: Option<bool>,
}

impl SetupChoices {
    /// The items whose state differs between `initial` (installed now) and
    /// `self` (what the user chose).
    pub(crate) fn plan_from(self, initial: SetupChoices) -> SetupPlan {
        let changed = |chosen: bool, now: bool| (chosen != now).then_some(chosen);
        SetupPlan {
            desktop: changed(self.desktop, initial.desktop),
            start_menu: changed(self.start_menu, initial.start_menu),
            win_e: changed(self.win_e, initial.win_e),
            open_folders: changed(self.open_folders, initial.open_folders),
            context_menu: changed(self.context_menu, initial.context_menu),
            add_to_path: changed(self.add_to_path, initial.add_to_path),
        }
    }
}

/// The dialog's state while it is open. `initial` is what was installed when
/// it opened, so Apply can tell what to change.
#[derive(Clone, Debug)]
pub(crate) struct SetupDraft {
    pub(crate) initial: SetupChoices,
    pub(crate) choices: SetupChoices,
    /// The failure from the last Apply, shown in the dialog until the next edit.
    pub(crate) error: Option<String>,
}

pub(crate) struct SetupSuccess {
    pub(crate) choices: SetupChoices,
}

pub(crate) struct SetupFailure {
    pub(crate) message: String,
    /// The registry-backed choices (`win_e`, `open_folders`, `context_menu`
    /// and `add_to_path`) the machine ended in, when a registry step ran before
    /// the failure. The saved settings must follow them.
    pub(crate) settled: Option<SetupChoices>,
}

/// The shortcut Drift Setup owns in `place`, such as "Desktop". `None` off Windows.
pub(crate) fn shortcut_path(place: &str) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        fs::resolve_place(place).map(|directory| directory.join("Drift.lnk"))
    }
    #[cfg(not(windows))]
    {
        let _ = place;
        None
    }
}

/// What is installed now. The registry-backed items come from the saved settings.
pub(crate) fn installed(windows_shell: &crate::config::WindowsShellSettings) -> SetupChoices {
    SetupChoices {
        desktop: shortcut_path("Desktop").is_some_and(|path| path.exists()),
        start_menu: shortcut_path("Start Menu").is_some_and(|path| path.exists()),
        win_e: windows_shell.win_e,
        open_folders: windows_shell.open_folders,
        context_menu: windows_shell.context_menu,
        add_to_path: windows_shell.add_to_path,
    }
}

/// Makes the machine match `choices`, touching only the items that differ
/// from `initial`. Blocking work, so it runs off the UI thread.
pub(crate) fn apply(
    initial: SetupChoices,
    choices: SetupChoices,
) -> Result<SetupSuccess, SetupFailure> {
    #[cfg(windows)]
    {
        let plan = choices.plan_from(initial);
        let exe = std::env::current_exe().map_err(|error| SetupFailure {
            message: error.to_string(),
            settled: None,
        })?;
        let mut changes = Vec::new();
        for (place, enabled) in [("Desktop", plan.desktop), ("Start Menu", plan.start_menu)] {
            let Some(enabled) = enabled else {
                continue;
            };
            let Some(directory) = fs::resolve_place(place) else {
                let rollback = rollback_setup_shortcuts(changes);
                return Err(SetupFailure {
                    message: format!(
                        "Could not resolve the {place} folder; shortcut rollback: {}",
                        rollback_status(rollback)
                    ),
                    settled: None,
                });
            };
            match fs::set_setup_shortcut(&exe, &directory, enabled) {
                Ok(change) => changes.push(change),
                Err(error) => {
                    let rollback = rollback_setup_shortcuts(changes);
                    return Err(SetupFailure {
                        message: format!(
                            "{place} shortcut failed: {error}; shortcut rollback: {}",
                            rollback_status(rollback)
                        ),
                        settled: None,
                    });
                }
            }
        }
        // The registry steps run after the shortcuts. When one fails, the
        // registry steps already made are undone and so are the shortcuts.
        if let Err(failure) = apply_shell_hooks(plan, initial, shell_integration::set_hook) {
            let rollback = rollback_setup_shortcuts(changes);
            return Err(SetupFailure {
                message: format!(
                    "{}; shortcut rollback: {}",
                    failure.message,
                    rollback_status(rollback)
                ),
                settled: Some(failure.settled),
            });
        }
        Ok(SetupSuccess { choices })
    }
    #[cfg(not(windows))]
    {
        let _ = (initial, choices);
        Err(SetupFailure {
            message: "Drift Setup is available on Windows only".into(),
            settled: None,
        })
    }
}

#[cfg(windows)]
#[derive(Debug)]
struct SetupHookFailure {
    message: String,
    settled: SetupChoices,
}

#[cfg(windows)]
fn hook_choice(choices: &SetupChoices, hook: shell_integration::Hook) -> bool {
    match hook {
        shell_integration::Hook::WinE => choices.win_e,
        shell_integration::Hook::OpenFolders => choices.open_folders,
        shell_integration::Hook::ContextMenu => choices.context_menu,
        shell_integration::Hook::AddToPath => choices.add_to_path,
    }
}

#[cfg(windows)]
fn set_hook_choice(choices: &mut SetupChoices, hook: shell_integration::Hook, enabled: bool) {
    match hook {
        shell_integration::Hook::WinE => choices.win_e = enabled,
        shell_integration::Hook::OpenFolders => choices.open_folders = enabled,
        shell_integration::Hook::ContextMenu => choices.context_menu = enabled,
        shell_integration::Hook::AddToPath => choices.add_to_path = enabled,
    }
}

#[cfg(windows)]
fn hook_name(hook: shell_integration::Hook) -> &'static str {
    match hook {
        shell_integration::Hook::WinE => "Win+E",
        shell_integration::Hook::OpenFolders => "open folders",
        shell_integration::Hook::ContextMenu => "context menu",
        shell_integration::Hook::AddToPath => "PATH",
    }
}

/// Applies the changed shell hooks in order. If a step fails, the hooks
/// already applied are restored to what `initial` says they were.
#[cfg(windows)]
fn apply_shell_hooks(
    plan: SetupPlan,
    initial: SetupChoices,
    mut set_hook: impl FnMut(shell_integration::Hook, bool) -> Result<(), shell_integration::ShellError>,
) -> Result<(), SetupHookFailure> {
    let steps = [
        (
            shell_integration::Hook::WinE,
            plan.win_e,
            "Win+E integration failed",
        ),
        (
            shell_integration::Hook::OpenFolders,
            plan.open_folders,
            "Open-folders integration failed",
        ),
        (
            shell_integration::Hook::ContextMenu,
            plan.context_menu,
            "Context-menu integration failed",
        ),
        (
            shell_integration::Hook::AddToPath,
            plan.add_to_path,
            "PATH update failed",
        ),
    ];
    let mut applied: Vec<(shell_integration::Hook, bool)> = Vec::new();
    for (hook, change, failure_label) in steps {
        let Some(enabled) = change else {
            continue;
        };
        if let Err(error) = set_hook(hook, enabled) {
            let mut settled = initial;
            let mut failed = Vec::new();
            // A multi-value hook can fail partway through its writes, so try
            // to restore the failing hook as well as the ones before it.
            applied.push((hook, hook_choice(&initial, hook)));
            for (applied_hook, applied_initial) in applied.into_iter().rev() {
                if set_hook(applied_hook, applied_initial).is_ok() {
                    set_hook_choice(&mut settled, applied_hook, applied_initial);
                } else {
                    failed.push(hook_name(applied_hook));
                    set_hook_choice(&mut settled, applied_hook, !applied_initial);
                }
            }
            let rollback = if failed.is_empty() {
                "completed".to_string()
            } else {
                format!("failed for {}", failed.join(", "))
            };
            return Err(SetupHookFailure {
                message: format!(
                    "{failure_label}: {error}; shell integration rollback: {rollback}"
                ),
                settled,
            });
        }
        applied.push((hook, hook_choice(&initial, hook)));
    }
    Ok(())
}

#[cfg(windows)]
fn rollback_status(result: Result<(), crate::fs::FsError>) -> String {
    result.map_or_else(
        |error| format!("failed ({error})"),
        |()| "completed".to_string(),
    )
}

#[cfg(windows)]
fn rollback_setup_shortcuts(
    mut changes: Vec<fs::SetupShortcutChange>,
) -> Result<(), crate::fs::FsError> {
    let mut failures = Vec::new();
    while let Some(change) = changes.pop() {
        if let Err(error) = fs::rollback_setup_shortcut(change) {
            failures.push(error);
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("; ")
            .into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choices(desktop: bool, start_menu: bool, context_menu: bool) -> SetupChoices {
        SetupChoices {
            desktop,
            start_menu,
            win_e: false,
            open_folders: false,
            context_menu,
            add_to_path: false,
        }
    }

    #[test]
    fn plan_touches_only_the_items_that_differ() {
        let installed = choices(true, false, false);

        assert_eq!(installed.plan_from(installed), SetupPlan::default());
        assert_eq!(
            choices(true, true, false).plan_from(installed),
            SetupPlan {
                start_menu: Some(true),
                ..SetupPlan::default()
            }
        );
        assert_eq!(
            choices(false, false, true).plan_from(installed),
            SetupPlan {
                desktop: Some(false),
                context_menu: Some(true),
                ..SetupPlan::default()
            }
        );
    }

    #[test]
    fn plan_includes_the_path_choice() {
        let installed = SetupChoices::default();
        let wanted = SetupChoices {
            add_to_path: true,
            ..installed
        };

        assert_eq!(
            wanted.plan_from(installed),
            SetupPlan {
                add_to_path: Some(true),
                ..SetupPlan::default()
            }
        );
        assert_eq!(
            installed.plan_from(wanted),
            SetupPlan {
                add_to_path: Some(false),
                ..SetupPlan::default()
            }
        );
    }

    #[cfg(windows)]
    #[test]
    fn setup_lists_and_disables_every_explorer_open_hook() {
        let initial = SetupChoices {
            desktop: false,
            start_menu: false,
            win_e: true,
            open_folders: true,
            context_menu: true,
            add_to_path: false,
        };
        let wanted = SetupChoices::default();
        let plan = wanted.plan_from(initial);
        let mut calls = Vec::new();

        apply_shell_hooks(plan, initial, |hook, enabled| {
            calls.push((hook, enabled));
            Ok(())
        })
        .unwrap();

        assert_eq!(
            calls,
            [
                (shell_integration::Hook::WinE, false),
                (shell_integration::Hook::OpenFolders, false),
                (shell_integration::Hook::ContextMenu, false),
            ]
        );
    }

    #[cfg(windows)]
    #[test]
    fn failed_shell_step_restores_the_explorer_hooks_already_changed() {
        let initial = SetupChoices {
            desktop: false,
            start_menu: false,
            win_e: true,
            open_folders: true,
            context_menu: true,
            add_to_path: false,
        };
        let wanted = SetupChoices {
            add_to_path: true,
            ..SetupChoices::default()
        };
        let plan = wanted.plan_from(initial);
        let mut calls = Vec::new();

        let failure = apply_shell_hooks(plan, initial, |hook, enabled| {
            calls.push((hook, enabled));
            if hook == shell_integration::Hook::AddToPath && enabled {
                Err(shell_integration::ShellError::failed("boom"))
            } else {
                Ok(())
            }
        })
        .unwrap_err();

        assert_eq!(
            calls,
            [
                (shell_integration::Hook::WinE, false),
                (shell_integration::Hook::OpenFolders, false),
                (shell_integration::Hook::ContextMenu, false),
                (shell_integration::Hook::AddToPath, true),
                (shell_integration::Hook::AddToPath, false),
                (shell_integration::Hook::ContextMenu, true),
                (shell_integration::Hook::OpenFolders, true),
                (shell_integration::Hook::WinE, true),
            ]
        );
        assert_eq!(failure.settled, initial);
        assert!(failure.message.contains("PATH update failed"));
        assert!(failure.message.contains("rollback: completed"));
    }

    #[cfg(windows)]
    #[test]
    fn failed_hook_attempts_to_restore_itself_and_reports_partial_rollback() {
        let initial = SetupChoices {
            desktop: false,
            start_menu: false,
            win_e: true,
            open_folders: true,
            context_menu: true,
            add_to_path: false,
        };
        let wanted = SetupChoices {
            win_e: false,
            open_folders: false,
            context_menu: false,
            ..SetupChoices::default()
        };
        let plan = wanted.plan_from(initial);
        let mut calls = Vec::new();

        let failure = apply_shell_hooks(plan, initial, |hook, enabled| {
            calls.push((hook, enabled));
            if hook == shell_integration::Hook::OpenFolders {
                Err(shell_integration::ShellError::failed("boom"))
            } else {
                Ok(())
            }
        })
        .unwrap_err();

        assert_eq!(
            calls,
            [
                (shell_integration::Hook::WinE, false),
                (shell_integration::Hook::OpenFolders, false),
                (shell_integration::Hook::OpenFolders, true),
                (shell_integration::Hook::WinE, true),
            ]
        );
        assert_eq!(
            failure.settled,
            SetupChoices {
                win_e: true,
                open_folders: false,
                context_menu: true,
                ..initial
            }
        );
        assert!(failure.message.contains("Open-folders integration failed"));
        assert!(failure
            .message
            .contains("rollback: failed for open folders"));
    }
}

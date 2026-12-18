//! Drift Setup: the per-user Desktop and Start menu shortcuts and the folder
//! context-menu entry. The dialog in `render/setup_ui.rs` collects the
//! choices. `apply` changes only what differs from what is installed now, and
//! rolls back the shortcuts it already changed when a later step fails.

use std::path::PathBuf;

#[cfg(windows)]
use crate::{fs, shell_integration};

/// The four things Drift Setup can add for the current user.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) struct SetupChoices {
    pub(crate) desktop: bool,
    pub(crate) start_menu: bool,
    pub(crate) context_menu: bool,
    pub(crate) add_to_path: bool,
}

/// The items a change must touch. `None` leaves an item as it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) struct SetupPlan {
    pub(crate) desktop: Option<bool>,
    pub(crate) start_menu: Option<bool>,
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
    /// The registry-backed choices (`context_menu` and `add_to_path`) the
    /// machine ended in, when a registry step ran before the failure. The
    /// saved settings must follow them.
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
pub(crate) fn installed(context_menu: bool, add_to_path: bool) -> SetupChoices {
    SetupChoices {
        desktop: shortcut_path("Desktop").is_some_and(|path| path.exists()),
        start_menu: shortcut_path("Start Menu").is_some_and(|path| path.exists()),
        context_menu,
        add_to_path,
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
        if let Some(enabled) = plan.context_menu {
            if let Err(error) =
                shell_integration::set_hook(shell_integration::Hook::ContextMenu, enabled)
            {
                let rollback = rollback_setup_shortcuts(changes);
                return Err(SetupFailure {
                    message: format!(
                        "Context-menu integration failed: {error}; shortcut rollback: {}",
                        rollback_status(rollback)
                    ),
                    settled: None,
                });
            }
        }
        if let Some(enabled) = plan.add_to_path {
            if let Err(error) =
                shell_integration::set_hook(shell_integration::Hook::AddToPath, enabled)
            {
                let context_restored = plan.context_menu.is_none()
                    || shell_integration::set_hook(
                        shell_integration::Hook::ContextMenu,
                        initial.context_menu,
                    )
                    .is_ok();
                let context_menu = if context_restored {
                    initial.context_menu
                } else {
                    choices.context_menu
                };
                let rollback = rollback_setup_shortcuts(changes);
                return Err(SetupFailure {
                    message: format!(
                        "PATH update failed: {error}; context-menu rollback: {}; shortcut rollback: {}",
                        if context_restored { "completed" } else { "failed" },
                        rollback_status(rollback)
                    ),
                    settled: Some(SetupChoices {
                        context_menu,
                        ..initial
                    }),
                });
            }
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
}

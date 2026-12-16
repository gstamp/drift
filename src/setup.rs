//! Drift Setup: installs or removes Drift's per-user shortcuts and its
//! context-menu entry. Questions go through the `SetupPrompt` seam, so the
//! choice flow can be tested without message boxes. `WindowsPrompt` is the
//! adapter that shows the real dialogs.

use crate::confirm_destructive_action;
#[cfg(windows)]
use crate::{fs, shell_integration};
#[cfg(windows)]
use std::path::Path;

/// A user's answer to a Yes/No/Cancel question.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Answer {
    Yes,
    No,
    Cancel,
}

/// The questions Drift Setup asks before it changes anything.
pub(crate) trait SetupPrompt {
    /// A Yes/No/Cancel question.
    fn ask(&mut self, title: &str, detail: &str) -> Answer;
    /// Asks the user to confirm the summary of the planned change.
    fn confirm(&mut self, title: &str, detail: &str) -> bool;
}

/// The Windows adapter: real message boxes owned by no window.
pub(crate) struct WindowsPrompt;

impl SetupPrompt for WindowsPrompt {
    fn ask(&mut self, title: &str, detail: &str) -> Answer {
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStrExt;
            use windows_sys::Win32::UI::WindowsAndMessaging::{
                MessageBoxW, IDNO, IDYES, MB_ICONQUESTION, MB_YESNOCANCEL,
            };
            let title = std::ffi::OsStr::new(title)
                .encode_wide()
                .chain(Some(0))
                .collect::<Vec<_>>();
            let detail = std::ffi::OsStr::new(detail)
                .encode_wide()
                .chain(Some(0))
                .collect::<Vec<_>>();
            // SAFETY: detail and title are NUL-terminated UTF-16 buffers that live until MessageBoxW returns. A null owner window is allowed by the API.
            let answer = unsafe {
                MessageBoxW(
                    std::ptr::null_mut(),
                    detail.as_ptr(),
                    title.as_ptr(),
                    MB_YESNOCANCEL | MB_ICONQUESTION,
                )
            };
            match answer {
                IDYES => Answer::Yes,
                IDNO => Answer::No,
                _ => Answer::Cancel,
            }
        }
        #[cfg(not(windows))]
        {
            let _ = (title, detail);
            Answer::Cancel
        }
    }

    fn confirm(&mut self, title: &str, detail: &str) -> bool {
        confirm_destructive_action(title, detail, 0)
    }
}

/// Install or remove only Drift's per-user shortcuts and context menu entry.
pub(crate) struct SetupSuccess {
    pub(crate) installed: bool,
    pub(crate) context_menu_enabled: bool,
}

pub(crate) struct SetupFailure {
    pub(crate) message: String,
    pub(crate) context_menu_enabled: Option<bool>,
}

/// A Yes/No answer; Cancel ends setup without changes.
fn yes_no(answer: Answer) -> Option<bool> {
    match answer {
        Answer::Yes => Some(true),
        Answer::No => Some(false),
        Answer::Cancel => None,
    }
}

pub(crate) fn run(
    previous_context_menu: bool,
    prompt: &mut dyn SetupPrompt,
) -> Result<Option<SetupSuccess>, SetupFailure> {
    #[cfg(windows)]
    {
        let install = match prompt.ask("Drift Setup", "Choose Yes to install per-user shortcuts and integrations, No to remove Drift-owned setup items, or Cancel to leave everything unchanged.") {
            Answer::Yes => true,
            Answer::No => false,
            Answer::Cancel => return Ok(None),
        };
        let (desktop, start, context) = if install {
            let Some(desktop) =
                yes_no(prompt.ask("Drift Setup", "Add a Drift shortcut to your Desktop?"))
            else {
                return Ok(None);
            };
            let Some(start) =
                yes_no(prompt.ask("Drift Setup", "Add a Drift shortcut to your Start menu?"))
            else {
                return Ok(None);
            };
            let Some(context) =
                yes_no(prompt.ask("Drift Setup", "Add Open in Drift to folder context menus?"))
            else {
                return Ok(None);
            };
            (desktop, start, context)
        } else {
            (false, false, false)
        };
        let summary = if install {
            format!("Install per-user setup with Desktop shortcut: {desktop}; Start menu shortcut: {start}; context menu: {context}?")
        } else {
            "Remove Drift shortcuts from this user's Desktop and Start menu and remove Drift's context-menu entry?".to_string()
        };
        if !prompt.confirm("Review Drift Setup", &summary) {
            return Ok(None);
        }
        let exe = std::env::current_exe().map_err(|error| SetupFailure {
            message: error.to_string(),
            context_menu_enabled: None,
        })?;
        if install {
            let mut changes = Vec::new();
            let mut completed = Vec::new();
            for (enabled, place) in [(desktop, "Desktop"), (start, "Start Menu")] {
                let Some(directory) = fs::resolve_place(place) else {
                    let rollback = rollback_setup_shortcuts(changes);
                    return Err(SetupFailure {
                        message: format!(
                            "Could not resolve the {place} folder; shortcut rollback: {}",
                            rollback.map_or_else(
                                |error| format!("failed ({error})"),
                                |_| "completed".to_string(),
                            )
                        ),
                        context_menu_enabled: None,
                    });
                };
                match fs::set_setup_shortcut(&exe, &directory, enabled) {
                    Ok(change) => {
                        changes.push(change);
                        completed.push(format!(
                            "{place} shortcut {}",
                            if enabled { "installed" } else { "removed" }
                        ));
                    }
                    Err(error) => {
                        let rollback = rollback_setup_shortcuts(changes);
                        return Err(SetupFailure {
                            message: format!(
                                "{place} shortcut operation failed: {error}; rollback: {}",
                                rollback.map_or_else(
                                    |rollback| format!("failed ({rollback})"),
                                    |_| "completed".to_string(),
                                )
                            ),
                            context_menu_enabled: None,
                        });
                    }
                }
            }
            if let Err(error) =
                shell_integration::set_hook(shell_integration::Hook::ContextMenu, context)
            {
                let rollback = shell_integration::set_hook(
                    shell_integration::Hook::ContextMenu,
                    previous_context_menu,
                );
                let shortcut_rollback = rollback_setup_shortcuts(changes);
                return Err(SetupFailure {
                    message: format!(
                        "Context-menu integration failed: {error}; already applied: {}; registry rollback: {}; shortcut rollback: {}",
                        if completed.is_empty() {
                            "none".to_string()
                        } else {
                            completed.join(", ")
                        },
                        rollback.as_ref().map_or_else(
                            |rollback_error| format!("failed ({rollback_error}); registration may be partial"),
                            |_| "restored previous state".to_string()
                        ),
                        shortcut_rollback.map_or_else(
                            |rollback| format!("failed ({rollback})"),
                            |_| "completed".to_string(),
                        )
                    ),
                    context_menu_enabled: rollback.ok().map(|()| previous_context_menu),
                });
            }
            Ok(Some(SetupSuccess {
                installed: true,
                context_menu_enabled: context,
            }))
        } else {
            let (shortcut_status, changes) =
                remove_drift_setup_shortcuts(&exe).map_err(|error| SetupFailure {
                    message: format!("Shortcut removal was incomplete: {error}"),
                    context_menu_enabled: None,
                })?;
            if let Err(context) =
                shell_integration::set_hook(shell_integration::Hook::ContextMenu, false)
            {
                let rollback = rollback_setup_shortcuts(changes);
                return Err(SetupFailure {
                    message: format!(
                        "Shortcut removal status: {shortcut_status}; context-menu removal failed: {context}; shortcut rollback: {}",
                        rollback.map_or_else(
                            |error| format!("failed ({error})"),
                            |_| "completed".to_string(),
                        )
                    ),
                    context_menu_enabled: Some(previous_context_menu),
                });
            }
            Ok(Some(SetupSuccess {
                installed: false,
                context_menu_enabled: false,
            }))
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (previous_context_menu, prompt);
        Err(SetupFailure {
            message: "Drift Setup is available on Windows only".into(),
            context_menu_enabled: None,
        })
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    /// Answers from a script and records every question it was asked.
    struct Scripted {
        answers: VecDeque<Answer>,
        review: bool,
        asked: Vec<String>,
        reviews: usize,
    }

    impl Scripted {
        fn new(answers: &[Answer], review: bool) -> Self {
            Self {
                answers: answers.iter().copied().collect(),
                review,
                asked: Vec::new(),
                reviews: 0,
            }
        }
    }

    impl SetupPrompt for Scripted {
        fn ask(&mut self, _title: &str, detail: &str) -> Answer {
            self.asked.push(detail.to_string());
            self.answers.pop_front().expect("unscripted question")
        }

        fn confirm(&mut self, _title: &str, _detail: &str) -> bool {
            self.reviews += 1;
            self.review
        }
    }

    #[test]
    fn cancelling_or_declining_at_any_stage_changes_nothing() {
        use Answer::{Cancel, No, Yes};
        // (removing, answers, review answer, questions asked, reviews shown)
        for (removing, answers, review, asked, reviews) in [
            (false, vec![Cancel], true, 1, 0),
            (false, vec![Yes, Cancel], true, 2, 0),
            (false, vec![Yes, Yes, No, Yes], false, 4, 1),
            (true, vec![No], false, 1, 1),
        ] {
            let mut prompt = Scripted::new(&answers, review);
            assert!(matches!(run(removing, &mut prompt), Ok(None)));
            assert_eq!(prompt.asked.len(), asked, "{answers:?}");
            assert_eq!(prompt.reviews, reviews, "{answers:?}");
        }
    }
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

#[cfg(windows)]
fn remove_drift_setup_shortcuts(
    exe: &Path,
) -> Result<(String, Vec<fs::SetupShortcutChange>), crate::fs::FsError> {
    let locations = [
        ("Desktop", fs::resolve_place("Desktop")),
        ("Start Menu", fs::resolve_place("Start Menu")),
    ];
    let mut changes = Vec::new();
    let mut completed = Vec::new();
    for (label, directory) in locations {
        let Some(directory) = directory else {
            let rollback = rollback_setup_shortcuts(changes);
            return Err(format!(
                "Could not resolve the {label} folder; rollback: {}",
                rollback.map_or_else(
                    |error| format!("failed ({error})"),
                    |_| "completed".to_string(),
                )
            )
            .into());
        };
        match fs::set_setup_shortcut(exe, &directory, false) {
            Ok(change) => {
                changes.push(change);
                completed.push(format!("{label}: checked"));
            }
            Err(error) => {
                let rollback = rollback_setup_shortcuts(changes);
                return Err(format!(
                    "{label}: {error}; rollback: {}",
                    rollback.map_or_else(
                        |rollback| format!("failed ({rollback})"),
                        |_| "completed".to_string(),
                    )
                )
                .into());
            }
        }
    }
    Ok((completed.join(", "), changes))
}

//! The in-app confirmation before work that cannot be undone: permanently
//! deleting files or device items, and emptying the Recycle Bin. It shows
//! what the listing already knows (item counts and size), so the delete job
//! can also skip counting.

use super::*;
use crate::portable_transfer::PortableSource;

/// What runs when the user confirms.
pub(crate) enum ConfirmAction {
    PermanentDelete {
        paths: Vec<PathBuf>,
        /// Every item the paths hold, counting each path, when exact.
        known_items: Option<u64>,
    },
    PortableDelete(Vec<PortableSource>),
    EmptyRecycleBin,
}

/// One large figure on the dialog, such as "542.8K" over "files".
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Figure {
    pub(crate) value: String,
    pub(crate) label: &'static str,
}

/// The words on the dialog. They stay after it closes so it can fade out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ConfirmView {
    pub(crate) title: String,
    pub(crate) figures: Vec<Figure>,
    /// Where the items are, such as "in C:\src\drift".
    pub(crate) location: Option<String>,
    pub(crate) warning: String,
    pub(crate) confirm_label: &'static str,
}

pub(crate) struct DeleteConfirm {
    pub(crate) view: ConfirmView,
    /// Taken when the dialog is answered or dismissed.
    action: Option<ConfirmAction>,
}

/// What one selected row tells the dialog.
pub(crate) struct Selected<'a> {
    pub(crate) name: &'a str,
    pub(crate) is_folder: bool,
    pub(crate) size: Option<u64>,
    pub(crate) modified: &'a str,
    /// Exact recursive totals for a folder: (folders, files, bytes).
    pub(crate) totals: Option<(u64, u64, u64)>,
}

fn figure(value: String, label: &'static str) -> Figure {
    Figure { value, label }
}

/// The dialog for permanently deleting `selected`, and how many items that
/// is in all when every count is exact.
pub(crate) fn permanent_delete_view(
    selected: &[Selected<'_>],
    location: Option<String>,
    in_recycle_bin: bool,
) -> (ConfirmView, Option<u64>) {
    let title = match selected {
        [single] => format!("Permanently delete \"{}\"?", single.name),
        _ => format!("Permanently delete {} items?", selected.len()),
    };
    let exact = selected
        .iter()
        .all(|item| !item.is_folder || item.totals.is_some());
    let (mut folders, mut files, mut bytes) = (0u64, 0u64, 0u64);
    for item in selected {
        match (item.is_folder, item.totals) {
            (true, Some((inner_folders, inner_files, size))) => {
                folders += 1 + inner_folders;
                files += inner_files;
                bytes += size;
            }
            (true, None) => folders += 1,
            (false, _) => {
                files += 1;
                bytes += item.size.unwrap_or(0);
            }
        }
    }
    let figures = match selected {
        [single] if !single.is_folder => {
            let mut figures = Vec::new();
            if let Some(size) = single.size {
                figures.push(figure(fs::format_size(size).0, "size"));
            }
            if !single.modified.is_empty() && single.modified != "--" {
                figures.push(figure(single.modified.to_string(), "modified"));
            }
            figures
        }
        _ if exact => vec![
            figure(fs::format_count(folders), "folders"),
            figure(fs::format_count(files), "files"),
            figure(fs::format_size(bytes).0, "in total"),
        ],
        // Folder sizes still being counted: say only what was selected.
        _ => vec![
            figure(fs::format_count(folders), "folders selected"),
            figure(fs::format_count(files), "files selected"),
        ],
    };
    let warning = if in_recycle_bin {
        "This can't be undone."
    } else if selected.len() == 1 {
        "It won't go to the Recycle Bin, and this can't be undone."
    } else {
        "They won't go to the Recycle Bin, and this can't be undone."
    };
    let view = ConfirmView {
        title,
        figures,
        location,
        warning: warning.to_string(),
        confirm_label: "Delete permanently",
    };
    (view, exact.then_some(folders + files))
}

impl Drift {
    fn open_delete_confirm(
        &mut self,
        view: ConfirmView,
        action: ConfirmAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_overlays();
        self.operations_hub.confirm = Some(DeleteConfirm {
            view,
            action: Some(action),
        });
        self.open_overlay(Overlay::DeleteConfirm);
        window.focus(&self.chrome.focus_handle, cx);
        cx.notify();
    }

    /// Ask before permanently deleting the active panel's selection.
    pub(super) fn ask_permanent_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let active = self.active;
        let paths: Vec<PathBuf> = self
            .panel_selected_rows(active)
            .into_iter()
            .map(|(path, _)| path)
            .collect();
        if paths.is_empty() {
            return;
        }
        let in_recycle_bin = self
            .panels
            .get(&active)
            .is_some_and(|panel| panel.in_recycle_bin());
        let visible = if in_recycle_bin {
            self.panel_visible(active)
        } else {
            Vec::new()
        };
        let entries: Vec<Option<&FileEntry>> = paths
            .iter()
            .map(|path| {
                if in_recycle_bin {
                    return visible
                        .iter()
                        .map(|(_, entry)| entry)
                        .find(|entry| entry.path.as_deref() == Some(path.as_path()));
                }
                let (parent, name) = (path.parent()?, path.file_name()?);
                let name = name.to_string_lossy();
                self.datasets
                    .get(parent.to_string_lossy().as_ref())?
                    .iter()
                    .find(|entry| entry.view.name.as_ref() == name.as_ref())
            })
            .collect();
        let names: Vec<String> = paths
            .iter()
            .zip(&entries)
            .map(|(path, entry)| match entry {
                Some(entry) => entry.view.name.to_string(),
                None => path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.display().to_string()),
            })
            .collect();
        let selected: Vec<Selected<'_>> = paths
            .iter()
            .zip(&entries)
            .zip(&names)
            .map(|((path, entry), name)| Selected {
                name,
                is_folder: entry.map_or_else(|| path.is_dir(), |entry| entry.is_folder),
                size: entry.and_then(|entry| entry.size_bytes),
                modified: entry.map_or("", |entry| entry.view.modified.as_ref()),
                totals: entry
                    .and_then(|entry| entry.folder_totals.as_ref())
                    .filter(|totals| totals.complete)
                    .map(|totals| (totals.folders, totals.files, totals.bytes)),
            })
            .collect();
        let location = if in_recycle_bin {
            Some("in the Recycle Bin".to_string())
        } else {
            // The short label the job card uses too; a full path is cut off
            // at its useful end.
            operation_lifecycle::first_parent(&paths)
                .map(|folder| format!("in {}", self.path_short_label(&folder.to_string_lossy())))
        };
        let (view, known_items) = permanent_delete_view(&selected, location, in_recycle_bin);
        // A Recycle Bin item's shell path is not a folder Drift can count.
        let known_items = known_items.filter(|_| !in_recycle_bin);
        self.open_delete_confirm(
            view,
            ConfirmAction::PermanentDelete { paths, known_items },
            window,
            cx,
        );
    }

    /// Ask before permanently deleting device or server items.
    pub(super) fn ask_portable_delete(
        &mut self,
        items: Vec<PortableSource>,
        consequence: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(first) = items.first() else {
            return;
        };
        let device = first.item.device_name.clone();
        let title = match items.as_slice() {
            [single] => format!("Permanently delete \"{}\" from {device}?", single.item.name),
            _ => format!("Permanently delete {} items from {device}?", items.len()),
        };
        let view = ConfirmView {
            title,
            figures: Vec::new(),
            location: None,
            warning: consequence.to_string(),
            confirm_label: "Delete permanently",
        };
        self.open_delete_confirm(view, ConfirmAction::PortableDelete(items), window, cx);
    }

    /// Ask before emptying the Recycle Bin, which holds `count` items.
    pub(super) fn ask_empty_recycle_bin(
        &mut self,
        count: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let view = ConfirmView {
            title: "Empty the Recycle Bin?".into(),
            figures: vec![figure(fs::format_count(u64::from(count)), "items")],
            location: Some("on all drives".into()),
            warning: "Everything in the Recycle Bin is deleted permanently. This can't be undone."
                .into(),
            confirm_label: "Empty Recycle Bin",
        };
        self.open_delete_confirm(view, ConfirmAction::EmptyRecycleBin, window, cx);
    }

    /// Run what the dialog asked about.
    pub(super) fn accept_delete_confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let action = self
            .operations_hub
            .confirm
            .as_mut()
            .and_then(|confirm| confirm.action.take());
        self.close_overlay_if(Overlay::DeleteConfirm);
        window.focus(&self.chrome.focus_handle, cx);
        match action {
            Some(ConfirmAction::PermanentDelete { paths, known_items }) => {
                if let Some(job) = operation_lifecycle::prepare_permanent_delete(paths, known_items)
                {
                    self.submit_prepared(job);
                }
            }
            Some(ConfirmAction::PortableDelete(items)) => self.queue_portable_delete(items),
            Some(ConfirmAction::EmptyRecycleBin) => self.queue_empty_recycle_bin(),
            None => {}
        }
        cx.notify();
    }

    /// Close the dialog without doing anything.
    pub(super) fn cancel_delete_confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.close_overlay_if(Overlay::DeleteConfirm) {
            self.chrome.status_message = Some("Nothing was deleted".into());
        }
        window.focus(&self.chrome.focus_handle, cx);
        cx.notify();
    }

    /// Drops the pending action; the words stay for the exit fade.
    pub(super) fn discard_delete_confirm(&mut self) {
        if let Some(confirm) = self.operations_hub.confirm.as_mut() {
            confirm.action = None;
        }
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: that brings in GPUI's `test` attribute.
    use super::{permanent_delete_view, ConfirmView, Selected};
    use crate::fs;

    fn folder<'a>(name: &'a str, totals: Option<(u64, u64, u64)>) -> Selected<'a> {
        Selected {
            name,
            is_folder: true,
            size: None,
            modified: "",
            totals,
        }
    }

    fn file<'a>(name: &'a str, size: u64) -> Selected<'a> {
        Selected {
            name,
            is_folder: false,
            size: Some(size),
            modified: "15/12/2026 9:36 AM",
            totals: None,
        }
    }

    fn figures(view: &ConfirmView) -> Vec<(String, &'static str)> {
        view.figures
            .iter()
            .map(|figure| (figure.value.clone(), figure.label))
            .collect()
    }

    #[test]
    fn a_counted_folder_shows_its_totals_and_skips_the_count() {
        let (view, known) = permanent_delete_view(
            &[folder("target", Some((171_900, 370_900, 249_900_000_000)))],
            Some(r"in C:\src\drift".into()),
            false,
        );
        assert_eq!(view.title, "Permanently delete \"target\"?");
        assert_eq!(
            figures(&view),
            vec![
                ("171.9K".to_string(), "folders"),
                ("370.9K".to_string(), "files"),
                (fs::format_size(249_900_000_000).0, "in total"),
            ]
        );
        assert!(view.warning.starts_with("It won't go to the Recycle Bin"));
        assert_eq!(known, Some(1 + 171_900 + 370_900));
    }

    #[test]
    fn a_folder_still_being_counted_gives_no_total() {
        let (view, known) =
            permanent_delete_view(&[folder("big", None), file("notes.txt", 10)], None, false);
        assert_eq!(view.title, "Permanently delete 2 items?");
        assert_eq!(
            figures(&view),
            vec![
                ("1".to_string(), "folders selected"),
                ("1".to_string(), "files selected")
            ]
        );
        assert!(view.warning.starts_with("They won't go"));
        assert_eq!(known, None);
    }

    #[test]
    fn a_single_file_shows_its_size_and_date() {
        let (view, known) = permanent_delete_view(&[file("report.pdf", 2048)], None, false);
        assert_eq!(
            figures(&view),
            vec![
                (fs::format_size(2048).0, "size"),
                ("15/12/2026 9:36 AM".to_string(), "modified")
            ]
        );
        assert_eq!(known, Some(1));
    }

    #[test]
    fn recycle_bin_items_only_say_it_cannot_be_undone() {
        let (view, _) = permanent_delete_view(&[file("old.txt", 1)], None, true);
        assert_eq!(view.warning, "This can't be undone.");
    }
}

//! Commands shared by the inline filename editors and their text menu.
use crate::rename::RenameError;
use crate::{archives, fs, NamePrompt};
use gpui_kit::component::{input, native_menu::NativeMenu};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::SystemTime;

gpui_kit::actions!(
    rename,
    [
        InsertIncrementalId,
        InsertCurrentDate,
        InsertCreatedDate,
        InsertModifiedDate
    ]
);

#[derive(Clone, Copy)]
pub(crate) enum Insertion {
    IncrementalId,
    CurrentDate,
    CreatedDate,
    ModifiedDate,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct FileDates {
    pub created: Option<SystemTime>,
    pub modified: Option<SystemTime>,
}

pub(crate) fn text_menu() -> NativeMenu {
    NativeMenu::new()
        .menu("Cut", Box::new(input::Cut))
        .menu("Copy", Box::new(input::Copy))
        .menu("Paste", Box::new(input::Paste))
        .menu("Delete", Box::new(input::Delete))
        .separator()
        .menu("Select All", Box::new(input::SelectAll))
        .separator()
        .menu("Insert Incremental ID", Box::new(InsertIncrementalId))
        .menu("Insert Current Date", Box::new(InsertCurrentDate))
        .menu("Insert File Create Date", Box::new(InsertCreatedDate))
        .menu(
            "Insert File Last Modified Date",
            Box::new(InsertModifiedDate),
        )
}

/// Prepare every value before changing any draft. A missing file date must not
/// leave half the selected names with an inserted token.
pub(crate) fn insertion_values(
    insertion: Insertion,
    sources: &[(PathBuf, bool)],
    dates: &HashMap<PathBuf, FileDates>,
    now: SystemTime,
) -> Result<Vec<String>, crate::rename::RenameError> {
    if matches!(insertion, Insertion::CurrentDate) {
        // Local-time conversion is identical for every item in this batch.
        return Ok(vec![fs::format_filename_date(now); sources.len()]);
    }
    let width = sources.len().to_string().len();
    sources
        .iter()
        .enumerate()
        .map(|(index, (path, _))| {
            let date = match insertion {
                Insertion::IncrementalId => return Ok(format!("{:0width$}", index + 1)),
                Insertion::CurrentDate => Some(now),
                Insertion::CreatedDate => dates.get(path).and_then(|dates| dates.created),
                Insertion::ModifiedDate => dates.get(path).and_then(|dates| dates.modified),
            };
            date.map(fs::format_filename_date).ok_or_else(|| {
                RenameError::failed(format!(
                    "The requested file date is unavailable for {}",
                    path.display()
                ))
            })
        })
        .collect()
}

pub(crate) struct NameEdit {
    pub(crate) path: PathBuf,
    pub(crate) renamed_from: Option<PathBuf>,
}

pub(crate) fn perform_name_edit(
    prompt: &NamePrompt,
    name: &str,
) -> Result<NameEdit, crate::rename::RenameError> {
    let io_error = |error: std::io::Error| {
        if error.kind() == std::io::ErrorKind::AlreadyExists {
            "An item with that name already exists. Choose a different name.".to_string()
        } else {
            error.to_string()
        }
    };
    let target_folder = match prompt {
        NamePrompt::Rename { paths, index } => paths.get(*index).and_then(|path| path.parent()),
        NamePrompt::NewFolder(directory) | NamePrompt::NewFile(directory) => {
            Some(directory.as_path())
        }
        NamePrompt::PortableRename(_)
        | NamePrompt::PortableRenameSequence { .. }
        | NamePrompt::PortableNewFolder(_)
        | NamePrompt::PortableNewFile(_) => {
            return Err("Device items are renamed through the device".into());
        }
    };
    if target_folder.is_some_and(archives::is_location) {
        return Err(archives::READ_ONLY_MESSAGE.into());
    }
    match prompt {
        NamePrompt::Rename { paths, index } => {
            let from = paths.get(*index).ok_or("No selected item to rename")?;
            let path = from
                .parent()
                .ok_or("This item has no parent folder")?
                .join(name);
            fs::rename_no_replace(from, &path).map_err(io_error)?;
            Ok(NameEdit {
                path,
                renamed_from: Some(from.clone()),
            })
        }
        NamePrompt::NewFolder(directory) => {
            let path = directory.join(name);
            std::fs::create_dir(&path).map_err(io_error)?;
            Ok(NameEdit {
                path,
                renamed_from: None,
            })
        }
        NamePrompt::PortableRename(_)
        | NamePrompt::PortableRenameSequence { .. }
        | NamePrompt::PortableNewFolder(_)
        | NamePrompt::PortableNewFile(_) => Err(RenameError::failed(
            "Portable names are handled before the filesystem edit.",
        )),
        NamePrompt::NewFile(directory) => {
            let path = directory.join(name);
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
                .map_err(io_error)?;
            Ok(NameEdit {
                path,
                renamed_from: None,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, UNIX_EPOCH};

    #[test]
    fn inline_insertions_use_display_order_individual_dates_and_fail_before_editing() {
        let sources = (0..12)
            .map(|index| (PathBuf::from(format!("{index}.txt")), false))
            .collect::<Vec<_>>();
        let now = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let later = now + Duration::from_secs(3 * 86_400);
        let dates = sources
            .iter()
            .enumerate()
            .map(|(index, (path, _))| {
                (
                    path.clone(),
                    FileDates {
                        created: Some(now),
                        modified: Some(if index == 0 { now } else { later }),
                    },
                )
            })
            .collect::<HashMap<_, _>>();
        let ids = insertion_values(Insertion::IncrementalId, &sources, &dates, now).unwrap();
        assert_eq!(ids.first().unwrap(), "01");
        assert_eq!(ids.last().unwrap(), "12");
        let current = insertion_values(Insertion::CurrentDate, &sources, &dates, now).unwrap();
        assert!(current
            .iter()
            .all(|date| date == &fs::format_filename_date(now)));
        let created = insertion_values(Insertion::CreatedDate, &sources, &dates, now).unwrap();
        assert_eq!(created, current);
        let modified = insertion_values(Insertion::ModifiedDate, &sources, &dates, now).unwrap();
        assert_eq!(modified[0], fs::format_filename_date(now));
        assert_eq!(modified[1], fs::format_filename_date(later));
        assert_ne!(modified[0], modified[1]);
        assert!(insertion_values(Insertion::CreatedDate, &sources, &HashMap::new(), now).is_err());
    }
}

#[cfg(test)]
mod perform_name_edit_tests {
    use super::{perform_name_edit, NamePrompt};

    fn scratch_dir(tag: &str) -> crate::test_support::TestPath {
        let dir = crate::test_support::TestPath::new(std::env::temp_dir().join(format!(
            "drift-name-edit-{}-{}",
            std::process::id(),
            tag
        )));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn new_folder_prompt_creates_the_folder_and_reports_a_collision() {
        let dir = scratch_dir("new-folder");
        let prompt = NamePrompt::NewFolder(dir.to_path_buf());

        let edit = perform_name_edit(&prompt, "Projects").expect("folder is created");
        assert_eq!(edit.path, dir.join("Projects"));
        assert!(edit.renamed_from.is_none());
        assert!(dir.join("Projects").is_dir());

        let error = perform_name_edit(&prompt, "Projects")
            .err()
            .expect("second create fails");
        assert_eq!(
            error.message(),
            "An item with that name already exists. Choose a different name."
        );
    }
}

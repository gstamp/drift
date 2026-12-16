//! Shell-owned file data objects and the native OLE drag source.
use gpui::{FileDragPaths, Modifiers};
use windows::{
    Win32::{
        Foundation::*,
        System::{Com::*, Ole::*, SystemServices::*},
        UI::Shell::{Common::ITEMIDLIST, *},
    },
    core::*,
};

struct ItemId(*mut ITEMIDLIST);
impl Drop for ItemId {
    fn drop(&mut self) {
        unsafe {
            CoTaskMemFree(Some(self.0.cast()));
        }
    }
}

pub(crate) fn data_object(paths: &FileDragPaths) -> Result<IDataObject> {
    if paths.entries().is_empty() {
        return Err(Error::from_hresult(E_INVALIDARG));
    }
    let mut ids = Vec::with_capacity(paths.entries().len());
    for (path, _) in paths.entries() {
        use std::os::windows::ffi::OsStrExt;
        let mut name: Vec<u16> = path.as_os_str().encode_wide().collect();
        if name.contains(&0) || !path.is_absolute() {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        name.push(0);
        let mut id = std::ptr::null_mut();
        unsafe {
            SHParseDisplayName(PCWSTR(name.as_ptr()), None, &mut id, 0, None)?;
        }
        ids.push(ItemId(id));
    }
    let ids: Vec<_> = ids.iter().map(|id| id.0.cast_const()).collect();
    unsafe {
        SHCreateShellItemArrayFromIDLists(&ids)?.BindToHandler(None::<&IBindCtx>, &BHID_DataObject)
    }
}

thread_local! {
    // OLE calls the drop target on the window's UI thread, which is also
    // where GPUI runs the drop handlers that read this.
    static RIGHT_BUTTON_DRAG: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Record which button started the incoming file drag (from DragEnter).
pub(crate) fn set_right_button_file_drag(keys: MODIFIERKEYS_FLAGS) {
    RIGHT_BUTTON_DRAG.with(|flag| flag.set(keys.contains(MK_RBUTTON)));
}

/// Whether the current, or last, file drag from another app on this thread
/// was made with the right mouse button. Explorer-style targets then ask
/// what to do on drop instead of applying the default effect.
pub fn right_button_file_drag() -> bool {
    RIGHT_BUTTON_DRAG.with(std::cell::Cell::get)
}

/// Lets app tests stand in for OLE's DragEnter.
#[doc(hidden)]
pub fn simulate_right_button_file_drag(right_button: bool) {
    RIGHT_BUTTON_DRAG.with(|flag| flag.set(right_button));
}

/// OLE's Alt key state. `windows` exposes it only as a bare `u32`.
pub(crate) const MK_ALT: MODIFIERKEYS_FLAGS = MODIFIERKEYS_FLAGS(0x20);

/// The key state Drift acts on for an incoming drag. Virtual files are
/// materialized copies, never moves or shortcuts. Alt (shortcut) is dropped
/// when the source does not offer LINK, so the cue falls back to the plain
/// effect instead of promising a shortcut the drop cannot make.
pub(crate) fn effective_keys(
    keys: MODIFIERKEYS_FLAGS,
    allowed: DROPEFFECT,
    virtual_files: bool,
) -> MODIFIERKEYS_FLAGS {
    if virtual_files {
        (keys & !(MK_SHIFT | MK_ALT)) | MK_CONTROL
    } else if !allowed.contains(DROPEFFECT_LINK) {
        keys & !MK_ALT
    } else {
        keys
    }
}

pub(crate) fn modifiers(keys: MODIFIERKEYS_FLAGS) -> Modifiers {
    Modifiers {
        control: keys.contains(MK_CONTROL),
        shift: keys.contains(MK_SHIFT),
        alt: keys.contains(MK_ALT),
        ..Default::default()
    }
}

/// The effect shown by the OLE cursor. It follows Drift's drop precedence:
/// Alt creates shortcuts, then Ctrl copies, then Shift moves, else copy.
pub(crate) fn hover_effect(
    keys: MODIFIERKEYS_FLAGS,
    allowed: DROPEFFECT,
    virtual_files: bool,
) -> DROPEFFECT {
    let keys = effective_keys(keys, allowed, virtual_files);
    let desired = if keys.contains(MK_ALT) {
        DROPEFFECT_LINK
    } else if keys.contains(MK_CONTROL) {
        DROPEFFECT_COPY
    } else if keys.contains(MK_SHIFT) {
        DROPEFFECT_MOVE
    } else {
        DROPEFFECT_COPY
    };
    if allowed.contains(desired) {
        desired
    } else {
        DROPEFFECT_NONE
    }
}

#[implement(IDropSource)]
pub(crate) struct FileDropSource;
#[allow(non_snake_case)]
impl IDropSource_Impl for FileDropSource_Impl {
    fn QueryContinueDrag(&self, escape: BOOL, keys: MODIFIERKEYS_FLAGS) -> HRESULT {
        if escape.as_bool() || keys.contains(MK_RBUTTON) {
            DRAGDROP_S_CANCEL
        } else if !keys.contains(MK_LBUTTON) {
            DRAGDROP_S_DROP
        } else {
            S_OK
        }
    }
    fn GiveFeedback(&self, _: DROPEFFECT) -> HRESULT {
        DRAGDROP_S_USEDEFAULTCURSORS
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ole_source_cancels_on_escape_and_only_drops_on_release() {
        let source: IDropSource = FileDropSource.into();
        unsafe {
            assert_eq!(
                source.QueryContinueDrag(true, MK_LBUTTON),
                DRAGDROP_S_CANCEL
            );
            assert_eq!(
                source.QueryContinueDrag(false, MK_LBUTTON | MK_RBUTTON),
                DRAGDROP_S_CANCEL
            );
            assert_eq!(
                source.QueryContinueDrag(false, MK_LBUTTON | MK_CONTROL),
                S_OK
            );
            assert_eq!(source.QueryContinueDrag(false, MK_SHIFT), DRAGDROP_S_DROP);
            assert_eq!(
                source.GiveFeedback(DROPEFFECT_MOVE),
                DRAGDROP_S_USEDEFAULTCURSORS
            );
        }
    }
    #[test]
    fn ole_modifiers_and_effects_preserve_copy_move_and_source_limits() {
        let both = DROPEFFECT_COPY | DROPEFFECT_MOVE;
        assert!(modifiers(MK_CONTROL).control);
        assert!(modifiers(MK_SHIFT).shift);
        assert_eq!(hover_effect(MK_LBUTTON, both, false), DROPEFFECT_COPY);
        assert_eq!(hover_effect(MK_SHIFT, both, false), DROPEFFECT_MOVE);
        assert_eq!(
            hover_effect(MK_SHIFT | MK_CONTROL, both, false),
            DROPEFFECT_COPY
        );
        assert_eq!(
            hover_effect(MK_CONTROL, DROPEFFECT_MOVE, false),
            DROPEFFECT_NONE
        );
        assert_eq!(hover_effect(MK_SHIFT, both, true), DROPEFFECT_COPY);
        // Alt asks for a shortcut only when the source offers LINK.
        let linkable = both | DROPEFFECT_LINK;
        assert!(modifiers(MK_ALT).alt);
        assert_eq!(hover_effect(MK_ALT, linkable, false), DROPEFFECT_LINK);
        assert_eq!(
            hover_effect(MK_ALT | MK_CONTROL | MK_SHIFT, linkable, false),
            DROPEFFECT_LINK
        );
        assert_eq!(hover_effect(MK_ALT, both, false), DROPEFFECT_COPY);
        assert_eq!(hover_effect(MK_ALT | MK_SHIFT, both, false), DROPEFFECT_MOVE);
        assert!(!modifiers(effective_keys(MK_ALT, both, false)).alt);
        assert_eq!(hover_effect(MK_ALT, linkable, true), DROPEFFECT_COPY);
        assert!(!modifiers(effective_keys(MK_ALT, linkable, true)).alt);
    }
    #[test]
    fn drag_enter_records_which_button_started_the_drag() {
        set_right_button_file_drag(MK_RBUTTON | MK_SHIFT);
        assert!(right_button_file_drag());
        set_right_button_file_drag(MK_LBUTTON | MK_SHIFT);
        assert!(!right_button_file_drag());
    }
    #[test]
    fn shell_folder_target_accepts_copy_move_and_cancelled_unicode_file_drags() {
        unsafe {
            OleInitialize(None).unwrap();
        }
        let root = std::env::temp_dir().join(format!(
            "gpui-shell-drop-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let destination = root.join("destination");
        std::fs::create_dir_all(&destination).unwrap();
        let folder: IShellItem = unsafe {
            SHCreateItemFromParsingName(&HSTRING::from(destination.as_os_str()), None::<&IBindCtx>)
                .unwrap()
        };
        let target: IDropTarget = unsafe {
            folder
                .BindToHandler(None::<&IBindCtx>, &BHID_SFUIObject)
                .unwrap()
        };
        for (name, keys, submit) in [
            ("copy 日本語.txt", MK_CONTROL | MK_LBUTTON, true),
            ("move résumé.txt", MK_SHIFT | MK_LBUTTON, true),
            ("cancel.txt", MK_LBUTTON, false),
        ] {
            let source = root.join(name);
            std::fs::write(&source, name).unwrap();
            let data = data_object(&FileDragPaths::new([(source.clone(), false)])).unwrap();
            let mut effect = DROPEFFECT_COPY | DROPEFFECT_MOVE;
            unsafe {
                target
                    .DragEnter(&data, keys, POINTL { x: 0, y: 0 }, &mut effect)
                    .unwrap();
                if submit {
                    effect = DROPEFFECT_COPY | DROPEFFECT_MOVE;
                    target
                        .Drop(
                            &data,
                            keys & !MK_LBUTTON,
                            POINTL { x: 0, y: 0 },
                            &mut effect,
                        )
                        .unwrap();
                } else {
                    target.DragLeave().unwrap();
                }
            }
            if submit {
                let started = std::time::Instant::now();
                while !destination.join(name).exists()
                    && started.elapsed() < std::time::Duration::from_secs(5)
                {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                assert_eq!(
                    std::fs::read_to_string(destination.join(name)).unwrap(),
                    name
                );
                assert_eq!(source.exists(), keys.contains(MK_CONTROL));
            } else {
                assert!(source.exists());
                assert!(!destination.join(name).exists());
            }
        }
        drop(target);
        drop(folder);
        std::fs::remove_dir_all(root).unwrap();
        unsafe {
            OleUninitialize();
        }
    }

    #[test]
    fn shell_file_drag_round_trips_unicode_paths_and_rejects_invalid_payloads() {
        unsafe {
            OleInitialize(None).unwrap();
        }
        let root = std::env::temp_dir().join(format!(
            "gpui-drag-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&root).unwrap();
        let path = root.join("日本語 résumé.txt");
        std::fs::write(&path, "drag fixture").unwrap();
        let object = data_object(&FileDragPaths::new([(path.clone(), false)])).unwrap();
        let format = FORMATETC {
            cfFormat: CF_HDROP.0,
            dwAspect: DVASPECT_CONTENT.0,
            lindex: -1,
            tymed: TYMED_HGLOBAL.0 as _,
            ..Default::default()
        };
        unsafe {
            assert_eq!(object.QueryGetData(&format), S_OK);
            let mut medium = object.GetData(&format).unwrap();
            let drop = HDROP(medium.u.hGlobal.0);
            let length = DragQueryFileW(drop, 0, None);
            let mut text = vec![0; length as usize + 1];
            DragQueryFileW(drop, 0, Some(&mut text));
            assert_eq!(
                std::fs::canonicalize(String::from_utf16_lossy(&text[..length as usize])).unwrap(),
                std::fs::canonicalize(&path).unwrap()
            );
            ReleaseStgMedium(&mut medium);
        }
        assert!(data_object(&FileDragPaths::new([])).is_err());
        assert!(
            data_object(&FileDragPaths::new([(
                std::path::PathBuf::from("relative.txt"),
                false
            )]))
            .is_err()
        );
        drop(object);
        std::fs::remove_dir_all(root).unwrap();
        unsafe {
            OleUninitialize();
        }
    }
}

//! Windows shell context-menu enumeration, invocation, and native popup interop.
use super::FsError;
use std::ffi::c_void;
use std::mem::size_of;
use std::path::{Path, PathBuf};
use std::ptr;

use windows::core::{IUnknown, Interface, PCSTR, PCWSTR, PSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::HDC;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Controls::{
    DRAWITEMSTRUCT, MEASUREITEMSTRUCT, ODA_DRAWENTIRE, ODS_FLAGS, ODT_MENU,
};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    DefSubclassProc, IContextMenu, IContextMenu2, IContextMenu3, IShellFolder,
    RemoveWindowSubclass, SHBindToParent, SHParseDisplayName, SetWindowSubclass, CMF_NORMAL,
    CMF_SYNCCASCADEMENU, CMIC_MASK_PTINVOKE, CMINVOKECOMMANDINFO, CMINVOKECOMMANDINFOEX,
    SUBCLASSPROC,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreatePopupMenu, DestroyMenu, GetCursorPos, GetForegroundWindow, GetMenuItemCount,
    GetMenuItemID, GetMenuItemInfoW, GetMenuStringW, GetSubMenu, PostMessageW, SetForegroundWindow,
    TrackPopupMenuEx, HBMMENU_CALLBACK, HMENU, MENUITEMINFOW, MFT_OWNERDRAW, MF_BYPOSITION,
    MF_CHECKED, MF_DISABLED, MF_GRAYED, MF_SEPARATOR, MIIM_BITMAP, MIIM_DATA, MIIM_FTYPE,
    MIIM_STATE, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_DRAWITEM, WM_INITMENUPOPUP, WM_MEASUREITEM,
    WM_MENUCHAR, WM_MENUSELECT, WM_NULL,
};

const CMIC_MASK_UNICODE: u32 = 0x0000_4000;
const SUBCLASS_ID: usize = 0x0044_5249_4654;
const COMMAND_ID_FIRST: u32 = 1;

struct OwnedPidl(*mut ITEMIDLIST);

impl Drop for OwnedPidl {
    fn drop(&mut self) {
        // SAFETY: self.0 is the PIDL this struct owns. It is freed exactly once, with CoTaskMemFree.
        unsafe { CoTaskMemFree(Some(self.0.cast::<c_void>())) };
    }
}

struct OwnedMenu(HMENU);

impl Drop for OwnedMenu {
    fn drop(&mut self) {
        // SAFETY: self.0 is the menu this struct owns, and DestroyMenu runs once on drop. A failure on drop has no recovery, so the result is ignored.
        let _ = unsafe { DestroyMenu(self.0) };
    }
}

struct MenuMessageForwarder {
    menu3: Option<IContextMenu3>,
    menu2: Option<IContextMenu2>,
}

impl MenuMessageForwarder {
    fn new(menu: &IContextMenu) -> Self {
        Self {
            menu3: menu.cast().ok(),
            menu2: menu.cast().ok(),
        }
    }

    fn handle(&self, message: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        if let Some(menu) = &self.menu3 {
            let mut result = LRESULT(0);
            // SAFETY: menu is the IContextMenu3 kept by this struct. The message arguments are passed through unchanged, and result is a live out-parameter.
            if unsafe { menu.HandleMenuMsg2(message, wparam, lparam, Some(&mut result)) }.is_ok() {
                return Some(result);
            }
        }
        if let Some(menu) = &self.menu2 {
            // SAFETY: menu is the IContextMenu2 kept by this struct. The message arguments are passed through unchanged.
            if unsafe { menu.HandleMenuMsg(message, wparam, lparam) }.is_ok() {
                return Some(LRESULT(0));
            }
        }
        None
    }
}

fn parse_shell_path(path: &Path) -> Result<OwnedPidl, FsError> {
    let wide_path = super::native_path::windows_shell_path(path).map_err(|error| {
        format!(
            "Could not prepare {} for the Windows shell: {error}",
            path.display()
        )
    })?;
    let mut pidl = ptr::null_mut();
    // SAFETY: wide_path is NUL-terminated and lives for the call. pidl is a live out-parameter, and the optional pointers are null.
    unsafe { SHParseDisplayName(PCWSTR(wide_path.as_ptr()), None, &mut pidl, 0, None) }
        .map_err(|error| format!("Could not resolve {}: {error}", path.display()))?;
    if pidl.is_null() {
        return Err(format!("Could not resolve {}", path.display()).into());
    }
    Ok(OwnedPidl(pidl))
}

fn context_menu_for_paths(
    paths: &[PathBuf],
    hwnd: HWND,
) -> Result<(IContextMenu, OwnedMenu), FsError> {
    if paths.is_empty() {
        return Err("Select one or more items before opening the Windows shell menu".into());
    }

    let mut pidls = Vec::with_capacity(paths.len());
    for path in paths {
        pidls.push(parse_shell_path(path)?);
    }

    let mut children = Vec::with_capacity(pidls.len());
    let mut common_parent: Option<IShellFolder> = None;
    let mut common_identity: Option<IUnknown> = None;
    for pidl in &pidls {
        let mut child = ptr::null_mut();
        // SAFETY: pidl.0 is a PIDL from parse_shell_path that the owning vector keeps alive. child is a live out-parameter.
        let parent: IShellFolder = unsafe { SHBindToParent(pidl.0, Some(&mut child)) }
            .map_err(|error| error.to_string())?;
        if child.is_null() {
            return Err("Windows could not resolve an item in the selection".into());
        }
        let identity = parent
            .cast::<IUnknown>()
            .map_err(|error| error.to_string())?;
        if let Some(expected) = &common_identity {
            if !ptr::eq(expected.as_raw(), identity.as_raw()) {
                return Err("The Windows shell menu requires items from the same folder".into());
            }
        } else {
            common_parent = Some(parent);
            common_identity = Some(identity);
        }
        children.push(child.cast_const());
    }

    let parent = common_parent.ok_or_else(|| "No item was selected".to_string())?;
    // SAFETY: children are child PIDLs relative to parent, and parent is kept alive by the binding above. hwnd is the caller's window.
    let context_menu: IContextMenu = unsafe { parent.GetUIObjectOf(hwnd, &children, None) }
        .map_err(|error| format!("Could not build the Windows shell menu: {error}"))?;
    // SAFETY: CreatePopupMenu takes no pointers. Its result is checked, and OwnedMenu destroys it once.
    let menu = OwnedMenu(unsafe { CreatePopupMenu() }.map_err(|error| error.to_string())?);
    // SAFETY: context_menu is the live interface from above, and menu.0 is the popup menu it fills.
    unsafe {
        context_menu.QueryContextMenu(
            menu.0,
            0,
            COMMAND_ID_FIRST,
            0x7fff,
            CMF_NORMAL | CMF_SYNCCASCADEMENU,
        )
    }
    .map_err(|error| format!("Could not populate the Windows shell menu: {error}"))?;
    Ok((context_menu, menu))
}

fn context_menu_for_folder(
    folder_path: &Path,
    hwnd: HWND,
) -> Result<(IContextMenu, OwnedMenu), FsError> {
    let pidl = parse_shell_path(folder_path)?;
    let mut child = ptr::null_mut();
    let parent: IShellFolder =
        // SAFETY: pidl.0 is the PIDL from parse_shell_path and lives for the call. child is a live out-parameter.
        unsafe { SHBindToParent(pidl.0, Some(&mut child)) }.map_err(|error| error.to_string())?;
    if child.is_null() {
        return Err("Windows could not resolve the folder background".into());
    }
    let folder: IShellFolder =
        // SAFETY: parent is the folder from SHBindToParent above, and child is the PIDL it returned and was checked for null.
        unsafe { parent.BindToObject(child.cast_const(), None) }.map_err(|error| {
            format!(
                "Could not open {} in the Windows shell: {error}",
                folder_path.display()
            )
        })?;
    // SAFETY: folder is the live shell folder from BindToObject above. hwnd is the caller's window.
    let context_menu: IContextMenu = unsafe { folder.CreateViewObject(hwnd) }
        .map_err(|error| format!("Could not build the folder background menu: {error}"))?;
    // SAFETY: CreatePopupMenu takes no pointers. Its result is checked, and OwnedMenu destroys it once.
    let menu = OwnedMenu(unsafe { CreatePopupMenu() }.map_err(|error| error.to_string())?);
    // SAFETY: context_menu is the live interface from above, and menu.0 is the popup menu it fills.
    unsafe {
        context_menu.QueryContextMenu(
            menu.0,
            0,
            COMMAND_ID_FIRST,
            0x7fff,
            CMF_NORMAL | CMF_SYNCCASCADEMENU,
        )
    }
    .map_err(|error| format!("Could not populate the folder background menu: {error}"))?;
    Ok((context_menu, menu))
}

fn menu_text(menu: HMENU, position: i32) -> Option<String> {
    let mut buffer = vec![0u16; 512];
    // SAFETY: menu is a live HMENU owned by the caller. buffer is a 512-element buffer whose length is passed.
    let length = unsafe { GetMenuStringW(menu, position as u32, Some(&mut buffer), MF_BYPOSITION) };
    (length > 0).then(|| String::from_utf16_lossy(&buffer[..length as usize]))
}

fn canonical_verb(context_menu: &IContextMenu, command_offset: u32) -> Option<String> {
    let mut buffer = vec![0u16; 260];
    // SAFETY: context_menu is a live interface, and buffer is a 260-element buffer whose length is passed.
    unsafe {
        context_menu.GetCommandString(
            command_offset as usize,
            windows::Win32::UI::Shell::GCS_VERBW,
            None,
            PSTR(buffer.as_mut_ptr().cast()),
            buffer.len() as u32,
        )
    }
    .ok()?;
    let length = buffer
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(buffer.len());
    let verb = String::from_utf16_lossy(&buffer[..length]);
    (!verb.trim().is_empty()).then_some(verb)
}

/// `HBMMENU_SYSTEM` (1) asks for a system check mark, not a bitmap, so it has no icon.
const HBMMENU_SYSTEM_VALUE: isize = 1;

/// The icon Windows shows beside one menu item. A handler may set a classic bitmap, or
/// draw the item itself (owner-drawn, or `HBMMENU_CALLBACK`). Both become PNG.
fn menu_item_icon(
    forwarder: &MenuMessageForwarder,
    menu: HMENU,
    item_id: u32,
    item: &MENUITEMINFOW,
) -> Option<Vec<u8>> {
    let bitmap = item.hbmpItem.0 as isize;
    if bitmap != 0 && bitmap != HBMMENU_SYSTEM_VALUE && bitmap != HBMMENU_CALLBACK.0 as isize {
        // SAFETY: hbmpItem is a bitmap the menu owns while it lives, and bitmap_to_png only reads it.
        return unsafe { crate::shell_icons::bitmap_to_png(bitmap as _) };
    }
    let owner_drawn = item.fType.0 & MFT_OWNERDRAW.0 != 0 || bitmap == HBMMENU_CALLBACK.0 as isize;
    owner_drawn
        .then(|| owner_drawn_icon(forwarder, menu, item_id, item.dwItemData))
        .flatten()
}

/// Renders an owner-drawn menu item with the handler's own drawing code and returns the PNG.
/// The row is painted whole, so the caller's icon can include the label text. See `paint_rgba`.
fn owner_drawn_icon(
    forwarder: &MenuMessageForwarder,
    menu: HMENU,
    item_id: u32,
    item_data: usize,
) -> Option<Vec<u8>> {
    let mut measure = MEASUREITEMSTRUCT {
        CtlType: ODT_MENU,
        CtlID: 0,
        itemID: item_id,
        itemWidth: 0,
        itemHeight: 0,
        itemData: item_data,
    };
    forwarder.handle(
        WM_MEASUREITEM,
        WPARAM(0),
        LPARAM(&mut measure as *mut MEASUREITEMSTRUCT as isize),
    )?;
    let width = i32::try_from(measure.itemWidth).ok()?;
    let height = i32::try_from(measure.itemHeight).ok()?;
    // SAFETY: paint_rgba gives the closure a device context that is live for that call only. The DRAWITEMSTRUCT is a local that lives across the handler call, and its rectangle covers the whole surface.
    let rgba = unsafe {
        crate::shell_icons::paint_rgba(width, height, &mut |device_context| {
            let mut draw = DRAWITEMSTRUCT {
                CtlType: ODT_MENU,
                CtlID: 0,
                itemID: item_id,
                itemAction: ODA_DRAWENTIRE,
                itemState: ODS_FLAGS(0),
                hwndItem: HWND(menu.0),
                hDC: HDC(device_context.cast()),
                rcItem: RECT {
                    left: 0,
                    top: 0,
                    right: width,
                    bottom: height,
                },
                itemData: item_data,
            };
            forwarder
                .handle(
                    WM_DRAWITEM,
                    WPARAM(0),
                    LPARAM(&mut draw as *mut DRAWITEMSTRUCT as isize),
                )
                .is_some()
        })
    }?;
    crate::shell_icons::encode_png(&rgba, width as u32, height as u32)
}

fn enumerate_menu(
    context_menu: &IContextMenu,
    menu: HMENU,
    category: &str,
    depth: usize,
    commands: &mut Vec<crate::fs::ShellContextCommand>,
) {
    if depth > 5 {
        return;
    }
    // SAFETY: menu is the live menu handle passed to this function.
    let count = unsafe { GetMenuItemCount(menu) };
    let forwarder = MenuMessageForwarder::new(context_menu);
    let mut separator_before = false;
    for position in 0..count.max(0) {
        let mut item = MENUITEMINFOW {
            cbSize: size_of::<MENUITEMINFOW>() as u32,
            fMask: MIIM_FTYPE | MIIM_STATE | MIIM_BITMAP | MIIM_DATA,
            ..Default::default()
        };
        // SAFETY: menu is live. item is a live MENUITEMINFOW whose cbSize is set, and the call writes only into it.
        if unsafe { GetMenuItemInfoW(menu, position as u32, true, &mut item) }.is_err() {
            continue;
        }
        if item.fType.0 & MF_SEPARATOR.0 != 0 {
            separator_before = true;
            continue;
        }
        let Some(raw_text) = menu_text(menu, position) else {
            continue;
        };
        let (raw_label, shortcut) = raw_text
            .split_once('\t')
            .map(|(label, shortcut)| (label, Some(shortcut.to_string())))
            .unwrap_or((&raw_text, None));
        let label = raw_label
            .replace("&&", "\u{0}")
            .replace('&', "")
            .replace('\u{0}', "&");
        // SAFETY: menu is live, and position is an index from the scan above.
        let submenu = unsafe { GetSubMenu(menu, position) };
        let children = if submenu.0.is_null() {
            None
        } else {
            // Extensions such as Send to and Open with populate on first expansion.
            // Run the same initialization Windows sends before reading the children.
            let _ = forwarder.handle(
                WM_INITMENUPOPUP,
                WPARAM(submenu.0 as usize),
                LPARAM(position as isize),
            );
            let next_category = if category.is_empty() {
                label.clone()
            } else {
                format!("{category} › {label}")
            };
            let mut children = Vec::new();
            enumerate_menu(
                context_menu,
                submenu,
                &next_category,
                depth + 1,
                &mut children,
            );
            Some(children)
        };

        // SAFETY: menu is live, and position is an index from the scan above.
        let command_id = unsafe { GetMenuItemID(menu, position) };
        if label.trim().is_empty()
            || (children.is_none() && (command_id == u32::MAX || command_id < COMMAND_ID_FIRST))
        {
            continue;
        }
        let command_offset = command_id.saturating_sub(COMMAND_ID_FIRST);
        let icon_png = menu_item_icon(&forwarder, menu, command_id, &item);
        commands.push(crate::fs::ShellContextCommand {
            label,
            shortcut: shortcut.filter(|shortcut| !shortcut.trim().is_empty()),
            verb: children
                .is_none()
                .then(|| canonical_verb(context_menu, command_offset))
                .flatten(),
            command_offset,
            category: category.to_string(),
            enabled: item.fState.0 & (MF_DISABLED.0 | MF_GRAYED.0) == 0
                && children
                    .as_ref()
                    .is_none_or(|children| !children.is_empty()),
            checked: item.fState.0 & MF_CHECKED.0 != 0,
            separator_before: std::mem::take(&mut separator_before),
            icon_png,
            children,
        });
    }
}

fn invoke_offset(context_menu: &IContextMenu, hwnd: HWND, offset: u32) -> Result<(), FsError> {
    let mut cursor = POINT::default();
    // SAFETY: GetCursorPos writes into a live POINT out-parameter.
    unsafe { GetCursorPos(&mut cursor) }.map_err(|error| error.to_string())?;
    let invoke = CMINVOKECOMMANDINFOEX {
        cbSize: size_of::<CMINVOKECOMMANDINFOEX>() as u32,
        fMask: CMIC_MASK_UNICODE | CMIC_MASK_PTINVOKE,
        hwnd,
        lpVerb: PCSTR(offset as *const u8),
        lpVerbW: PCWSTR(offset as *const u16),
        nShow: 1,
        ptInvoke: cursor,
        ..Default::default()
    };
    // SAFETY: invoke is a live struct borrowed for the call. The cast reads it as the base struct it begins with, and context_menu is live.
    unsafe {
        context_menu
            .InvokeCommand((&invoke as *const CMINVOKECOMMANDINFOEX).cast::<CMINVOKECOMMANDINFO>())
    }
    .map_err(|error| FsError::failed(format!("Windows could not run that shell command: {error}")))
}

pub(super) fn list(paths: &[PathBuf]) -> Result<Vec<crate::fs::ShellContextCommand>, FsError> {
    // SAFETY: GetForegroundWindow takes no pointers and returns a handle value, which is checked for null next.
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.0.is_null() {
        return Err("Could not find the Drift window for the shell menu".into());
    }
    let (context_menu, menu) = context_menu_for_paths(paths, hwnd)?;
    let mut commands = Vec::new();
    enumerate_menu(&context_menu, menu.0, "", 0, &mut commands);
    Ok(commands)
}

pub(super) fn list_background(
    folder_path: &Path,
) -> Result<Vec<crate::fs::ShellContextCommand>, FsError> {
    // SAFETY: GetForegroundWindow takes no pointers and returns a handle value, which is checked for null next.
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.0.is_null() {
        return Err("Could not find the Drift window for the shell menu".into());
    }
    let (context_menu, menu) = context_menu_for_folder(folder_path, hwnd)?;
    let mut commands = Vec::new();
    enumerate_menu(&context_menu, menu.0, "", 0, &mut commands);
    Ok(commands)
}

fn invoke_requested(
    context_menu: &IContextMenu,
    menu: &OwnedMenu,
    hwnd: HWND,
    requested: &crate::fs::ShellContextCommand,
) -> Result<(), FsError> {
    let mut commands = Vec::new();
    enumerate_menu(context_menu, menu.0, "", 0, &mut commands);
    let commands_flat = crate::fs::ShellContextCommand::enabled_leaves(&commands);
    let command = commands_flat
        .iter()
        .find(|candidate| {
            candidate
                .verb
                .as_ref()
                .zip(requested.verb.as_ref())
                .is_some_and(|(current, verb)| current.eq_ignore_ascii_case(verb))
        })
        .or_else(|| {
            commands_flat.iter().find(|candidate| {
                candidate.label == requested.label
                    && candidate.category == requested.category
                    && candidate.shortcut == requested.shortcut
                    && candidate.command_offset == requested.command_offset
            })
        })
        .or_else(|| {
            commands_flat.iter().find(|candidate| {
                candidate.label == requested.label
                    && candidate.category == requested.category
                    && candidate.shortcut == requested.shortcut
            })
        })
        .ok_or_else(|| {
            format!(
                "The shell action '{}' is no longer available",
                requested.label
            )
        })?;
    invoke_offset(context_menu, hwnd, command.command_offset)
}

pub(super) fn invoke(
    paths: &[PathBuf],
    requested: &crate::fs::ShellContextCommand,
) -> Result<(), FsError> {
    // SAFETY: GetForegroundWindow takes no pointers and returns a handle value, which is checked for null next.
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.0.is_null() {
        return Err("Could not find the Drift window for the shell menu".into());
    }
    let (context_menu, menu) = context_menu_for_paths(paths, hwnd)?;
    invoke_requested(&context_menu, &menu, hwnd, requested)
}

pub(super) fn invoke_background(
    folder_path: &Path,
    requested: &crate::fs::ShellContextCommand,
) -> Result<(), FsError> {
    // SAFETY: GetForegroundWindow takes no pointers and returns a handle value, which is checked for null next.
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.0.is_null() {
        return Err("Could not find the Drift window for the shell menu".into());
    }
    let (context_menu, menu) = context_menu_for_folder(folder_path, hwnd)?;
    invoke_requested(&context_menu, &menu, hwnd, requested)
}

unsafe extern "system" fn forward_menu_message(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _subclass_id: usize,
    ref_data: usize,
) -> LRESULT {
    // SAFETY: ref_data is the address of the MenuMessageForwarder that show_popup passes in. It stays live because the subclass is removed before that function returns.
    let forwarder = unsafe { &*(ref_data as *const MenuMessageForwarder) };
    if matches!(
        message,
        WM_INITMENUPOPUP | WM_DRAWITEM | WM_MEASUREITEM | WM_MENUCHAR | WM_MENUSELECT
    ) {
        if let Some(result) = forwarder.handle(message, wparam, lparam) {
            return result;
        }
    }
    // SAFETY: hwnd, message, wparam and lparam are the arguments the system passed to this subclass procedure. DefSubclassProc forwards them unchanged.
    unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
}

fn show_popup(context_menu: IContextMenu, menu: OwnedMenu, hwnd: HWND) -> Result<bool, FsError> {
    let mut cursor = POINT::default();
    // SAFETY: GetCursorPos writes into a live POINT out-parameter.
    unsafe { GetCursorPos(&mut cursor) }.map_err(|error| error.to_string())?;

    let forwarder = MenuMessageForwarder::new(&context_menu);
    let subclass_proc: SUBCLASSPROC = Some(forward_menu_message);
    // SAFETY: forwarder is live on this stack frame for the subclass lifetime, and subclass_proc is the same function that RemoveWindowSubclass takes below.
    if unsafe {
        SetWindowSubclass(
            hwnd,
            subclass_proc,
            SUBCLASS_ID,
            &forwarder as *const MenuMessageForwarder as usize,
        )
    }
    .0 == 0
    {
        return Err("Could not attach Windows shell menu handlers".into());
    }

    // SAFETY: hwnd is the window from the caller, and SetForegroundWindow takes no pointers.
    let _ = unsafe { SetForegroundWindow(hwnd) };
    let flags = TPM_RETURNCMD.0 | TPM_RIGHTBUTTON.0;
    // SAFETY: menu.0 is a live popup menu, and hwnd is the window owning it. The optional pointer is null.
    let selected = unsafe { TrackPopupMenuEx(menu.0, flags, cursor.x, cursor.y, hwnd, None) };
    // SAFETY: hwnd and subclass_proc are the same values passed to SetWindowSubclass above, which removes the subclass before this function returns.
    let _ = unsafe { RemoveWindowSubclass(hwnd, subclass_proc, SUBCLASS_ID) };
    // SAFETY: hwnd is the caller's window, and the message is posted with plain arguments.
    let _ = unsafe { PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0)) };

    let command_id = selected.0 as u32;
    if command_id == 0 {
        return Ok(false);
    }

    let verb_offset = command_id.saturating_sub(1) as usize;
    let invoke = CMINVOKECOMMANDINFOEX {
        cbSize: size_of::<CMINVOKECOMMANDINFOEX>() as u32,
        fMask: CMIC_MASK_UNICODE | CMIC_MASK_PTINVOKE,
        hwnd,
        lpVerb: PCSTR(verb_offset as *const u8),
        lpVerbW: PCWSTR(verb_offset as *const u16),
        nShow: 1,
        ptInvoke: cursor,
        ..Default::default()
    };
    // SAFETY: invoke is a live struct borrowed for the call. The cast reads it as the base struct it begins with, and context_menu is live.
    unsafe {
        context_menu
            .InvokeCommand((&invoke as *const CMINVOKECOMMANDINFOEX).cast::<CMINVOKECOMMANDINFO>())
    }
    .map_err(|error| format!("Windows could not run that shell command: {error}"))?;

    Ok(true)
}

pub(super) fn show(paths: &[PathBuf]) -> Result<bool, FsError> {
    if paths.is_empty() {
        return Ok(false);
    }
    // SAFETY: GetForegroundWindow takes no pointers and returns a handle value, which is checked for null next.
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.0.is_null() {
        return Err("Could not find the Drift window for the shell menu".into());
    }
    let (context_menu, menu) = context_menu_for_paths(paths, hwnd)?;
    show_popup(context_menu, menu, hwnd)
}

pub(super) fn show_background(folder_path: &Path) -> Result<bool, FsError> {
    // SAFETY: GetForegroundWindow takes no pointers and returns a handle value, which is checked for null next.
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.0.is_null() {
        return Err("Could not find the Drift window for the shell menu".into());
    }
    let (context_menu, menu) = context_menu_for_folder(folder_path, hwnd)?;
    show_popup(context_menu, menu, hwnd)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
    use windows::Win32::UI::WindowsAndMessaging::GetDesktopWindow;

    /// Lists the shell menu for a fresh file, using the desktop window as the owner.
    /// Each command's icon is returned as PNG, and set DRIFT_SHELL_ICON_DUMP to a folder to
    /// write them there for inspection.
    fn flatten(
        commands: &[crate::fs::ShellContextCommand],
    ) -> Vec<&crate::fs::ShellContextCommand> {
        fn walk<'a>(
            commands: &'a [crate::fs::ShellContextCommand],
            out: &mut Vec<&'a crate::fs::ShellContextCommand>,
        ) {
            for command in commands {
                out.push(command);
                if let Some(children) = &command.children {
                    walk(children, out);
                }
            }
        }
        let mut out = Vec::new();
        walk(commands, &mut out);
        out
    }

    #[test]
    fn shell_menu_items_carry_the_icons_windows_draws() {
        struct Apartment;
        impl Drop for Apartment {
            fn drop(&mut self) {
                // SAFETY: This CoUninitialize balances the CoInitializeEx below on the same thread.
                unsafe { CoUninitialize() };
            }
        }
        // SAFETY: CoInitializeEx takes no pointers. Its result is checked by .ok(), and the guard only balances a success.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }
            .ok()
            .unwrap();
        let _apartment = Apartment;
        let root = crate::test_support::TestPath::new(
            std::env::temp_dir().join(format!("drift-shell-icons-{}", std::process::id())),
        );
        std::fs::create_dir_all(&root).unwrap();
        let file = root.join("sample.txt");
        std::fs::write(&file, "fixture").unwrap();

        // SAFETY: GetDesktopWindow takes no pointers and returns a handle that outlives the test.
        let owner = unsafe { GetDesktopWindow() };
        let (context_menu, menu) = context_menu_for_paths(std::slice::from_ref(&file), owner)
            .expect("shell menu for a text file");
        let mut commands = Vec::new();
        enumerate_menu(&context_menu, menu.0, "", 0, &mut commands);
        let all = flatten(&commands);
        let with_icon = all.iter().filter(|c| c.icon_png.is_some()).count();
        eprintln!("shell menu: {} items, {} with icons", all.len(), with_icon);
        if let Some(dump) = std::env::var_os("DRIFT_SHELL_ICON_DUMP") {
            let dump = PathBuf::from(dump);
            std::fs::create_dir_all(&dump).unwrap();
            for (index, command) in all.iter().enumerate() {
                if let Some(png) = &command.icon_png {
                    let name: String = command
                        .label
                        .chars()
                        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
                        .collect();
                    std::fs::write(dump.join(format!("{index:03}_{name}.png")), png).unwrap();
                }
            }
        }
        assert!(with_icon > 0, "no shell menu item carried an icon");
    }

    #[test]
    fn shell_parser_accepts_forward_slashes_and_extended_paths() {
        struct Apartment;
        impl Drop for Apartment {
            fn drop(&mut self) {
                // SAFETY: This CoUninitialize balances the CoInitializeEx in the test fixture on the same thread.
                unsafe { CoUninitialize() };
            }
        }
        // SAFETY: CoInitializeEx takes no pointers. Its result is checked by .ok(), and the guard only balances a success.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }
            .ok()
            .unwrap();
        let _apartment = Apartment;
        let root = crate::test_support::TestPath::new(
            std::env::temp_dir().join(format!("drift-shell-path-{}-日本語", std::process::id())),
        );
        std::fs::create_dir_all(&root).unwrap();
        let file = root.join("selected file.txt");
        std::fs::write(&file, "fixture").unwrap();
        let root = root.to_path_buf();
        for path in [&root, &file] {
            let forward_slashes = PathBuf::from(path.to_string_lossy().replace('\\', "/"));
            let extended = std::fs::canonicalize(path).unwrap();
            for spelling in [path, &forward_slashes, &extended] {
                let pidl = parse_shell_path(spelling).unwrap();
                assert!(!pidl.0.is_null());
            }
        }
    }
}

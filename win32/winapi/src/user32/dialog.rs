use runtime::Context;

use crate::{
    Ptr, stub,
    user32::{HINSTANCE, HWND},
};

/// IDOK: what a dialog's default (OK) button ends it with.
const IDOK: i32 = 1;

/// A modal dialog box isn't shown: dialogs here have no controls (see create_dialog), and a
/// dialog procedure that sets up its controls would fail without them. It reads as answered
/// with its default button, without its procedure running. Unreal Engine 1 games open one at
/// start after an unclean exit (closing or reloading the tab leaves the Running.ini that a
/// normal exit deletes: "safe mode?"): accepting it starts the game as usual.
fn dialog_box(template: String) -> i32 {
    log::warn!("DialogBox({template}): not shown; answered with the default button (IDOK)");
    IDOK
}

/// A template name: a string, or a resource number (MAKEINTRESOURCE).
fn template_name(ctx: &Context, p: u32, wide: bool) -> String {
    if p < 0x1_0000 {
        format!("#{p}")
    } else if wide {
        ctx.memory.read_wstr(p).to_string_lossy()
    } else {
        ctx.memory.read_str(p)
    }
}

#[win32_derive::dllexport]
pub fn DialogBoxParamA(
    ctx: &mut Context,
    _hInstance: HINSTANCE,
    lpTemplateName: Ptr<u8>,
    _hWndParent: HWND,
    _lpDialogFunc: Ptr<()>, /* DLGPROC */
    _dwInitParam: u32,
) -> i32 {
    dialog_box(template_name(ctx, lpTemplateName.addr, false))
}

#[win32_derive::dllexport]
pub fn DialogBoxParamW(
    ctx: &mut Context,
    _hInstance: HINSTANCE,
    lpTemplateName: Ptr<u16>, /* WSTR */
    _hWndParent: HWND,
    _lpDialogFunc: Ptr<()>, /* DLGPROC */
    _dwInitParam: u32,
) -> i32 {
    dialog_box(template_name(ctx, lpTemplateName.addr, true))
}

/// A dialog from a template in memory (Halo's error and EULA dialogs): not shown, as
/// DialogBoxParamA's.
#[win32_derive::dllexport]
pub fn DialogBoxIndirectParamA(
    _ctx: &mut Context,
    _hInstance: HINSTANCE,
    hDialogTemplate: u32,
    _hWndParent: HWND,
    _lpDialogFunc: Ptr<()>, /* DLGPROC */
    dwInitParam: u32,
) -> i32 {
    dialog_box(format!(
        "template at {hDialogTemplate:#x}, init param {dwInitParam:#x}"
    ))
}

/// A modeless dialog from a template in memory: none is created.
#[win32_derive::dllexport]
pub fn CreateDialogIndirectParamA(
    _ctx: &mut Context,
    _hInstance: HINSTANCE,
    lpTemplate: u32,
    _hWndParent: HWND,
    _lpDialogFunc: Ptr<()>, /* DLGPROC */
    _dwInitParam: u32,
) -> HWND {
    log::warn!("CreateDialogIndirectParamA(template at {lpTemplate:#x}): not created");
    HWND::null()
}

#[win32_derive::dllexport]
pub fn CheckDlgButton(
    _ctx: &mut Context,
    _hDlg: HWND,
    _nIDButton: i32,
    _uCheck: u32, /* DLG_BUTTON_CHECK_STATE */
) -> bool {
    false // no such control (see GetDlgItem)
}

#[win32_derive::dllexport]
pub fn EndDialog(_ctx: &mut Context, _hDlg: HWND, _nResult: i32) -> bool {
    // Modal dialogs aren't run (DialogBoxParamA), so there is no dialog loop to end.
    true
}

#[win32_derive::dllexport(stub)]
pub fn SendDlgItemMessageA(
    _ctx: &mut Context,
    _hDlg: HWND,
    _nIDDlgItem: i32,
    _Msg: u32,
    _wParam: u32,
    _lParam: u32,
) -> u32 {
    crate::stub!(0)
}

#[win32_derive::dllexport]
pub fn IsDlgButtonChecked(_ctx: &mut Context, _hDlg: HWND, _nIDButton: i32) -> u32 {
    0 // BST_UNCHECKED: no such control
}

#[win32_derive::dllexport(stub)]
pub fn GetDlgItem(_ctx: &mut Context, _hDlg: HWND, _nIDDlgItem: i32) -> HWND {
    // Dialog boxes are stubbed out (see DialogBoxParamA), so there are no
    // controls to find.
    stub!(HWND::null())
}

#[win32_derive::dllexport]
pub fn GetDlgItemInt(
    ctx: &mut Context,
    _hDlg: HWND,
    _nIDDlgItem: i32,
    lpTranslated: Ptr<u32>,
    _bSigned: bool,
) -> u32 {
    // No such control: nothing translated.
    if lpTranslated.addr != 0 {
        lpTranslated.write(&mut ctx.memory, 0);
    }
    0
}

#[win32_derive::dllexport]
pub fn GetDlgItemTextW(
    ctx: &mut Context,
    _hDlg: HWND,
    _nIDDlgItem: i32,
    lpString: Ptr<u16>, /* WSTR */
    cchMax: i32,
) -> u32 {
    // No such control: an empty string.
    if cchMax > 0 && lpString.addr != 0 {
        lpString.write(&mut ctx.memory, 0);
    }
    0
}

#[win32_derive::dllexport]
pub fn SetDlgItemInt(
    _ctx: &mut Context,
    _hDlg: HWND,
    _nIDDlgItem: i32,
    _uValue: u32,
    _bSigned: bool,
) -> bool {
    false // no such control
}

#[win32_derive::dllexport]
pub fn SetDlgItemTextW(
    _ctx: &mut Context,
    _hDlg: HWND,
    _nIDDlgItem: i32,
    _lpString: Ptr<u16>, /* WSTR */
) -> bool {
    false // no such control
}

#[win32_derive::dllexport]
pub fn CreateDialogParamA(
    ctx: &mut Context,
    _hInstance: HINSTANCE,
    _lpTemplateName: u32,
    hWndParent: HWND,
    lpDialogFunc: u32, /* DLGPROC */
    dwInitParam: u32,
) -> HWND {
    super::create_dialog(ctx, hWndParent.to_raw(), lpDialogFunc, dwInitParam)
}

#[win32_derive::dllexport]
pub fn CreateDialogParamW(
    ctx: &mut Context,
    _hInstance: HINSTANCE,
    _lpTemplateName: u32,
    hWndParent: HWND,
    lpDialogFunc: u32, /* DLGPROC */
    dwInitParam: u32,
) -> HWND {
    super::create_dialog(ctx, hWndParent.to_raw(), lpDialogFunc, dwInitParam)
}

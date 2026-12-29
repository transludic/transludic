//! The exports whose values are pointer-sized (issue 3526): WPARAM, LPARAM, LRESULT and the data
//! of a callback reach a 64-bit program's procedures, hooks and queue whole. A 32-bit caller's
//! values are zero-extended on the way in and cut on the way out. The plain u32 functions of the
//! same names, beside the code each belongs to, are what code inside winapi calls.
//! Rows: testdata/user32_64_values.w64.wine.txt.

use runtime::{Cont, Context};

use crate::{
    Ptr,
    dllexport::{Iptr, Uptr},
    gdi32::HDC,
};

use super::{
    HINSTANCE, HMENU, HWND, MSG, WM,
    message::{
        char_wide, char_wparam_a_to_w, log_edit_text, notify_a_wparam, post_thread_message,
        post_window_message, send_notify_message,
    },
    sent::send_message_callback,
    window::{CW, create_window_export},
    wnd::{
        get_prop, remove_prop, send_kind, send_message_timeout_kind, send_message_wide, set_prop,
    },
};

/// Call a window procedure of the program (or anything of its shape, four arguments) with the
/// whole of `w` and `l`. The result: rax, or a 32-bit procedure's eax extended with its sign, so
/// -1 reads the same from both.
pub(crate) fn call_window(ctx: &mut Context, f: Cont, hwnd: u32, msg: u32, w: u64, l: u64) -> u64 {
    #[cfg(feature = "x64")]
    if ctx.cpu.long_mode() {
        ctx.call_x64(f, &[crate::guest::handle64(hwnd), u64::from(msg), w, l]);
        return ctx.cpu64.regs.rax;
    }
    i64::from(ctx.call_guest(f, &[hwnd, msg, w as u32, l as u32]) as i32) as u64
}

/// Call a callback of the program with whole arguments: a 64-bit program gets them as they are,
/// a 32-bit one their low halves. The result is rax, or eax; a BOOL is its low 32 bits.
pub(crate) fn call_whole<const N: usize>(ctx: &mut Context, f: Cont, args: [u64; N]) -> u64 {
    #[cfg(feature = "x64")]
    if ctx.cpu.long_mode() {
        ctx.call_x64(f, &args);
        return ctx.cpu64.regs.rax;
    }
    u64::from(ctx.call_guest(f, &args.map(|a| a as u32)))
}

/// The result of a procedure of ours, which has 32 bits, as a 64-bit caller reads it: the top
/// page is negative (LB_ERR, a pseudo-handle), the rest zero-extended, as an export's u32 result.
pub(crate) fn builtin_result(r: u32) -> u64 {
    if r >= 0xffff_f000 {
        i64::from(r as i32) as u64
    } else {
        r.into()
    }
}

/// Whether `msg`'s lParam is an address DefWindowProc reads or writes.
fn lparam_is_address(msg: u32) -> bool {
    // WM_SETTEXT, WM_GETTEXT, WM_GETMINMAXINFO, WM_WINDOWPOSCHANGING, WM_WINDOWPOSCHANGED,
    // WM_HELP, WM_NCCREATE, WM_NCCALCSIZE.
    matches!(msg, 0x0c | 0x0d | 0x24 | 0x46 | 0x47 | 0x53 | 0x81 | 0x83)
}

/// DefWindowProcA or W (`wide`) with a 64-bit program's values. What it does with a message's
/// parameters takes their low halves (they are handles, numbers and addresses below 4 GB); an
/// address above 4 GB isn't the program's memory, and nothing is done.
pub(crate) fn def_window_proc(
    ctx: &mut Context,
    hwnd: HWND,
    msg: Result<WM, u32>,
    w: u64,
    l: u64,
    wide: bool,
) -> u64 {
    let raw = match &msg {
        Ok(known) => *known as u32,
        Err(raw) => *raw,
    };
    if l > u64::from(u32::MAX) && lparam_is_address(raw) {
        log::warn!("DefWindowProc({raw:#x}): lParam {l:#x} isn't the program's memory");
        return 0;
    }
    let (w, l) = (w as u32, l as u32);
    builtin_result(if wide {
        super::window::DefWindowProcW(ctx, hwnd, msg, w, l)
    } else {
        super::window::DefWindowProcA(ctx, hwnd, msg, w, l)
    })
}

// Wine: dlls/user32/message.c SendMessageA (the message to the window procedure, its result)
#[win32_derive::dllexport(nolock)]
pub fn SendMessageA(ctx: &mut Context, hWnd: HWND, Msg: u32, wParam: Uptr, lParam: Uptr) -> Uptr {
    log_edit_text(ctx, Msg, lParam.0);
    Uptr(send_kind(false, || {
        send_message_wide(ctx, hWnd.to_raw(), Msg, wParam.0, lParam.0)
    }))
}

// Wine: dlls/user32/message.c SendMessageW (the message to the window procedure, its result)
#[win32_derive::dllexport(nolock)]
pub fn SendMessageW(ctx: &mut Context, hWnd: HWND, Msg: u32, wParam: Uptr, lParam: Uptr) -> Uptr {
    Uptr(send_kind(true, || {
        send_message_wide(ctx, hWnd.to_raw(), Msg, wParam.0, lParam.0)
    }))
}

// Wine: dlls/user32/message.c SendMessageTimeoutA
#[win32_derive::dllexport(nolock)]
pub fn SendMessageTimeoutA(
    ctx: &mut Context,
    hWnd: HWND,
    Msg: u32,
    wParam: Uptr,
    lParam: Uptr,
    fuFlags: u32,
    uTimeout: u32,
    lpdwResult: u32,
) -> u32 {
    let (w, l) = (wParam.0, lParam.0);
    send_message_timeout_kind(ctx, hWnd, Msg, w, l, fuFlags, uTimeout, lpdwResult, false)
}

// Wine: dlls/user32/message.c SendMessageTimeoutW
#[win32_derive::dllexport(nolock)]
pub fn SendMessageTimeoutW(
    ctx: &mut Context,
    hWnd: HWND,
    Msg: u32,
    wParam: Uptr,
    lParam: Uptr,
    fuFlags: u32,
    uTimeout: u32,
    lpdwResult: u32,
) -> u32 {
    let (w, l) = (wParam.0, lParam.0);
    send_message_timeout_kind(ctx, hWnd, Msg, w, l, fuFlags, uTimeout, lpdwResult, true)
}

// Wine: dlls/user32/message.c SendMessageCallbackA (win32u send_message_callback)
#[win32_derive::dllexport(nolock)]
pub fn SendMessageCallbackA(
    ctx: &mut Context,
    hWnd: HWND,
    Msg: u32,
    wParam: Uptr,
    lParam: Uptr,
    lpResultCallBack: Uptr,
    dwData: Uptr,
) -> bool {
    // (A callback above 4 GB is no code of the program's: refused.)
    let Ok(callback) = u32::try_from(lpResultCallBack.0) else {
        log::warn!(
            "SendMessageCallbackA: no callback at {:#x}",
            lpResultCallBack.0
        );
        crate::kernel32::set_last_error(87); // ERROR_INVALID_PARAMETER
        return false;
    };
    let (w, l) = (wParam.0, lParam.0);
    send_message_callback(ctx, hWnd.to_raw(), Msg, w, l, callback, dwData.0, false)
}

// Wine: dlls/user32/message.c SendMessageCallbackW (win32u send_message_callback)
#[win32_derive::dllexport(nolock)]
pub fn SendMessageCallbackW(
    ctx: &mut Context,
    hWnd: HWND,
    Msg: u32,
    wParam: Uptr,
    lParam: Uptr,
    lpResultCallBack: Uptr,
    dwData: Uptr,
) -> bool {
    // (A callback above 4 GB is no code of the program's: refused.)
    let Ok(callback) = u32::try_from(lpResultCallBack.0) else {
        log::warn!(
            "SendMessageCallbackW: no callback at {:#x}",
            lpResultCallBack.0
        );
        crate::kernel32::set_last_error(87); // ERROR_INVALID_PARAMETER
        return false;
    };
    let (w, l) = (wParam.0, lParam.0);
    send_message_callback(ctx, hWnd.to_raw(), Msg, w, l, callback, dwData.0, true)
}

// Wine: dlls/user32/message.c ReplyMessage -> NtUserReplyMessage
#[win32_derive::dllexport(nolock)]
pub fn ReplyMessage(ctx: &mut Context, lResult: Uptr) -> bool {
    let _ = ctx;
    super::sent::reply_message(lResult.0)
}

// Wine: dlls/user32/message.c SendNotifyMessageW -> NtUserSendNotifyMessage
#[win32_derive::dllexport(nolock)]
pub fn SendNotifyMessageW(
    ctx: &mut Context,
    hWnd: HWND,
    Msg: u32,
    wParam: Uptr,
    lParam: Uptr,
) -> bool {
    send_notify_message(ctx, hWnd, Msg, wParam.0, lParam.0, true)
}

// Wine: dlls/user32/message.c SendNotifyMessageA (map_wparam_AtoW)
#[win32_derive::dllexport(nolock)]
pub fn SendNotifyMessageA(
    ctx: &mut Context,
    hWnd: HWND,
    Msg: u32,
    wParam: Uptr,
    lParam: Uptr,
) -> bool {
    let w = notify_a_wparam(hWnd, Msg, wParam.0);
    send_notify_message(ctx, hWnd, Msg, w, lParam.0, false)
}

// Wine: dlls/win32u/message.c NtUserPostMessage
#[win32_derive::dllexport(nolock)]
pub fn PostMessageW(ctx: &mut Context, hWnd: HWND, Msg: u32, wParam: Uptr, lParam: Uptr) -> bool {
    post_window_message(ctx, hWnd, Msg, wParam.0, lParam.0)
}

// Wine: dlls/user32/message.c PostMessageA (map_wparam_AtoW: queued in Unicode)
#[win32_derive::dllexport(nolock)]
pub fn PostMessageA(ctx: &mut Context, hWnd: HWND, Msg: u32, wParam: Uptr, lParam: Uptr) -> bool {
    let w = char_wide(Msg, wParam.0, char_wparam_a_to_w);
    post_window_message(ctx, hWnd, Msg, w, lParam.0)
}

// Wine: dlls/win32u/message.c NtUserPostThreadMessage
#[win32_derive::dllexport(nolock)]
pub fn PostThreadMessageW(
    ctx: &mut Context,
    idThread: u32,
    Msg: u32,
    wParam: Uptr,
    lParam: Uptr,
) -> bool {
    let _ = ctx;
    post_thread_message(idThread, Msg, wParam.0, lParam.0)
}

// Wine: dlls/user32/message.c PostThreadMessageA (map_wparam_AtoW, then the W post)
#[win32_derive::dllexport(nolock)]
pub fn PostThreadMessageA(
    ctx: &mut Context,
    idThread: u32,
    Msg: u32,
    wParam: Uptr,
    lParam: Uptr,
) -> bool {
    let _ = ctx;
    let w = char_wide(Msg, wParam.0, char_wparam_a_to_w);
    post_thread_message(idThread, Msg, w, lParam.0)
}

// Wine: dlls/user32/message.c DispatchMessageA
#[win32_derive::dllexport(nolock)]
pub fn DispatchMessageA(ctx: &mut Context, lpMsg: Ptr<MSG>) -> Uptr {
    Uptr(super::message::dispatch_message(ctx, lpMsg, false))
}

// Wine: dlls/user32/message.c DispatchMessageW
#[win32_derive::dllexport(nolock)]
pub fn DispatchMessageW(ctx: &mut Context, lpMsg: Ptr<MSG>) -> Uptr {
    Uptr(super::message::dispatch_message(ctx, lpMsg, true))
}

// Wine: dlls/user32/defwnd.c DefWindowProcA
#[win32_derive::dllexport(nolock)]
pub fn DefWindowProcA(
    ctx: &mut Context,
    hWnd: HWND,
    msg: Result<WM, u32>,
    wParam: Uptr,
    lParam: Uptr,
) -> Uptr {
    Uptr(def_window_proc(ctx, hWnd, msg, wParam.0, lParam.0, false))
}

// Wine: dlls/user32/defwnd.c DefWindowProcW
#[win32_derive::dllexport(nolock)]
pub fn DefWindowProcW(
    ctx: &mut Context,
    hWnd: HWND,
    msg: Result<WM, u32>,
    wParam: Uptr,
    lParam: Uptr,
) -> Uptr {
    Uptr(def_window_proc(ctx, hWnd, msg, wParam.0, lParam.0, true))
}

// Wine: dlls/user32/winproc.c CallWindowProcA
#[win32_derive::dllexport(nolock)]
pub fn CallWindowProcA(
    ctx: &mut Context,
    lpPrevWndFunc: Uptr,
    hWnd: HWND,
    Msg: u32,
    wParam: Uptr,
    lParam: Uptr,
) -> Uptr {
    let (w, l) = (wParam.0, lParam.0);
    Uptr(super::wnd::call_window_proc(
        ctx,
        lpPrevWndFunc.0,
        hWnd,
        Msg,
        w,
        l,
    ))
}

// Wine: dlls/user32/winproc.c CallWindowProcW
#[win32_derive::dllexport(nolock)]
pub fn CallWindowProcW(
    ctx: &mut Context,
    lpPrevWndFunc: Uptr,
    hWnd: HWND,
    Msg: u32,
    wParam: Uptr,
    lParam: Uptr,
) -> Uptr {
    let (w, l) = (wParam.0, lParam.0);
    Uptr(super::wnd::call_window_proc(
        ctx,
        lpPrevWndFunc.0,
        hWnd,
        Msg,
        w,
        l,
    ))
}

// Wine: dlls/win32u/hook.c NtUserCallNextHookEx (the handle passed is ignored)
#[win32_derive::dllexport(nolock)]
pub fn CallNextHookEx(
    ctx: &mut Context,
    _hhk: Uptr,
    nCode: i32,
    wParam: Uptr,
    lParam: Uptr,
) -> Uptr {
    Uptr(super::hooks::call_next_wide(ctx, nCode, wParam.0, lParam.0))
}

// Wine: dlls/user32/message.c BroadcastSystemMessageA
#[win32_derive::dllexport(nolock)]
pub fn BroadcastSystemMessageA(
    ctx: &mut Context,
    flags: u32,
    lpdwRecipients: u32,
    uiMessage: u32,
    wParam: Uptr,
    lParam: Uptr,
) -> i32 {
    let (w, l) = (wParam.0, lParam.0);
    super::broadcast::broadcast(ctx, flags, lpdwRecipients, uiMessage, w, l, false)
}

// Wine: dlls/user32/message.c BroadcastSystemMessageW
#[win32_derive::dllexport(nolock)]
pub fn BroadcastSystemMessageW(
    ctx: &mut Context,
    flags: u32,
    lpdwRecipients: u32,
    uiMessage: u32,
    wParam: Uptr,
    lParam: Uptr,
) -> i32 {
    let (w, l) = (wParam.0, lParam.0);
    super::broadcast::broadcast(ctx, flags, lpdwRecipients, uiMessage, w, l, true)
}

// Wine: dlls/user32/message.c BroadcastSystemMessageExA
#[win32_derive::dllexport(nolock)]
pub fn BroadcastSystemMessageExA(
    ctx: &mut Context,
    flags: u32,
    lpdwRecipients: u32,
    uiMessage: u32,
    wParam: Uptr,
    lParam: Uptr,
    pbsmInfo: u32,
) -> i32 {
    super::broadcast::info_not_filled(flags, pbsmInfo);
    let (w, l) = (wParam.0, lParam.0);
    super::broadcast::broadcast(ctx, flags, lpdwRecipients, uiMessage, w, l, false)
}

// Wine: dlls/user32/message.c BroadcastSystemMessageExW
#[win32_derive::dllexport(nolock)]
pub fn BroadcastSystemMessageExW(
    ctx: &mut Context,
    flags: u32,
    lpdwRecipients: u32,
    uiMessage: u32,
    wParam: Uptr,
    lParam: Uptr,
    pbsmInfo: u32,
) -> i32 {
    super::broadcast::info_not_filled(flags, pbsmInfo);
    let (w, l) = (wParam.0, lParam.0);
    super::broadcast::broadcast(ctx, flags, lpdwRecipients, uiMessage, w, l, true)
}

// Wine: dlls/user32/win.c CreateWindowExA (WIN_CreateWindowEx, NtUserCreateWindowEx)
#[win32_derive::dllexport(nolock)]
pub fn CreateWindowExA(
    ctx: &mut Context,
    dwExStyle: u32,
    lpClassName: u32,
    lpWindowName: u32,
    dwStyle: u32,
    X: i32,
    Y: i32,
    nWidth: CW,
    nHeight: CW,
    hWndParent: HWND,
    hMenu: Uptr,
    hInstance: u32,
    lpParam: Uptr,
) -> HWND {
    create_window_export(
        ctx,
        dwExStyle,
        lpClassName,
        lpWindowName,
        dwStyle,
        X,
        Y,
        nWidth,
        nHeight,
        hWndParent,
        hMenu.0,
        hInstance,
        lpParam.0,
        false,
    )
}

// Wine: dlls/user32/win.c CreateWindowExW (WIN_CreateWindowEx, NtUserCreateWindowEx)
#[win32_derive::dllexport(nolock)]
pub fn CreateWindowExW(
    ctx: &mut Context,
    dwExStyle: u32,
    lpClassName: u32,
    lpWindowName: u32,
    dwStyle: u32,
    X: i32,
    Y: i32,
    nWidth: CW,
    nHeight: CW,
    hWndParent: HWND,
    hMenu: Uptr,
    hInstance: u32,
    lpParam: Uptr,
) -> HWND {
    create_window_export(
        ctx,
        dwExStyle,
        lpClassName,
        lpWindowName,
        dwStyle,
        X,
        Y,
        nWidth,
        nHeight,
        hWndParent,
        hMenu.0,
        hInstance,
        lpParam.0,
        true,
    )
}

// Wine: dlls/user32/property.c SetPropA
#[win32_derive::dllexport(nolock)]
pub fn SetPropA(ctx: &mut Context, hWnd: HWND, lpString: u32, hData: Uptr) -> bool {
    set_prop(ctx, hWnd, lpString, hData.0, false)
}

// Wine: dlls/user32/property.c GetPropA
#[win32_derive::dllexport(nolock)]
pub fn GetPropA(ctx: &mut Context, hWnd: HWND, lpString: u32) -> Uptr {
    Uptr(get_prop(ctx, hWnd, lpString, false))
}

// Wine: dlls/user32/property.c RemovePropA
#[win32_derive::dllexport(nolock)]
pub fn RemovePropA(ctx: &mut Context, hWnd: HWND, lpString: u32) -> Uptr {
    Uptr(remove_prop(ctx, hWnd, lpString, false))
}

// Wine: dlls/user32/property.c SetPropW
#[win32_derive::dllexport(nolock)]
pub fn SetPropW(ctx: &mut Context, hWnd: HWND, lpString: u32, hData: Uptr) -> bool {
    set_prop(ctx, hWnd, lpString, hData.0, true)
}

// Wine: dlls/user32/property.c GetPropW
#[win32_derive::dllexport(nolock)]
pub fn GetPropW(ctx: &mut Context, hWnd: HWND, lpString: u32) -> Uptr {
    Uptr(get_prop(ctx, hWnd, lpString, true))
}

// Wine: dlls/user32/property.c RemovePropW
#[win32_derive::dllexport(nolock)]
pub fn RemovePropW(ctx: &mut Context, hWnd: HWND, lpString: u32) -> Uptr {
    Uptr(remove_prop(ctx, hWnd, lpString, true))
}

// Wine: dlls/user32/defdlg.c DefDlgProcA (USER_DefDlgProcA)
#[win32_derive::dllexport(nolock)]
pub fn DefDlgProcA(ctx: &mut Context, hDlg: HWND, Msg: u32, wParam: Uptr, lParam: Uptr) -> Uptr {
    Uptr(super::dialog::def_dlg_proc_wide(
        ctx,
        hDlg.to_raw(),
        Msg,
        wParam.0,
        lParam.0,
        false,
    ))
}

// Wine: dlls/user32/defdlg.c DefDlgProcW (USER_DefDlgProcW)
#[win32_derive::dllexport(nolock)]
pub fn DefDlgProcW(ctx: &mut Context, hDlg: HWND, Msg: u32, wParam: Uptr, lParam: Uptr) -> Uptr {
    Uptr(super::dialog::def_dlg_proc_wide(
        ctx,
        hDlg.to_raw(),
        Msg,
        wParam.0,
        lParam.0,
        true,
    ))
}

// Wine: dlls/user32/dialog.c EndDialog
#[win32_derive::dllexport(nolock)]
pub fn EndDialog(ctx: &mut Context, hDlg: HWND, nResult: Iptr) -> bool {
    super::dialog::end_dialog(ctx, hDlg, nResult.0)
}

// Wine: dlls/user32/dialog.c DialogBoxParamA
#[win32_derive::dllexport(nolock)]
pub fn DialogBoxParamA(
    ctx: &mut Context,
    hInstance: HINSTANCE,
    lpTemplateName: Ptr<u8>,
    hWndParent: HWND,
    lpDialogFunc: Ptr<()>, /* DLGPROC */
    dwInitParam: Iptr,
) -> Iptr {
    Iptr(super::dialog::dialog_box_param(
        ctx,
        hInstance,
        lpTemplateName.addr,
        hWndParent,
        lpDialogFunc.addr,
        dwInitParam.0 as u64,
        false,
    ))
}

// Wine: dlls/user32/dialog.c DialogBoxParamW
#[win32_derive::dllexport(nolock)]
pub fn DialogBoxParamW(
    ctx: &mut Context,
    hInstance: HINSTANCE,
    lpTemplateName: Ptr<u16>, /* WSTR */
    hWndParent: HWND,
    lpDialogFunc: Ptr<()>, /* DLGPROC */
    dwInitParam: Iptr,
) -> Iptr {
    Iptr(super::dialog::dialog_box_param(
        ctx,
        hInstance,
        lpTemplateName.addr,
        hWndParent,
        lpDialogFunc.addr,
        dwInitParam.0 as u64,
        true,
    ))
}

// Wine: dlls/user32/dialog.c DialogBoxIndirectParamA
#[win32_derive::dllexport(nolock)]
pub fn DialogBoxIndirectParamA(
    ctx: &mut Context,
    hInstance: HINSTANCE,
    hDialogTemplate: u32,
    hWndParent: HWND,
    lpDialogFunc: Ptr<()>, /* DLGPROC */
    dwInitParam: Iptr,
) -> Iptr {
    Iptr(super::dialog::dialog_box_indirect_param(
        ctx,
        hInstance,
        hDialogTemplate,
        hWndParent,
        lpDialogFunc.addr,
        dwInitParam.0 as u64,
    ))
}

// Wine: dlls/user32/dialog.c CreateDialogIndirectParamA (DIALOG_CreateIndirect)
#[win32_derive::dllexport(nolock)]
pub fn CreateDialogIndirectParamA(
    ctx: &mut Context,
    hInstance: HINSTANCE,
    lpTemplate: u32,
    hWndParent: HWND,
    lpDialogFunc: Ptr<()>, /* DLGPROC */
    dwInitParam: Iptr,
) -> HWND {
    super::dialog::create_dialog_indirect_param(
        ctx,
        hInstance,
        lpTemplate,
        hWndParent,
        lpDialogFunc.addr,
        dwInitParam.0 as u64,
        false,
    )
}

// Wine: dlls/user32/dialog.c CreateDialogIndirectParamW (DIALOG_CreateIndirect)
#[win32_derive::dllexport]
pub fn CreateDialogIndirectParamW(
    ctx: &mut Context,
    hInstance: HINSTANCE,
    lpTemplate: u32,
    hWndParent: HWND,
    lpDialogFunc: Ptr<()>, /* DLGPROC */
    dwInitParam: Iptr,
) -> HWND {
    super::dialog::create_dialog_indirect_param(
        ctx,
        hInstance,
        lpTemplate,
        hWndParent,
        lpDialogFunc.addr,
        dwInitParam.0 as u64,
        true,
    )
}

// Wine: dlls/user32/dialog.c CreateDialogParamA (DIALOG_CreateIndirect of the template)
#[win32_derive::dllexport(nolock)]
pub fn CreateDialogParamA(
    ctx: &mut Context,
    hInstance: HINSTANCE,
    lpTemplateName: u32,
    hWndParent: HWND,
    lpDialogFunc: u32, /* DLGPROC */
    dwInitParam: Iptr,
) -> HWND {
    super::dialog::create_dialog_param(
        ctx,
        hInstance,
        lpTemplateName,
        hWndParent,
        lpDialogFunc,
        dwInitParam.0 as u64,
        false,
    )
}

// Wine: dlls/user32/dialog.c CreateDialogParamW (DIALOG_CreateIndirect of the template)
#[win32_derive::dllexport(nolock)]
pub fn CreateDialogParamW(
    ctx: &mut Context,
    hInstance: HINSTANCE,
    lpTemplateName: u32,
    hWndParent: HWND,
    lpDialogFunc: u32, /* DLGPROC */
    dwInitParam: Iptr,
) -> HWND {
    super::dialog::create_dialog_param(
        ctx,
        hInstance,
        lpTemplateName,
        hWndParent,
        lpDialogFunc,
        dwInitParam.0 as u64,
        true,
    )
}

// Wine: dlls/win32u/dce.c NtUserBeginPaint
#[win32_derive::dllexport(nolock)]
pub fn BeginPaint(ctx: &mut Context, hWnd: HWND, lpPaint: u32) -> HDC {
    if ctx.cpu.long_mode() {
        super::window::begin_paint64(ctx, hWnd, lpPaint)
    } else {
        super::window::BeginPaint(ctx, hWnd, Ptr::new(lpPaint))
    }
}

/// lpNewItem of AppendMenu, InsertMenu and ModifyMenu, of which the menu keeps 32 bits; with
/// MF_OWNERDRAW it is the item's data, a pointer-sized value of the program's.
fn menu_new_item(ctx: &Context, flags: u32, item: Uptr) -> u32 {
    const MF_OWNERDRAW: u32 = 0x100;
    if flags & MF_OWNERDRAW != 0 && ctx.cpu.long_mode() && item.0 > u64::from(u32::MAX) {
        crate::faked::faked!(
            "user32",
            "menu item data is the low 32 bits of a 64-bit program's value"
        );
    }
    item.low()
}

// Wine: dlls/user32/menu.c InsertMenuA
#[win32_derive::dllexport(nolock)]
pub fn InsertMenuA(
    ctx: &mut Context,
    hMenu: HMENU,
    uPosition: u32,
    uFlags: u32,
    uIDNewItem: u32,
    lpNewItem: Uptr,
) -> bool {
    let item = menu_new_item(ctx, uFlags, lpNewItem);
    super::menu::InsertMenuA(ctx, hMenu, uPosition, uFlags, uIDNewItem, item)
}

// Wine: dlls/user32/menu.c ModifyMenuA
#[win32_derive::dllexport(nolock)]
pub fn ModifyMenuA(
    ctx: &mut Context,
    hMenu: HMENU,
    uPosition: u32,
    uFlags: u32,
    uIDNewItem: u32,
    lpNewItem: Uptr,
) -> bool {
    let item = menu_new_item(ctx, uFlags, lpNewItem);
    super::menu::ModifyMenuA(ctx, hMenu, uPosition, uFlags, uIDNewItem, item)
}

// Wine: dlls/user32/menu.c AppendMenuA
#[win32_derive::dllexport(nolock)]
pub fn AppendMenuA(
    ctx: &mut Context,
    hMenu: HMENU,
    uFlags: u32,
    uIDNewItem: u32,
    lpNewItem: Uptr,
) -> bool {
    let item = menu_new_item(ctx, uFlags, lpNewItem);
    super::menu::AppendMenuA(ctx, hMenu, uFlags, uIDNewItem, item)
}

// Wine: dlls/user32/menu.c InsertMenuW
#[win32_derive::dllexport(nolock)]
pub fn InsertMenuW(
    ctx: &mut Context,
    hMenu: HMENU,
    uPosition: u32,
    uFlags: u32,
    uIDNewItem: u32,
    lpNewItem: Uptr,
) -> bool {
    let item = menu_new_item(ctx, uFlags, lpNewItem);
    super::menu::InsertMenuW(ctx, hMenu, uPosition, uFlags, uIDNewItem, item)
}

// Wine: dlls/user32/menu.c ModifyMenuW
#[win32_derive::dllexport(nolock)]
pub fn ModifyMenuW(
    ctx: &mut Context,
    hMenu: HMENU,
    uPosition: u32,
    uFlags: u32,
    uIDNewItem: u32,
    lpNewItem: Uptr,
) -> bool {
    let item = menu_new_item(ctx, uFlags, lpNewItem);
    super::menu::ModifyMenuW(ctx, hMenu, uPosition, uFlags, uIDNewItem, item)
}

// Wine: dlls/user32/menu.c AppendMenuW
#[win32_derive::dllexport(nolock)]
pub fn AppendMenuW(
    ctx: &mut Context,
    hMenu: HMENU,
    uFlags: u32,
    uIDNewItem: u32,
    lpNewItem: Uptr,
) -> bool {
    let item = menu_new_item(ctx, uFlags, lpNewItem);
    super::menu::AppendMenuW(ctx, hMenu, uFlags, uIDNewItem, item)
}

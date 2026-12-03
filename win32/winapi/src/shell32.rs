use runtime::Context;

use crate::user32::{HICON, HWND};

#[win32_derive::dllexport]
pub fn ShellAboutW(
    _ctx: &mut Context,
    _hWnd: HWND,
    _szApp: u32,        /* WSTR */
    _szOtherStuff: u32, /* WSTR */
    _hIcon: HICON,
) -> i32 {
    todo!()
}

/// Opening documents and URLs (a web page from a menu, say) in other programs: there are none.
/// Values up to 32 are errors; 2 is SE_ERR_FNF.
#[win32_derive::dllexport]
pub fn ShellExecuteA(
    ctx: &mut Context,
    _hwnd: HWND,
    _lpOperation: u32,
    lpFile: u32,
    _lpParameters: u32,
    _lpDirectory: u32,
    _nShowCmd: i32,
) -> u32 {
    let file = if lpFile == 0 {
        String::new()
    } else {
        ctx.memory.read_str(lpFile)
    };
    log::warn!("ShellExecute({file:?}): no other programs");
    2
}

#[win32_derive::dllexport]
pub fn ShellExecuteW(
    ctx: &mut Context,
    _hwnd: HWND,
    _lpOperation: u32,
    lpFile: u32,
    _lpParameters: u32,
    _lpDirectory: u32,
    _nShowCmd: i32,
) -> u32 {
    let file = if lpFile == 0 {
        String::new()
    } else {
        ctx.memory.read_wstr(lpFile).to_string_lossy()
    };
    log::warn!("ShellExecute({file:?}): no other programs");
    2
}

/// There is no taskbar notification area.
#[win32_derive::dllexport]
pub fn Shell_NotifyIconA(_ctx: &mut Context, _dwMessage: u32, _lpData: u32) -> bool {
    false
}

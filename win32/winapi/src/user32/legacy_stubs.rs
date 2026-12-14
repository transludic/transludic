// provenance-begin: wine-data/fact dlls/user32/user32.spec (export names, argument counts) (borderline: see plans/PROVENANCE_INVENTORY.md)
//! user32 functions only id Tech 4's statically linked MFC tools reach (menus, scroll bars, DDE,
//! help): reported and failed (or succeeded where doing nothing is right). Prey's engine imports
//! them; the game never opens the tools.

use runtime::Context;

#[win32_derive::dllexport]
pub fn CloseWindow(_ctx: &mut Context, a0: u32) -> u32 {
    crate::unimplemented_call!("user32!CloseWindow", 0x1u32, a0)
}

#[win32_derive::dllexport]
pub fn GetCaretPos(_ctx: &mut Context, a0: u32) -> u32 {
    crate::unimplemented_call!("user32!GetCaretPos", 0x0u32, a0)
}

// Wine: dlls/win32u/dce.c NtUserGetDCEx: DCX_WINDOW (1) is the window's DC (GetWindowDC),
// otherwise its client area's (GetDC). The clip region and the other DCX_ flags aren't
// applied (faked).
#[win32_derive::dllexport]
pub fn GetDCEx(ctx: &mut Context, hWnd: super::HWND, hrgnClip: u32, flags: u32) -> u32 {
    const DCX_WINDOW: u32 = 0x1;
    if hrgnClip != 0 || flags & !(DCX_WINDOW | 0x2 | 0x10_0000) != 0 {
        crate::faked::faked!(
            "user32",
            "GetDCEx: the clip region and DCX_ flags other than DCX_WINDOW/DCX_CACHE are ignored"
        );
    }
    if flags & DCX_WINDOW != 0 {
        super::GetWindowDC(ctx, hWnd).to_raw()
    } else {
        super::GetDC(ctx, hWnd).to_raw()
    }
}

// Wine: dlls/win32u/window.c NtUserSetWindowPlacement (not implemented here: unimplemented_call reports it)
#[win32_derive::dllexport]
pub fn SetWindowPlacement(_ctx: &mut Context, a0: u32, a1: u32) -> u32 {
    crate::unimplemented_call!("user32!SetWindowPlacement", 0x1u32, a0, a1)
}
// provenance-end

//! GetWindowInfo (Crysis imports it), from the queries user32 already answers: the window and
//! client rects on the screen, the styles, the active caption, the class atom.
// provenance-default: wine-informed (fields as Wine's win32u get_window_info fills them)

use super::HWND;
use crate::Ptr;
use runtime::Context;

const ERROR_INVALID_WINDOW_HANDLE: u32 = 1400;
const GWL_STYLE: i32 = -16;
const GWL_EXSTYLE: i32 = -20;
const GCW_ATOM: i32 = -32;
const WS_ACTIVECAPTION: u32 = 1;
/// sizeof(WINDOWINFO).
const SIZEOF_WINDOWINFO: usize = 60;

/// GetWindowInfo: fills WINDOWINFO (cbSize isn't checked or written, as Wine's). FALSE for a
/// NULL `pwi`, and with ERROR_INVALID_WINDOW_HANDLE for a handle that isn't a window.
// Wine: dlls/user32/win.c GetWindowInfo -> dlls/win32u/window.c get_window_info (rects in screen
// coordinates; dwWindowStatus WS_ACTIVECAPTION for the active window; cxWindowBorders
// client.left - window.left, cyWindowBorders window.bottom - client.bottom; the class atom;
// wCreatorVersion 0x0400)
#[win32_derive::dllexport]
pub fn GetWindowInfo(ctx: &mut Context, hwnd: HWND, pwi: u32) -> bool {
    if pwi == 0 {
        return false;
    }
    // The null page (a small integer passed as a pointer) is refused too: Windows faults there.
    if crate::guest::user_bytes(&ctx.memory, pwi, SIZEOF_WINDOWINFO).is_none() {
        crate::guest::bad_pointer("GetWindowInfo", pwi);
        return false;
    }
    if !super::IsWindow(ctx, hwnd) {
        crate::kernel32::set_last_error(ERROR_INVALID_WINDOW_HANDLE);
        return false;
    }
    // In range: the 60 bytes at pwi were checked above.
    let (window, client) = (pwi.wrapping_add(4), pwi.wrapping_add(20));
    if !super::GetWindowRect(ctx, hwnd, Ptr::new(window))
        || !super::GetClientRect(ctx, hwnd, Ptr::new(client))
    {
        crate::kernel32::set_last_error(ERROR_INVALID_WINDOW_HANDLE);
        return false;
    }
    super::MapWindowPoints(ctx, hwnd, HWND::null(), Ptr::new(client), 2);
    let [w_left, _, _, w_bottom]: [i32; 4] = ctx.memory.read(window);
    let [c_left, _, _, c_bottom]: [i32; 4] = ctx.memory.read(client);
    let style = super::GetWindowLongA(ctx, hwnd, GWL_STYLE);
    let ex_style = super::GetWindowLongA(ctx, hwnd, GWL_EXSTYLE);
    let active = super::GetActiveWindow(ctx) == hwnd;
    let atom = super::GetClassLongA(ctx, hwnd, GCW_ATOM);
    ctx.memory.write::<u32>(pwi.wrapping_add(36), style);
    ctx.memory.write::<u32>(pwi.wrapping_add(40), ex_style);
    ctx.memory.write::<u32>(
        pwi.wrapping_add(44),
        if active { WS_ACTIVECAPTION } else { 0 },
    );
    ctx.memory
        .write::<i32>(pwi.wrapping_add(48), c_left.wrapping_sub(w_left));
    ctx.memory
        .write::<i32>(pwi.wrapping_add(52), w_bottom.wrapping_sub(c_bottom));
    ctx.memory.write::<u16>(pwi.wrapping_add(56), atom as u16);
    ctx.memory.write::<u16>(pwi.wrapping_add(58), 0x0400);
    true
}

#[cfg(test)]
#[path = "tests_window_info.rs"]
mod tests;

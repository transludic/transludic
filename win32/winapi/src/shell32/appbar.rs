// provenance: clean (the recorded rows of ticket 3625, probe doom30.c)
//! SHAppBarMessage.

#![allow(non_snake_case)]

use runtime::Context;

use crate::guest::{ptr_size, user_bytes, write_user};

const ABM_GETSTATE: u32 = 4;
const ABM_GETTASKBARPOS: u32 = 5;
const ABS_AUTOHIDE_ALWAYSONTOP: u32 = 3;
const ABE_BOTTOM: u32 = 3;

/// The application desktop toolbar (appbar) messages. We have no task bar process, so what is
/// answered is a task bar that takes no room from programs, as Wine's desktop shell reports
/// its own: hidden automatically (ABM_GETSTATE), one pixel high along the bottom of the screen
/// (ABM_GETTASKBARPOS), and no program's appbar is registered or reserves any space. The
/// calls that would register or move one report success and do nothing.
///
/// Wine: the recorded rows "SHAppBarMessage ..."; faked!: Windows has a task bar.
#[win32_derive::dllexport]
pub fn SHAppBarMessage(ctx: &mut Context, dwMessage: u32, pData: u32) -> u32 {
    let wide = ptr_size(ctx) == 8;
    // APPBARDATA: cbSize, hWnd, uCallbackMessage, uEdge, rc, lParam.
    let (size, edge_at, rc_at) = if wide { (48, 20, 24) } else { (36, 12, 16) };
    let cb = user_bytes(&ctx.memory, pData, 4)
        .and_then(|b| <[u8; 4]>::try_from(b).ok())
        .map(u32::from_le_bytes);
    // (A larger cbSize is accepted: the recorded row.)
    if cb.is_none_or(|cb| cb < size) || user_bytes(&ctx.memory, pData, size as usize).is_none() {
        return 0;
    }
    crate::faked::faked!(
        kind: "differs",
        "shell32",
        "SHAppBarMessage: there is no task bar: appbars aren't registered and take no room"
    );
    // (The rows: a message with a good APPBARDATA leaves the last error 0.)
    crate::kernel32::set_last_error(0);
    match dwMessage {
        // ABM_NEW, REMOVE, QUERYPOS, SETPOS, ACTIVATE, SETAUTOHIDEBAR, WINDOWPOSCHANGED
        0..=3 | 6 | 8 | 9 => 1,
        ABM_GETSTATE => ABS_AUTOHIDE_ALWAYSONTOP,
        ABM_GETTASKBARPOS => {
            let width = crate::user32::system_metric(0);
            let height = crate::user32::system_metric(1);
            let rc: Vec<u8> = [0, height.saturating_sub(1), width, height]
                .into_iter()
                .flat_map(i32::to_le_bytes)
                .collect();
            let edge = write_user(
                &mut ctx.memory,
                pData.wrapping_add(edge_at),
                &ABE_BOTTOM.to_le_bytes(),
            );
            u32::from(edge && write_user(&mut ctx.memory, pData.wrapping_add(rc_at), &rc))
        }
        // ABM_GETAUTOHIDEBAR (none), ABM_SETSTATE, and messages there aren't
        _ => 0,
    }
}

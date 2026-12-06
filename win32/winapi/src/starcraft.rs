//! The StarCraft demo's view, moved directly by a touch drag (host::Message::ViewScroll).
//!
//! Two fingers on the map scroll it on the web. Holding the arrow keys scrolls in the game's own
//! steps, which can't follow a finger; here the drag moves the view itself, by calling the
//! game's function that sets it (0x404610, fastcall: x in ecx, y in edx, in map pixels). It
//! clamps to the map, rounds down to 8 pixels, updates the tile position, moves the sprites'
//! screen positions and redraws what came into view, as a click on the minimap does. The view's
//! position is at 0x508094 (x) and 0x508098 (y), found by diffing memory while arrow-scrolling.
//!
//! The call runs from the message pump (a pump hook: between the game's frames, never inside
//! one), with the scrolling asked for since the last poll. What the rounding leaves is kept for
//! the next poll, and dropped at the map's edges.
//!
//! Installed when the exe's function is the known one (its first bytes).

use runtime::{Cont, Context};
use std::sync::Mutex;

const SET_VIEW: u32 = 0x404610;
const SET_VIEW_BYTES: &str = "83ec08535556578bf28bf9e8b0b6080084c00f856201000033c93bf97d06894c";
const VIEW_X: u32 = 0x508094;
const VIEW_Y: u32 = 0x508098;

/// Scrolling asked for but not yet shown (what the 8-pixel rounding left).
static REST: Mutex<(i32, i32)> = Mutex::new((0, 0));

pub fn install(ctx: &Context) {
    let n = SET_VIEW_BYTES.len() / 2;
    let Some(code) = ctx
        .memory
        .bytes
        .get(SET_VIEW as usize..SET_VIEW as usize + n)
    else {
        return;
    };
    let hex: String = code.iter().map(|b| format!("{b:02x}")).collect();
    if hex != SET_VIEW_BYTES {
        return;
    }
    crate::user32::add_pump_hook(pump);
    log::info!("starcraft: touch drags move the view");
}

fn pump(ctx: &mut Context) {
    let (dx, dy) = crate::user32::take_view_scroll();
    let mut rest = REST.lock().unwrap();
    if dx == 0 && dy == 0 && rest.0.abs() < 8 && rest.1.abs() < 8 {
        return;
    }
    let (want_x, want_y) = (rest.0 + dx, rest.1 + dy);
    let x = ctx.memory.read::<i32>(VIEW_X);
    let y = ctx.memory.read::<i32>(VIEW_Y);
    let saved = ctx.cpu.regs.clone();
    ctx.cpu.regs.ecx = (x + want_x) as u32;
    ctx.cpu.regs.edx = (y + want_y) as u32;
    ctx.call_guest(Cont(Context::enter_func, SET_VIEW), &[]);
    ctx.cpu.regs = saved;
    let (nx, ny) = (
        ctx.memory.read::<i32>(VIEW_X),
        ctx.memory.read::<i32>(VIEW_Y),
    );
    // Keep what the rounding left, unless the view stopped at an edge (then it is lost).
    let keep = |want: i32, moved: i32| {
        let left = want - moved;
        if left.abs() < 8 { left } else { 0 }
    };
    *rest = (keep(want_x, nx - x), keep(want_y, ny - y));
}

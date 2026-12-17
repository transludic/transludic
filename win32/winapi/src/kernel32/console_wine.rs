// SPDX-License-Identifier: LGPL-2.1-or-later
//! The console's rules taken from Wine's conhost, ported and kept here so they can be replaced as
//! a unit (console.rs's exports call them): the window following the cursor, set_output_info's
//! cursor checks, and fill_output's start and count. Copyright the Wine project authors;
//! LGPL-2.1-or-later.
// provenance-file: wine-port programs/conhost/conhost.c scroll_to_cursor, set_output_info, fill_output (LGPL-2.1-or-later)

use super::console::{Console, HEIGHT, WIDTH};

// provenance: wine-port programs/conhost/conhost.c scroll_to_cursor (LGPL-2.1-or-later)
/// The window moved, keeping its size, so the cursor is inside it.
// Wine: programs/conhost/conhost.c scroll_to_cursor (get_bounded_cursor_x: x at most width - 1)
pub(super) fn scroll_to_cursor(c: &mut Console) {
    let [mut left, mut top, right, bottom] = c.win.map(i32::from);
    let (width, height) = (WIDTH as i32, HEIGHT as i32);
    let w = right.saturating_sub(left).saturating_add(1);
    let h = bottom.saturating_sub(top).saturating_add(1);
    let cx = i32::try_from(c.cursor.0)
        .unwrap_or(i32::MAX)
        .min(width.saturating_sub(1));
    let cy = i32::try_from(c.cursor.1).unwrap_or(i32::MAX);
    if cx < left {
        left = cx.min(width.saturating_sub(w));
    } else if cx > right {
        left = cx.max(w).saturating_sub(w).saturating_add(1);
    }
    if cy < top {
        top = cy.min(height.saturating_sub(h));
    } else if cy > bottom {
        top = cy.max(h).saturating_sub(h).saturating_add(1);
    }
    let s = |v: i32| i16::try_from(v).unwrap_or(i16::MAX);
    c.win = [
        s(left),
        s(top),
        s(left.saturating_add(w).saturating_sub(1)),
        s(top.saturating_add(h).saturating_sub(1)),
    ];
}

// provenance: wine-port dlls/kernelbase/console.c SetConsoleCursorInfo; programs/conhost/conhost.c set_output_info (LGPL-2.1-or-later)
/// The cursor's height as conhost takes it: the DWORD goes over as a short, and must then be
/// 1..=100. None: STATUS_INVALID_PARAMETER.
// Wine: dlls/kernelbase/console.c SetConsoleCursorInfo (params.info.cursor_size = info->dwSize,
// a short in condrv_output_info) -> conhost.c set_output_info (SET_CONSOLE_OUTPUT_INFO_CURSOR_GEOM:
// cursor_size < 1 || > 100 is STATUS_INVALID_PARAMETER)
pub(super) fn cursor_size(dw_size: u32) -> Option<u32> {
    let size = i32::from(dw_size as u16 as i16);
    (1..=100).contains(&size).then_some(size as u32)
}

// provenance: wine-port programs/conhost/conhost.c set_output_info (LGPL-2.1-or-later)
/// A cursor position conhost accepts: inside the buffer.
// Wine: conhost.c set_output_info (SET_CONSOLE_OUTPUT_INFO_CURSOR_POS: x or y negative or past
// the buffer is STATUS_INVALID_PARAMETER)
pub(super) fn cursor_pos(x: i16, y: i16) -> Option<(u32, u32)> {
    let (x, y) = (u32::try_from(x).ok()?, u32::try_from(y).ok()?);
    (x < WIDTH && y < HEIGHT).then_some((x, y))
}

// provenance: wine-port programs/conhost/conhost.c fill_output (LGPL-2.1-or-later)
/// fill_output: `count` cells from (x, y) set to `ch`, x and y unsigned ints and the start
/// y * width + x in unsigned int arithmetic (it wraps), clamped to the buffer's end; the count
/// cut there. None: a row at or past the buffer's height, where conhost answers success
/// without a count.
// Wine: programs/conhost/conhost.c fill_output (params->y >= height: STATUS_SUCCESS with no
// reply; dest = data + min(y * width + x, height * width); count cut at the end)
pub(super) fn fill_output(c: &mut Console, x: u32, y: u32, count: u32, ch: u8) -> Option<u32> {
    if y >= HEIGHT {
        return None;
    }
    let end = WIDTH.saturating_mul(HEIGHT);
    let start = y.wrapping_mul(WIDTH).wrapping_add(x).min(end);
    let count = count.min(end.saturating_sub(start));
    let (Ok(s), Ok(n)) = (usize::try_from(start), usize::try_from(count)) else {
        return Some(0);
    };
    if let Some(cells) = c.chars.get_mut(s..s.saturating_add(n)) {
        cells.fill(ch);
    }
    Some(count)
}

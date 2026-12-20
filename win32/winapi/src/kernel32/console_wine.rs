// SPDX-License-Identifier: LGPL-2.1-or-later
//! The console's rules taken from Wine's conhost, ported and kept here so they can be replaced as
//! a unit (console.rs's exports call them): the window following the cursor, set_output_info's
//! cursor checks, and fill_output's start and count. Copyright the Wine project authors;
//! LGPL-2.1-or-later.
// provenance-file: wine-port programs/conhost/conhost.c scroll_to_cursor, set_output_info, fill_output, write_console, write_char, new_line (LGPL-2.1-or-later)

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

/// conhost.c's screen-buffer output modes (wincon.h).
pub(super) const ENABLE_PROCESSED_OUTPUT: u32 = 0x1;
pub(super) const ENABLE_WRAP_AT_EOL_OUTPUT: u32 = 0x2;
const ENABLE_VIRTUAL_TERMINAL_PROCESSING: u32 = 0x4;

/// The cell conhost scrolls in at the bottom: a space, white on black.
const EMPTY_ATTR: u16 = 0x0007;

// provenance: wine-port programs/conhost/conhost.c new_line (LGPL-2.1-or-later)
/// The cursor went past the last row: every row moves up one, the last one is blank, and the
/// cursor stays on it.
fn new_line(c: &mut Console) {
    let w = WIDTH as usize;
    c.cursor.1 = HEIGHT.saturating_sub(1);
    let n = c.chars.len();
    c.chars.copy_within(w.min(n).., 0);
    if let Some(row) = c.chars.get_mut(n.saturating_sub(w)..) {
        row.fill(b' ');
    }
    let n = c.attrs.len();
    c.attrs.copy_within(w.min(n).., 0);
    if let Some(row) = c.attrs.get_mut(n.saturating_sub(w)..) {
        row.fill(EMPTY_ATTR);
    }
}

// provenance: wine-port programs/conhost/conhost.c write_char (LGPL-2.1-or-later)
/// One cell at the cursor with the current attributes, wrapping to the next row first when the
/// cursor is past the row's end; `left` is the update rectangle's left edge.
fn write_char(c: &mut Console, ch: u8, left: &mut u32) {
    if c.cursor.0 == WIDTH {
        c.cursor.0 = 0;
        c.cursor.1 = c.cursor.1.wrapping_add(1);
    }
    if c.cursor.1 == HEIGHT {
        new_line(c);
        *left = 0;
    }
    let i = c.cursor.1.wrapping_mul(WIDTH).wrapping_add(c.cursor.0) as usize;
    if let (Some(cell), Some(a)) = (c.chars.get_mut(i), c.attrs.get_mut(i)) {
        *cell = ch;
        *a = c.attr;
    }
    *left = (*left).min(c.cursor.0);
    c.cursor.0 = c.cursor.0.wrapping_add(1);
}

// provenance: wine-port programs/conhost/conhost.c write_console (LGPL-2.1-or-later)
/// WriteConsole's text into the screen buffer at the cursor: with ENABLE_PROCESSED_OUTPUT,
/// backspace, tab, line feed, bell and carriage return move the cursor instead of being
/// written; with ENABLE_WRAP_AT_EOL_OUTPUT the cursor goes on to the next row at a row's end,
/// without it the row's last cells are written over. The window then follows the cursor.
// Wine: programs/conhost/conhost.c write_console (the bell's beep and the tty sync aside)
pub(super) fn write_console(c: &mut Console, text: &[u8]) {
    let mut left = WIDTH; // empty_update_rect
    for &ch in text {
        if c.mode & ENABLE_PROCESSED_OUTPUT != 0 {
            match ch {
                b'\x08' => {
                    c.cursor.0 = c.cursor.0.min(WIDTH - 1); // get_bounded_cursor_x
                    c.cursor.0 = c.cursor.0.saturating_sub(1);
                    continue;
                }
                b'\t' => {
                    let mut j = WIDTH
                        .saturating_sub(c.cursor.0)
                        .min(8u32.saturating_sub(c.cursor.0 % 8));
                    if j == 0 {
                        j = 8;
                    }
                    for _ in 0..j {
                        write_char(c, b' ', &mut left);
                    }
                    continue;
                }
                b'\n' => {
                    c.cursor.0 = 0;
                    c.cursor.1 = c.cursor.1.wrapping_add(1);
                    if c.cursor.1 == HEIGHT {
                        new_line(c);
                        left = 0;
                    }
                    continue;
                }
                b'\x07' => continue,
                b'\r' => {
                    c.cursor.0 = 0;
                    continue;
                }
                _ => {}
            }
        }
        if c.cursor.0 == WIDTH && c.mode & ENABLE_WRAP_AT_EOL_OUTPUT == 0 {
            c.cursor.0 = left;
        }
        write_char(c, ch, &mut left);
    }
    if c.cursor.0 == WIDTH {
        if c.mode & ENABLE_WRAP_AT_EOL_OUTPUT != 0 {
            if c.mode & ENABLE_VIRTUAL_TERMINAL_PROCESSING == 0 {
                c.cursor.0 = 0;
                c.cursor.1 = c.cursor.1.wrapping_add(1);
                if c.cursor.1 == HEIGHT {
                    new_line(c);
                }
            }
        } else {
            c.cursor.0 = left;
        }
    }
    scroll_to_cursor(c);
}

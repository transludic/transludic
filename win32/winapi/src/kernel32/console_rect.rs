// provenance-default: wine-informed (dlls/kernelbase/console.c and programs/conhost/conhost.c behaviour; the structure is this project's)
//! The console screen-buffer calls Crysis imports beyond console.rs's: rectangles of CHAR_INFO
//! in and out (WriteConsoleOutputA, ReadConsoleOutputA), the window (SetConsoleWindowInfo,
//! GetLargestConsoleWindowSize), the buffer size and the active buffer. The console is
//! console.rs's in-memory one; its first screen buffer is always the active one (a
//! CreateConsoleScreenBuffer buffer is never made active: faked!).

use runtime::Context;

use super::console::{HEIGHT, Kind, MAX_WINDOW, WIDTH, coord, kind, with_console};
use super::set_last_error;

const ERROR_INVALID_FUNCTION: u32 = 1;
const ERROR_NOT_ENOUGH_MEMORY: u32 = 8;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_NOACCESS: u32 = 998;

fn read_rect(ctx: &Context, at: u32) -> Option<[i16; 4]> {
    let b = crate::guest::bytes(&ctx.memory, at, 8)?;
    let v = |i: usize| -> Option<i16> {
        Some(i16::from_le_bytes([*b.get(i)?, *b.get(i.checked_add(1)?)?]))
    };
    Some([v(0)?, v(2)?, v(4)?, v(6)?])
}

fn write_rect(ctx: &mut Context, at: u32, r: [i16; 4]) {
    let bytes: Vec<u8> = r.iter().flat_map(|v| v.to_le_bytes()).collect();
    crate::guest::write_bytes(&mut ctx.memory, at, &bytes);
}

/// GetLargestConsoleWindowSize: the largest window the screen buffer can have, as a COORD in
/// eax (X low, Y high); {0, 0} with ERROR_INVALID_HANDLE for a handle that isn't the buffer.
// Wine: dlls/kernelbase/console.c GetLargestConsoleWindowSize (i386: the COORD as a DWORD;
// get_largest_console_window_size: conhost's max_width/max_height, {0,0} on failure)
#[win32_derive::dllexport]
pub fn GetLargestConsoleWindowSize(ctx: &mut Context, hConsoleOutput: u32) -> u32 {
    with_console(ctx, hConsoleOutput, Kind::Output, |_| {
        Ok(u32::from(MAX_WINDOW[0] as u16) | (u32::from(MAX_WINDOW[1] as u16) << 16))
    })
    .unwrap_or(0)
}

/// SetConsoleActiveScreenBuffer: TRUE for the console's first screen buffer, which is always
/// the active one, and for a CreateConsoleScreenBuffer buffer, which isn't made active
/// (faked!: output still goes to the first buffer); ERROR_INVALID_HANDLE for anything else.
// Wine: dlls/kernelbase/console.c SetConsoleActiveScreenBuffer (IOCTL_CONDRV_ACTIVATE on the
// buffer; conhost screen_buffer_activate makes it console->active)
#[win32_derive::dllexport]
pub fn SetConsoleActiveScreenBuffer(ctx: &mut Context, hConsoleOutput: u32) -> bool {
    let ok = with_console(ctx, hConsoleOutput, Kind::Output, |_| Ok(())).is_some();
    if ok && kind(hConsoleOutput) != Kind::Output {
        crate::faked::faked!(
            kind: "differs",
            "kernel32",
            "SetConsoleActiveScreenBuffer: a CreateConsoleScreenBuffer buffer isn't made active; output still goes to the first buffer"
        );
    }
    ok
}

/// SetConsoleScreenBufferSize: a size smaller than the window is ERROR_INVALID_PARAMETER, as
/// conhost; the buffer's own size is TRUE. The buffer here has a fixed size, so another size is
/// reported (faked!) and left as it is.
// Wine: dlls/kernelbase/console.c SetConsoleScreenBufferSize -> conhost.c set_output_info
// SET_CONSOLE_OUTPUT_INFO_SIZE ("new screen-buffer cannot be smaller than actual window")
#[win32_derive::dllexport]
pub fn SetConsoleScreenBufferSize(ctx: &mut Context, hConsoleOutput: u32, dwSize: u32) -> bool {
    let (x, y) = coord(dwSize);
    with_console(ctx, hConsoleOutput, Kind::Output, |c| {
        let w = i32::from(c.win[2])
            .wrapping_sub(i32::from(c.win[0]))
            .wrapping_add(1);
        let h = i32::from(c.win[3])
            .wrapping_sub(i32::from(c.win[1]))
            .wrapping_add(1);
        if i32::from(x) < w || i32::from(y) < h {
            return Err(ERROR_INVALID_PARAMETER);
        }
        if (i32::from(x), i32::from(y)) != (WIDTH as i32, HEIGHT as i32) {
            crate::faked::faked!(
                kind: "differs",
                "kernel32",
                "SetConsoleScreenBufferSize: the in-memory screen buffer keeps its size; TRUE"
            );
        }
        Ok(())
    })
    .is_some()
}

/// SetConsoleWindowInfo: move the window onto the buffer to the rectangle at `lpConsoleWindow`
/// (relative to the current one unless `bAbsolute`); one off the buffer or inside out is
/// ERROR_INVALID_PARAMETER.
// Wine: dlls/kernelbase/console.c SetConsoleWindowInfo (relative: adds srWindow) -> conhost.c
// set_output_info SET_CONSOLE_OUTPUT_INFO_DISPLAY_WINDOW (left/top >= 0, left <= right <
// width, top <= bottom < height)
#[win32_derive::dllexport]
pub fn SetConsoleWindowInfo(
    ctx: &mut Context,
    hConsoleOutput: u32,
    bAbsolute: bool,
    lpConsoleWindow: u32,
) -> bool {
    let Some(r) = read_rect(ctx, lpConsoleWindow) else {
        crate::guest::bad_pointer("SetConsoleWindowInfo", lpConsoleWindow);
        set_last_error(ERROR_NOACCESS);
        return false;
    };
    with_console(ctx, hConsoleOutput, Kind::Output, |c| {
        let mut n = [0i32; 4];
        for (i, v) in n.iter_mut().enumerate() {
            let base = if bAbsolute {
                0
            } else {
                i32::from(c.win.get(i).copied().unwrap_or(0))
            };
            *v = i32::from(r.get(i).copied().unwrap_or(0)).wrapping_add(base);
        }
        let [l, t, rt, b] = n;
        if l < 0 || l > rt || rt >= WIDTH as i32 || t < 0 || t > b || b >= HEIGHT as i32 {
            return Err(ERROR_INVALID_PARAMETER);
        }
        // (In range of the buffer, so each fits an i16.)
        c.win = [l as i16, t as i16, rt as i16, b as i16];
        Ok(())
    })
    .is_some()
}

/// WriteConsoleOutputA: copy the `dwBufferSize` CHAR_INFO array's rectangle from
/// `dwBufferCoord` into the screen buffer at `lpWriteRegion`, which is clipped to both and set
/// to the cells written. A rectangle that is empty after clipping to the source is TRUE with
/// nothing written; an inside-out region is ERROR_INVALID_PARAMETER.
// Wine: dlls/kernelbase/console.c WriteConsoleOutputA (new_size = min(region, size - coord); <= 0:
// region shrunk, TRUE) -> WriteConsoleOutputW (inside-out region: ERROR_INVALID_PARAMETER;
// region clipped to the source) -> conhost.c write_output (x past the buffer: nothing; each
// cell past the right edge skipped; region Right/Bottom clipped to the buffer)
#[win32_derive::dllexport]
pub fn WriteConsoleOutputA(
    ctx: &mut Context,
    hConsoleOutput: u32,
    lpBuffer: u32,
    dwBufferSize: u32,
    dwBufferCoord: u32,
    lpWriteRegion: u32,
) -> bool {
    let Some([l, t, r, b]) = read_rect(ctx, lpWriteRegion) else {
        crate::guest::bad_pointer("WriteConsoleOutputA", lpWriteRegion);
        set_last_error(ERROR_NOACCESS);
        return false;
    };
    let (sx, sy) = coord(dwBufferSize);
    let (cx, cy) = coord(dwBufferCoord);
    let (l, t, r, b) = (i32::from(l), i32::from(t), i32::from(r), i32::from(b));
    let (sx, sy, cx, cy) = (i32::from(sx), i32::from(sy), i32::from(cx), i32::from(cy));
    let w = r.wrapping_sub(l).wrapping_add(1).min(sx.wrapping_sub(cx));
    let h = b.wrapping_sub(t).wrapping_add(1).min(sy.wrapping_sub(cy));
    if w <= 0 || h <= 0 {
        write_rect(
            ctx,
            lpWriteRegion,
            [
                l as i16,
                t as i16,
                l.wrapping_add(w).wrapping_sub(1) as i16,
                t.wrapping_add(h).wrapping_sub(1) as i16,
            ],
        );
        return true;
    }
    if l > r || t > b {
        set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    // The source cells, row by row (CHAR_INFO: the char in the low byte of a WORD, then the
    // attributes WORD).
    let mut cells = Vec::new();
    for row in 0..h {
        for col in 0..w {
            let i = row
                .wrapping_add(cy)
                .wrapping_mul(sx)
                .wrapping_add(col)
                .wrapping_add(cx);
            let at = lpBuffer.wrapping_add((i as u32).wrapping_mul(4));
            let Some(ci) = crate::guest::bytes(&ctx.memory, at, 4) else {
                crate::guest::bad_pointer("WriteConsoleOutputA", at);
                set_last_error(ERROR_NOACCESS);
                return false;
            };
            let ch = ci.first().copied().unwrap_or(0);
            let attr = u16::from_le_bytes([
                ci.get(2).copied().unwrap_or(0),
                ci.get(3).copied().unwrap_or(0),
            ]);
            cells.push((ch, attr));
        }
    }
    let out = with_console(ctx, hConsoleOutput, Kind::Output, |c| {
        // conhost takes x and y unsigned: a negative one is past the buffer. A cell past the
        // right edge is skipped; one past the bottom ends the write (a negative y at once).
        let (ux, uy) = (l as u32, t as u32);
        if ux >= WIDTH {
            return Ok(None);
        }
        for (i, (ch, attr)) in cells.iter().enumerate() {
            let i = i as u32;
            let x = ux.saturating_add(i.checked_rem(w as u32).unwrap_or(0));
            let y = uy.wrapping_add(i.checked_div(w as u32).unwrap_or(0));
            if x >= WIDTH {
                continue;
            }
            if y >= HEIGHT {
                break;
            }
            let cell = y.wrapping_mul(WIDTH).wrapping_add(x) as usize;
            if let Some(d) = c.chars.get_mut(cell) {
                *d = *ch;
            }
            if let Some(d) = c.attrs.get_mut(cell) {
                *d = *attr;
            }
        }
        let right = l.wrapping_add(w).min(WIDTH as i32).wrapping_sub(1);
        // (Unsigned, as conhost: a negative Top's y + height may wrap below the buffer's height.)
        let bottom = uy.wrapping_add(h as u32).min(HEIGHT).wrapping_sub(1);
        Ok(Some([l as i16, t as i16, right as i16, bottom as i16]))
    });
    match out {
        Some(Some(region)) => {
            write_rect(ctx, lpWriteRegion, region);
            true
        }
        // Nothing written: the region kernelbase clipped to the source before the call.
        Some(None) => {
            write_rect(
                ctx,
                lpWriteRegion,
                [
                    l as i16,
                    t as i16,
                    l.wrapping_add(w).wrapping_sub(1) as i16,
                    t.wrapping_add(h).wrapping_sub(1) as i16,
                ],
            );
            true
        }
        None => false,
    }
}

/// ReadConsoleOutputA: the screen buffer's rectangle at `lpReadRegion` into the `dwBufferSize`
/// CHAR_INFO array at `dwBufferCoord`; the region is clipped to the destination and the buffer
/// and set to the cells read. An inside-out region is ERROR_NOT_ENOUGH_MEMORY, a coordinate
/// outside the destination ERROR_INVALID_FUNCTION (the region emptied), a start outside the
/// screen buffer ERROR_INVALID_PARAMETER.
// Wine: dlls/kernelbase/console.c ReadConsoleOutputA -> ReadConsoleOutputW (the checks and
// errors above, the region clipped to the destination) -> conhost.c read_output
// CHAR_INFO_MODE_TEXTATTR (x or y past the buffer: STATUS_INVALID_PARAMETER; rows and width
// clipped to the buffer)
#[win32_derive::dllexport]
pub fn ReadConsoleOutputA(
    ctx: &mut Context,
    hConsoleOutput: u32,
    lpBuffer: u32,
    dwBufferSize: u32,
    dwBufferCoord: u32,
    lpReadRegion: u32,
) -> bool {
    let Some([l, t, r, b]) = read_rect(ctx, lpReadRegion) else {
        crate::guest::bad_pointer("ReadConsoleOutputA", lpReadRegion);
        set_last_error(ERROR_NOACCESS);
        return false;
    };
    let (sx, sy) = coord(dwBufferSize);
    let (cx, cy) = coord(dwBufferCoord);
    let (l, t, r, b) = (i32::from(l), i32::from(t), i32::from(r), i32::from(b));
    let (sx, sy, cx, cy) = (i32::from(sx), i32::from(sy), i32::from(cx), i32::from(cy));
    if l > r || t > b {
        set_last_error(ERROR_NOT_ENOUGH_MEMORY);
        return false;
    }
    if sx <= cx || sy <= cy {
        write_rect(
            ctx,
            lpReadRegion,
            [
                l as i16,
                t as i16,
                l.wrapping_sub(1) as i16,
                t.wrapping_sub(1) as i16,
            ],
        );
        set_last_error(ERROR_INVALID_FUNCTION);
        return false;
    }
    let w = r.wrapping_sub(l).wrapping_add(1).min(sx.wrapping_sub(cx));
    let h = b.wrapping_sub(t).wrapping_add(1).min(sy.wrapping_sub(cy));
    write_rect(
        ctx,
        lpReadRegion,
        [
            l as i16,
            t as i16,
            l.wrapping_add(w).wrapping_sub(1) as i16,
            t.wrapping_add(h).wrapping_sub(1) as i16,
        ],
    );
    let got = with_console(ctx, hConsoleOutput, Kind::Output, |c| {
        let (ux, uy) = (l as u32, t as u32);
        if ux >= WIDTH || uy >= HEIGHT {
            return Err(ERROR_INVALID_PARAMETER);
        }
        let rows = (h as u32).min(HEIGHT.saturating_sub(uy));
        let cols = (w as u32).min(WIDTH.saturating_sub(ux));
        let mut cells = Vec::new();
        for y in uy..uy.saturating_add(rows) {
            for x in ux..ux.saturating_add(cols) {
                let cell = y.wrapping_mul(WIDTH).wrapping_add(x) as usize;
                let ch = c.chars.get(cell).copied().unwrap_or(b' ');
                let attr = c.attrs.get(cell).copied().unwrap_or(0);
                cells.push((ch, attr));
            }
        }
        Ok((rows, cols, cells))
    });
    let Some((rows, cols, cells)) = got else {
        return false;
    };
    write_rect(
        ctx,
        lpReadRegion,
        [
            l as i16,
            t as i16,
            l.wrapping_add(cols as i32).wrapping_sub(1) as i16,
            t.wrapping_add(rows as i32).wrapping_sub(1) as i16,
        ],
    );
    for (i, (ch, attr)) in cells.iter().enumerate() {
        let i = i as u32;
        let (row, col) = (
            i.checked_div(cols).unwrap_or(0),
            i.checked_rem(cols).unwrap_or(0),
        );
        let idx = cy
            .wrapping_add(row as i32)
            .wrapping_mul(sx)
            .wrapping_add(cx)
            .wrapping_add(col as i32);
        let at = lpBuffer.wrapping_add((idx as u32).wrapping_mul(4));
        let mut ci = u16::from(*ch).to_le_bytes().to_vec();
        ci.extend_from_slice(&attr.to_le_bytes());
        if !crate::guest::write_bytes(&mut ctx.memory, at, &ci) {
            crate::guest::bad_pointer("ReadConsoleOutputA", at);
            set_last_error(ERROR_NOACCESS);
            return false;
        }
    }
    true
}

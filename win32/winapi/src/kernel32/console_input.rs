// provenance-file: wine-informed dlls/kernelbase/console.c; programs/conhost/conhost.c
//! Reading the console's input queue (the records WriteConsoleInputW/A queue): ReadConsoleInput,
//! PeekConsoleInput and ReadConsoleInputEx, A and W, and WriteConsoleInputA.
//!
//! Wine: dlls/kernelbase/console.c ReadConsoleInputExW (IOCTL_CONDRV_PEEK with
//! CONSOLE_READ_NOWAIT, else IOCTL_CONDRV_READ_INPUT; the others call it) and
//! programs/conhost/conhost.c (the queue those ioctls read).
//!
//! Divergences, each reported through faked! when it shows:
//! - a read that would wait (no CONSOLE_READ_NOWAIT, an empty queue, room for a record) returns
//!   no records at once: nothing can type into this console while the program waits;
//! - a single mouse-move record written behind a queued mouse move replaces it, as Windows does
//!   (Wine queues both: console.c test_WriteConsoleInputA/W's todo_wine counts);
//! - a Ctrl+C key record (processed input) or a Ctrl+Break one is queued as input: conhost
//!   takes it out and raises the control event instead.

use runtime::Context;

use super::console::{Console, Kind, with_console};

/// INPUT_RECORD's size, and its fields used here (wincon.h).
const RECORD: usize = 20;
const KEY_EVENT: u16 = 1;
const MOUSE_EVENT: u16 = 2;
/// MOUSE_EVENT_RECORD.dwEventFlags (at record offset 16).
const MOUSE_MOVED: u32 = 1;
/// KEY_EVENT_RECORD.uChar (at record offset 14).
const KEY_UCHAR: usize = 14;
/// GetConsoleMode's ENABLE_PROCESSED_INPUT; KEY_EVENT_RECORD.dwControlKeyState's ENHANCED_KEY
/// and LEFT_CTRL_PRESSED; VK_CANCEL (wincon.h, winuser.h).
const ENABLE_PROCESSED_INPUT: u32 = 1;
const ENHANCED_KEY: u32 = 0x100;
const LEFT_CTRL_PRESSED: u32 = 8;
const VK_CANCEL: u16 = 3;

/// ReadConsoleInputEx's flags (wincon.h).
const CONSOLE_READ_NOREMOVE: u32 = 1;
const CONSOLE_READ_NOWAIT: u32 = 2;

const ERROR_INVALID_ACCESS: u32 = 12;
const ERROR_INVALID_PARAMETER: u32 = 87;

fn event_type(r: &[u8; RECORD]) -> u16 {
    let [a, b, ..] = *r;
    u16::from_le_bytes([a, b])
}

fn is_mouse_move(r: &[u8; RECORD]) -> bool {
    let [.., a, b, c, d] = *r;
    event_type(r) == MOUSE_EVENT && u32::from_le_bytes([a, b, c, d]) & MOUSE_MOVED != 0
}

/// Whether conhost turns key record `r` into a control event instead of queuing it: Ctrl+C
/// (uChar 3, not an enhanced key) under ENABLE_PROCESSED_INPUT, or Ctrl+Break (uChar 0,
/// VK_CANCEL, exactly LEFT_CTRL_PRESSED).
// Wine: programs/conhost/conhost.c map_to_ctrlevent
fn is_ctrl_key(input_mode: u32, r: &[u8; RECORD]) -> bool {
    let [
        _,
        _,
        _,
        _,
        _,
        _,
        _,
        _,
        _,
        _,
        v0,
        v1,
        _,
        _,
        c0,
        c1,
        s0,
        s1,
        s2,
        s3,
    ] = *r;
    let (vk, ch) = (u16::from_le_bytes([v0, v1]), u16::from_le_bytes([c0, c1]));
    let state = u32::from_le_bytes([s0, s1, s2, s3]);
    event_type(r) == KEY_EVENT
        && ((input_mode & ENABLE_PROCESSED_INPUT != 0 && ch == 3 && state & ENHANCED_KEY == 0)
            || (ch == 0 && vk == VK_CANCEL && state == LEFT_CTRL_PRESSED))
}

/// Queues `records` on the console's input (WriteConsoleInputW/A).
// Wine: programs/conhost/conhost.c write_console_input (appends every record but those
// map_to_ctrlevent takes: their key-down raises IOCTL_CONDRV_CTRL_EVENT). Windows merges a lone
// mouse move into a queued one: kernel32/tests/console.c test_WriteConsoleInputA (lines 1978,
// 2018) and test_WriteConsoleInputW (2215, 2255), todo_wine there, so Windows' count.
pub(super) fn queue_input(c: &mut Console, records: &[[u8; RECORD]]) {
    if records.iter().any(|r| is_ctrl_key(c.input_mode, r)) {
        crate::faked::faked!(
            kind: "differs",
            "kernel32",
            "WriteConsoleInput: a Ctrl+C (processed input) or Ctrl+Break key record is queued as input; conhost raises the control event instead"
        );
    }
    if let [one] = records
        && is_mouse_move(one)
        && c.input.back().is_some_and(is_mouse_move)
    {
        crate::faked::faked!(
            kind: "differs",
            "kernel32",
            "WriteConsoleInput: a lone mouse move replaces the queued one, as Windows does (Wine queues both)"
        );
        if let Some(last) = c.input.back_mut() {
            *last = *one;
        }
        return;
    }
    c.input.extend(records.iter().copied());
}

/// A key record's character from the console's input code page to UTF-16 (`to_wide`) or back.
// Wine: dlls/kernelbase/console.c input_records_AtoW / input_records_WtoA (GetConsoleCP; only
// KEY_EVENT records; WtoA sets AsciiChar, the union's low byte, alone).
fn convert_keys(ctx: &mut Context, records: &mut [[u8; RECORD]], to_wide: bool) {
    if !records.iter().any(|r| event_type(r) == KEY_EVENT) {
        return;
    }
    let cp = super::GetConsoleCP(ctx);
    for r in records.iter_mut().filter(|r| event_type(r) == KEY_EVENT) {
        let Some([lo, hi]) = r
            .get_mut(KEY_UCHAR..KEY_UCHAR + 2)
            .and_then(|u| u.as_mut_array::<2>())
        else {
            continue;
        };
        if to_wide {
            let w = super::nls::mb_to_unicode(cp, 0, &[*lo])
                .first()
                .copied()
                .unwrap_or(0);
            [*lo, *hi] = w.to_le_bytes();
        } else {
            let w = u16::from_le_bytes([*lo, *hi]);
            *lo = super::nls::unicode_char_to_mb(cp, w)
                .and_then(|b| b.first().copied())
                .unwrap_or(b'?');
        }
    }
}

/// ReadConsoleInputExW/A's body: up to `length` records into `buffer`, their number into
/// `*count`; removed from the queue unless CONSOLE_READ_NOREMOVE.
// Wine: dlls/kernelbase/console.c ReadConsoleInputExW (and ReadConsoleInputExA: then
// input_records_WtoA); programs/conhost/conhost.c console_input_ioctl IOCTL_CONDRV_PEEK /
// IOCTL_CONDRV_READ_INPUT (flags checked first; read_console_input).
fn read(
    ctx: &mut Context,
    name: &str,
    handle: u32,
    buffer: u32,
    length: u32,
    count: u32,
    flags: u32,
    ansi: bool,
) -> bool {
    let set_count = |ctx: &mut Context, n: u32| {
        if count != 0 {
            crate::guest::write_bytes(&mut ctx.memory, count, &n.to_le_bytes());
        }
    };
    let bad_flags = if flags & CONSOLE_READ_NOWAIT != 0 {
        flags & !(CONSOLE_READ_NOREMOVE | CONSOLE_READ_NOWAIT) != 0
    } else {
        flags & !CONSOLE_READ_NOREMOVE != 0
    };
    let want = usize::try_from(length).unwrap_or(usize::MAX);
    let taken = with_console(ctx, handle, Kind::Input, |c| {
        if bad_flags {
            return Err(ERROR_INVALID_PARAMETER);
        }
        let n = want.min(c.input.len());
        let records: Vec<[u8; RECORD]> = c.input.iter().take(n).copied().collect();
        Ok((records, c.input_event))
    });
    let Some((mut records, event)) = taken else {
        // Wine's console_ioctl stores the ioctl's size, 0, on failure too.
        set_count(ctx, 0);
        return false;
    };
    if records.is_empty() && flags & CONSOLE_READ_NOWAIT == 0 && length > 0 {
        crate::faked::faked!(
            kind: "differs",
            "kernel32",
            "ReadConsoleInput: an empty queue returns no records instead of waiting for input"
        );
    }
    let n = records.len();
    if ansi {
        convert_keys(ctx, &mut records, false);
    }
    let bytes: Vec<u8> = records.iter().flatten().copied().collect();
    if !crate::guest::write_bytes(&mut ctx.memory, buffer, &bytes) {
        crate::guest::bad_pointer(name, buffer);
        // Wine: dlls/kernelbase/console.c console_ioctl (a failed ioctl stores 0 in *read).
        set_count(ctx, 0);
        return false;
    }
    if flags & CONSOLE_READ_NOREMOVE == 0 && n > 0 {
        let empty = with_console(ctx, handle, Kind::Input, |c| {
            for _ in 0..n {
                c.input.pop_front();
            }
            Ok(c.input.is_empty())
        });
        if empty == Some(true) {
            super::ResetEvent(ctx, crate::HANDLE::from_raw(event));
        }
    }
    set_count(ctx, u32::try_from(n).unwrap_or(u32::MAX));
    true
}

/// ReadConsoleInputW: the queued records, removed (Wine would wait on an empty queue).
pub(super) fn read_input_w(ctx: &mut Context, h: u32, buf: u32, len: u32, count: u32) -> bool {
    read(ctx, "ReadConsoleInputW", h, buf, len, count, 0, false)
}

/// ReadConsoleInputA: as ReadConsoleInputW, key characters in the input code page.
pub(super) fn read_input_a(ctx: &mut Context, h: u32, buf: u32, len: u32, count: u32) -> bool {
    read(ctx, "ReadConsoleInputA", h, buf, len, count, 0, true)
}

/// PeekConsoleInputA: the queued records, left queued.
pub(super) fn peek_input_a(ctx: &mut Context, h: u32, buf: u32, len: u32, count: u32) -> bool {
    let flags = CONSOLE_READ_NOREMOVE | CONSOLE_READ_NOWAIT;
    read(ctx, "PeekConsoleInputA", h, buf, len, count, flags, true)
}

// provenance: wine-informed dlls/kernelbase/console.c PeekConsoleInputW
/// PeekConsoleInputW: the queued records, left queued.
// Wine: dlls/kernelbase/console.c PeekConsoleInputW (ReadConsoleInputExW with
// CONSOLE_READ_NOREMOVE | CONSOLE_READ_NOWAIT)
#[win32_derive::dllexport]
pub fn PeekConsoleInputW(
    ctx: &mut Context,
    hConsoleInput: u32,
    lpBuffer: u32,
    nLength: u32,
    lpNumberOfEventsRead: u32,
) -> bool {
    let flags = CONSOLE_READ_NOREMOVE | CONSOLE_READ_NOWAIT;
    read(
        ctx,
        "PeekConsoleInputW",
        hConsoleInput,
        lpBuffer,
        nLength,
        lpNumberOfEventsRead,
        flags,
        false,
    )
}

// provenance: wine-informed dlls/kernelbase/console.c ReadConsoleInputExW
/// ReadConsoleInputExW: records as ReadConsoleInputW; CONSOLE_READ_NOREMOVE leaves them queued,
/// CONSOLE_READ_NOWAIT returns at once; other flags are ERROR_INVALID_PARAMETER.
// Wine: dlls/kernelbase/console.c ReadConsoleInputExW
#[win32_derive::dllexport]
pub fn ReadConsoleInputExW(
    ctx: &mut Context,
    hConsoleInput: u32,
    lpBuffer: u32,
    nLength: u32,
    lpNumberOfEventsRead: u32,
    wFlags: u16,
) -> bool {
    read(
        ctx,
        "ReadConsoleInputExW",
        hConsoleInput,
        lpBuffer,
        nLength,
        lpNumberOfEventsRead,
        u32::from(wFlags),
        false,
    )
}

// provenance: wine-informed dlls/kernelbase/console.c ReadConsoleInputExA
/// ReadConsoleInputExA: as ReadConsoleInputExW, key characters in the input code page.
// Wine: dlls/kernelbase/console.c ReadConsoleInputExA (ReadConsoleInputExW, then
// input_records_WtoA)
#[win32_derive::dllexport]
pub fn ReadConsoleInputExA(
    ctx: &mut Context,
    hConsoleInput: u32,
    lpBuffer: u32,
    nLength: u32,
    lpNumberOfEventsRead: u32,
    wFlags: u16,
) -> bool {
    read(
        ctx,
        "ReadConsoleInputExA",
        hConsoleInput,
        lpBuffer,
        nLength,
        lpNumberOfEventsRead,
        u32::from(wFlags),
        true,
    )
}

// provenance: wine-informed dlls/kernelbase/console.c WriteConsoleInputA
/// WriteConsoleInputA: the records, key characters taken from the input code page, queued as
/// WriteConsoleInputW queues them.
// Wine: dlls/kernelbase/console.c WriteConsoleInputA (NULL records with a count:
// ERROR_INVALID_ACCESS; input_records_AtoW on a copy, then WriteConsoleInputW)
#[win32_derive::dllexport]
pub fn WriteConsoleInputA(
    ctx: &mut Context,
    hConsoleInput: u32,
    lpBuffer: u32,
    nLength: u32,
    lpNumberOfEventsWritten: u32,
) -> bool {
    if nLength > 0 && lpBuffer == 0 {
        super::set_last_error(ERROR_INVALID_ACCESS);
        return false;
    }
    let Some(size) = usize::try_from(nLength)
        .ok()
        .and_then(|n| n.checked_mul(RECORD))
    else {
        super::set_last_error(8); // ERROR_NOT_ENOUGH_MEMORY (Wine's HeapAlloc fails)
        return false;
    };
    let Some(raw) = crate::guest::bytes(&ctx.memory, lpBuffer, size) else {
        crate::guest::bad_pointer("WriteConsoleInputA", lpBuffer);
        return false;
    };
    let (chunks, _) = raw.as_chunks::<RECORD>();
    let mut records = chunks.to_vec();
    convert_keys(ctx, &mut records, true);
    let Some(event) = with_console(ctx, hConsoleInput, Kind::Input, |c| {
        queue_input(c, &records);
        Ok((!c.input.is_empty()).then_some(c.input_event))
    }) else {
        return false;
    };
    if let Some(e) = event {
        super::SetEvent(ctx, crate::HANDLE::from_raw(e));
    }
    if lpNumberOfEventsWritten == 0 {
        super::set_last_error(ERROR_INVALID_ACCESS);
        return false;
    }
    crate::guest::write_bytes(
        &mut ctx.memory,
        lpNumberOfEventsWritten,
        &nLength.to_le_bytes(),
    );
    true
}

#[cfg(test)]
#[path = "tests_console_input.rs"]
mod tests_console_input;

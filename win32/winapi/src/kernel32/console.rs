// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
//! The console a GUI program opens for itself (AllocConsole): Jedi Knight's debug console, and
//! the like. A browser has no console window, so this one lives in memory: a screen buffer of
//! Wine's size, its cursor, attributes and title, which the calls below read and change as
//! Wine's conhost does, its title and fills logged. Nothing is ever shown.
//!
// provenance: wine-informed dlls/kernelbase/console.c, programs/conhost/conhost.c fill_output, set_output_info (LGPL-2.1-or-later)
//! Wine: dlls/kernelbase/console.c (the API: each call an ioctl on a console handle) and
//! programs/conhost/conhost.c (the screen buffer that answers it). The expected values of the
//! tests (console_tests below) come from deusex-web's tools/wineprobe/kernel32_console.c, run under
//! Wine 12 with a display (conhost needs one; headless, every call on the new console fails).
//!
//! Divergences, each reported through faked! when it shows:
//! - the console is in memory only (AllocConsole's faked! line);
//! - the standard handles stay the values GetStdHandle always gives (Wine's AllocConsole gives
//!   new ones): while a console exists, standard output and error are its screen buffer and
//!   standard input its input;
//! - a process starts without a console, as a GUI program does under Wine; a console program's
//!   inherited console isn't modelled (it gets ERROR_INVALID_HANDLE from these calls until it
//!   calls AllocConsole), reported once.

use runtime::Context;

/// winerror.h.
const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_ACCESS_DENIED: u32 = 5;
const ERROR_INVALID_ACCESS: u32 = 12;
const ERROR_INVALID_PARAMETER: u32 = 87;

/// The screen buffer conhost makes (Wine 12, as the probe records it): 80 x 150, the window the
/// top 80 x 25, attributes 0x0f (bright white on black), the largest window 80 x 46 (what Wine
/// fits on the probe's display), the cursor 25% high and visible.
const WIDTH: u32 = 80;
const HEIGHT: u32 = 150;
const WINDOW: [i16; 4] = [0, 0, 79, 24]; // left, top, right, bottom
const MAX_WINDOW: [i16; 2] = [80, 46];
const DEFAULT_ATTR: u16 = 0x0f;
const DEFAULT_CURSOR_SIZE: u32 = 25;

struct Console {
    chars: Vec<u8>,
    /// Each cell's attributes (FillConsoleOutputAttribute), DEFAULT_ATTR at first.
    attrs: Vec<u16>,
    cursor: (u32, u32),
    attr: u16,
    cursor_size: u32,
    cursor_visible: bool,
    title: Vec<u8>,
    /// The window onto the buffer: left, top, right, bottom (it follows the cursor).
    win: [i16; 4],
}

// provenance: wine-port programs/conhost/conhost.c scroll_to_cursor (LGPL-2.1-or-later)
/// The window moved, keeping its size, so the cursor is inside it.
// Wine: programs/conhost/conhost.c scroll_to_cursor (get_bounded_cursor_x: x at most width - 1)
fn scroll_to_cursor(c: &mut Console) {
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

static CONSOLE: std::sync::Mutex<Option<Console>> = std::sync::Mutex::new(None);

fn console() -> std::sync::MutexGuard<'static, Option<Console>> {
    CONSOLE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// What a handle is to the console: its screen buffer (standard output or error), its input
/// (standard input), or neither.
#[derive(PartialEq)]
enum Kind {
    Output,
    Input,
    None,
}

fn kind(ctx: &mut Context, h: u32) -> Kind {
    const STD_INPUT_HANDLE: u32 = -10i32 as u32;
    const STD_OUTPUT_HANDLE: u32 = -11i32 as u32;
    const STD_ERROR_HANDLE: u32 = -12i32 as u32;
    if h == 0 {
        Kind::None
    } else if h == super::GetStdHandle(ctx, STD_OUTPUT_HANDLE)
        || h == super::GetStdHandle(ctx, STD_ERROR_HANDLE)
    {
        Kind::Output
    } else if h == super::GetStdHandle(ctx, STD_INPUT_HANDLE) {
        Kind::Input
    } else {
        Kind::None
    }
}

/// The console, if `h` is its handle of the kind wanted; else ERROR_INVALID_HANDLE (Wine:
/// console_ioctl on a handle that isn't a console's, or of the other kind: conhost refuses the
/// ioctl, STATUS_INVALID_HANDLE).
fn with_console<T>(
    ctx: &mut Context,
    h: u32,
    want: Kind,
    f: impl FnOnce(&mut Console) -> Result<T, u32>,
) -> Option<T> {
    let k = kind(ctx, h);
    let mut guard = console();
    let result = match guard.as_mut() {
        Some(c) if k == want => f(c),
        None if k != Kind::None => {
            crate::faked::faked!(
                "kernel32",
                "console call on a standard handle before AllocConsole: ERROR_INVALID_HANDLE (a console program's inherited console isn't modelled)"
            );
            Err(ERROR_INVALID_HANDLE)
        }
        _ => Err(ERROR_INVALID_HANDLE),
    };
    drop(guard);
    match result {
        Ok(v) => Some(v),
        Err(e) => {
            super::set_last_error(e);
            None
        }
    }
}

/// The nul-terminated string at `addr` (without the nul), if it is all guest memory.
fn cstr(ctx: &Context, addr: u32) -> Option<Vec<u8>> {
    if addr == 0 {
        return None;
    }
    let rest = ctx.memory.bytes.get(usize::try_from(addr).ok()?..)?;
    let n = rest.iter().position(|&b| b == 0)?;
    rest.get(..n).map(<[u8]>::to_vec)
}

/// A COORD passed by value: X in the low word, Y in the high, both signed.
fn coord(c: u32) -> (i16, i16) {
    let [x0, x1, y0, y1] = c.to_le_bytes();
    (i16::from_le_bytes([x0, x1]), i16::from_le_bytes([y0, y1]))
}

/// AllocConsole: a new console (in memory here); FALSE with ERROR_ACCESS_DENIED if the process
/// has one already.
// Wine: dlls/kernelbase/console.c AllocConsole -> alloc_console (a console already open:
// ERROR_ACCESS_DENIED; the title is the startup info's or the module's file name)
#[win32_derive::dllexport]
pub fn AllocConsole(_ctx: &mut Context) -> bool {
    let mut c = console();
    if c.is_some() {
        drop(c);
        super::set_last_error(ERROR_ACCESS_DENIED);
        return false;
    }
    crate::faked::faked!(
        "kernel32",
        "AllocConsole: an in-memory console without a window (its title and fills go to the log)"
    );
    *c = Some(Console {
        chars: vec![b' '; (WIDTH * HEIGHT) as usize],
        attrs: vec![DEFAULT_ATTR; (WIDTH * HEIGHT) as usize],
        cursor: (0, 0),
        attr: DEFAULT_ATTR,
        cursor_size: DEFAULT_CURSOR_SIZE,
        cursor_visible: true,
        title: Vec::new(),
        win: WINDOW,
    });
    log::info!("console: allocated ({WIDTH}x{HEIGHT})");
    drop(c);
    // Wine: alloc_console ends SetLastError( ERROR_SUCCESS ).
    super::set_last_error(0);
    true
}

/// FreeConsole: the process's console is gone (TRUE, with or without one).
// Wine: dlls/kernelbase/console.c FreeConsole
#[win32_derive::dllexport]
pub fn FreeConsole(_ctx: &mut Context) -> bool {
    if console().take().is_some() {
        log::info!("console: freed");
    }
    true
}

/// GetConsoleScreenBufferInfo: the screen buffer's size, cursor, attributes, window and largest
/// window into the CONSOLE_SCREEN_BUFFER_INFO at `lpInfo`.
// Wine: dlls/kernelbase/console.c GetConsoleScreenBufferInfo (IOCTL_CONDRV_GET_OUTPUT_INFO;
// dwMaximumWindowSize is the least of the buffer and the largest window)
#[win32_derive::dllexport]
pub fn GetConsoleScreenBufferInfo(ctx: &mut Context, hConsoleOutput: u32, lpInfo: u32) -> bool {
    let Some(info) = with_console(ctx, hConsoleOutput, Kind::Output, |c| {
        let s = |v: u32| i16::try_from(v).unwrap_or(i16::MAX);
        let fields: [i16; 11] = [
            s(WIDTH),
            s(HEIGHT),
            s(c.cursor.0),
            s(c.cursor.1),
            c.attr as i16,
            c.win[0],
            c.win[1],
            c.win[2],
            c.win[3],
            MAX_WINDOW[0].min(s(WIDTH)),
            MAX_WINDOW[1].min(s(HEIGHT)),
        ];
        Ok(fields)
    }) else {
        return false;
    };
    let bytes: Vec<u8> = info.iter().flat_map(|v| v.to_le_bytes()).collect();
    if !crate::guest::write_bytes(&mut ctx.memory, lpInfo, &bytes) {
        // Windows would fault writing the structure.
        crate::guest::bad_pointer("GetConsoleScreenBufferInfo", lpInfo);
        return false;
    }
    true
}

// provenance: wine-port programs/conhost/conhost.c set_output_info (SET_CONSOLE_OUTPUT_INFO_CURSOR_GEOM's checks) (LGPL-2.1-or-later)
/// SetConsoleCursorInfo: the cursor's height (1..=100 percent of a cell, else
/// ERROR_INVALID_PARAMETER) and visibility, from the CONSOLE_CURSOR_INFO at `lpInfo`.
// Wine: dlls/kernelbase/console.c SetConsoleCursorInfo -> programs/conhost/conhost.c
// set_output_info (SET_CONSOLE_OUTPUT_INFO_CURSOR_GEOM: size < 1 or > 100 is
// STATUS_INVALID_PARAMETER)
#[win32_derive::dllexport]
pub fn SetConsoleCursorInfo(ctx: &mut Context, hConsoleOutput: u32, lpInfo: u32) -> bool {
    let Some(raw) =
        crate::guest::bytes(&ctx.memory, lpInfo, 8).and_then(|b| <[u8; 8]>::try_from(b).ok())
    else {
        // Windows would fault reading the structure.
        crate::guest::bad_pointer("SetConsoleCursorInfo", lpInfo);
        return false;
    };
    let [a, b, c, d, e, f, g, h] = raw;
    let (size, visible) = (
        u32::from_le_bytes([a, b, c, d]),
        u32::from_le_bytes([e, f, g, h]),
    );
    with_console(ctx, hConsoleOutput, Kind::Output, |c| {
        if !(1..=100).contains(&size) {
            return Err(ERROR_INVALID_PARAMETER);
        }
        c.cursor_size = size;
        c.cursor_visible = visible != 0;
        Ok(())
    })
    .is_some()
}

// provenance: wine-port programs/conhost/conhost.c set_output_info (SET_CONSOLE_OUTPUT_INFO_CURSOR_POS's checks) (LGPL-2.1-or-later)
/// SetConsoleCursorPosition: the cursor to `dwCursorPosition`, which must be inside the buffer
/// (else ERROR_INVALID_PARAMETER).
// Wine: dlls/kernelbase/console.c SetConsoleCursorPosition -> conhost.c set_output_info
// (SET_CONSOLE_OUTPUT_INFO_CURSOR_POS: outside the buffer is STATUS_INVALID_PARAMETER)
#[win32_derive::dllexport]
pub fn SetConsoleCursorPosition(
    ctx: &mut Context,
    hConsoleOutput: u32,
    dwCursorPosition: u32,
) -> bool {
    let (x, y) = coord(dwCursorPosition);
    with_console(ctx, hConsoleOutput, Kind::Output, |c| {
        let (Ok(x), Ok(y)) = (u32::try_from(x), u32::try_from(y)) else {
            return Err(ERROR_INVALID_PARAMETER);
        };
        if x >= WIDTH || y >= HEIGHT {
            return Err(ERROR_INVALID_PARAMETER);
        }
        if c.cursor != (x, y) {
            c.cursor = (x, y);
            scroll_to_cursor(c);
        }
        Ok(())
    })
    .is_some()
}

/// SetConsoleTextAttribute: the attributes later text is written with (any WORD).
// Wine: dlls/kernelbase/console.c SetConsoleTextAttribute -> conhost.c set_output_info
// (SET_CONSOLE_OUTPUT_INFO_ATTR, unchecked)
#[win32_derive::dllexport]
pub fn SetConsoleTextAttribute(ctx: &mut Context, hConsoleOutput: u32, wAttributes: u32) -> bool {
    with_console(ctx, hConsoleOutput, Kind::Output, |c| {
        c.attr = wAttributes as u16; // a WORD argument: its low half
        Ok(())
    })
    .is_some()
}

// provenance: wine-port dlls/kernelbase/console.c FillConsoleOutputCharacterW; programs/conhost/conhost.c fill_output (LGPL-2.1-or-later)
/// FillConsoleOutputCharacterA: `nLength` cells from `dwWriteCoord` on set to `cCharacter`,
/// wrapping at the end of a row and stopping at the end of the buffer; the cells filled into
/// `lpNumberOfCharsWritten` (which must not be NULL: ERROR_INVALID_ACCESS). The cursor and
/// attributes are left alone.
// Wine: dlls/kernelbase/console.c FillConsoleOutputCharacterA -> FillConsoleOutputCharacterW
// (NULL written: ERROR_INVALID_ACCESS; *written = 0 first) -> conhost.c fill_output (a row
// at or past the buffer's height fills nothing; the start is min(y * width + x, the end), x and
// y unsigned; the count cut at the buffer's end)
#[win32_derive::dllexport]
pub fn FillConsoleOutputCharacterA(
    ctx: &mut Context,
    hConsoleOutput: u32,
    cCharacter: u32,
    nLength: u32,
    dwWriteCoord: u32,
    lpNumberOfCharsWritten: u32,
) -> bool {
    if lpNumberOfCharsWritten == 0 {
        super::set_last_error(ERROR_INVALID_ACCESS);
        return false;
    }
    if !crate::guest::write_bytes(&mut ctx.memory, lpNumberOfCharsWritten, &0u32.to_le_bytes()) {
        crate::guest::bad_pointer("FillConsoleOutputCharacterA", lpNumberOfCharsWritten);
        return false;
    }
    let (x, y) = coord(dwWriteCoord);
    // condrv_fill_output_params' x and y are unsigned ints (a negative COORD is huge), and
    // fill_output's y * width + x is unsigned int arithmetic: it wraps.
    let (x, y) = (i32::from(x) as u32, i32::from(y) as u32);
    let ch = cCharacter as u8; // a CHAR argument
    let Some(n) = with_console(ctx, hConsoleOutput, Kind::Output, |c| {
        let (w, h) = (WIDTH, HEIGHT);
        if y >= h {
            // Wine returns success without a count: the probe saw whatever the reply buffer
            // held (24); 0 here.
            return Ok(0);
        }
        let end = w.saturating_mul(h);
        let start = y.wrapping_mul(w).wrapping_add(x).min(end);
        let count = nLength.min(end.saturating_sub(start));
        let (Ok(s), Ok(n)) = (usize::try_from(start), usize::try_from(count)) else {
            return Ok(0);
        };
        if let Some(cells) = c.chars.get_mut(s..s.saturating_add(n)) {
            cells.fill(ch);
        }
        log::debug!("console: fill {n} x {:?} at ({x}, {y})", ch as char);
        Ok(count)
    }) else {
        return false;
    };
    crate::guest::write_bytes(&mut ctx.memory, lpNumberOfCharsWritten, &n.to_le_bytes());
    true
}

/// FlushConsoleInputBuffer: the console's pending input dropped (there is never any here).
// Wine: dlls/kernelbase/console.c FlushConsoleInputBuffer (IOCTL_CONDRV_FLUSH on an input
// handle; an output handle is refused)
#[win32_derive::dllexport]
pub fn FlushConsoleInputBuffer(ctx: &mut Context, hConsoleInput: u32) -> bool {
    with_console(ctx, hConsoleInput, Kind::Input, |_| Ok(())).is_some()
}

/// SetConsoleTitleA: the console's title (logged); FALSE with ERROR_INVALID_HANDLE without a
/// console.
// Wine: dlls/kernelbase/console.c SetConsoleTitleA -> SetConsoleTitleW (IOCTL_CONDRV_SET_TITLE
// on the process's console handle)
#[win32_derive::dllexport]
pub fn SetConsoleTitleA(ctx: &mut Context, lpConsoleTitle: u32) -> bool {
    let Some(title) = cstr(ctx, lpConsoleTitle) else {
        crate::guest::bad_pointer("SetConsoleTitleA", lpConsoleTitle);
        return false;
    };
    let mut c = console();
    let Some(c) = c.as_mut() else {
        drop(c);
        super::set_last_error(ERROR_INVALID_HANDLE);
        return false;
    };
    log::info!("console: title {:?}", String::from_utf8_lossy(&title));
    c.title = title;
    true
}

/// GetConsoleCursorInfo: the cursor's height and visibility into the CONSOLE_CURSOR_INFO at
/// `lpInfo` (NULL: ERROR_INVALID_ACCESS).
// provenance: wine-informed dlls/kernelbase/console.c GetConsoleCursorInfo
// Wine: dlls/kernelbase/console.c GetConsoleCursorInfo (the handle checked first, then a NULL
// info is ERROR_INVALID_ACCESS)
#[win32_derive::dllexport]
pub fn GetConsoleCursorInfo(ctx: &mut Context, hConsoleOutput: u32, lpInfo: u32) -> bool {
    let Some((size, visible)) = with_console(ctx, hConsoleOutput, Kind::Output, |c| {
        Ok((c.cursor_size, c.cursor_visible as u32))
    }) else {
        return false;
    };
    if lpInfo == 0 {
        super::set_last_error(ERROR_INVALID_ACCESS);
        return false;
    }
    let mut info = [0u8; 8];
    info[..4].copy_from_slice(&size.to_le_bytes());
    info[4..].copy_from_slice(&visible.to_le_bytes());
    if !crate::guest::write_bytes(&mut ctx.memory, lpInfo, &info) {
        crate::guest::bad_pointer("GetConsoleCursorInfo", lpInfo);
        return false;
    }
    true
}

/// The cells `[start, start + count)` a fill or write at (x, y) covers, wrapping at the end of a
/// row and cut at the end of the buffer; None when the row is past the buffer. As
/// FillConsoleOutputCharacterA (conhost.c fill_output / write_output).
fn span(x: i16, y: i16, count: u32) -> Option<(usize, usize)> {
    let (x, y) = (i32::from(x) as u32, i32::from(y) as u32);
    if y >= HEIGHT {
        return None;
    }
    let end = WIDTH.saturating_mul(HEIGHT);
    let start = y.wrapping_mul(WIDTH).wrapping_add(x).min(end);
    let n = count.min(end.saturating_sub(start));
    Some((usize::try_from(start).ok()?, usize::try_from(n).ok()?))
}

/// FillConsoleOutputAttribute: `nLength` cells from `dwWriteCoord` on given the attributes
/// `wAttribute`, as FillConsoleOutputCharacterA fills characters; the cells changed into
/// `lpNumberOfAttrsWritten` (NULL: ERROR_INVALID_ACCESS).
// provenance: wine-informed dlls/kernelbase/console.c FillConsoleOutputAttribute
// Wine: dlls/kernelbase/console.c FillConsoleOutputAttribute (CHAR_INFO_MODE_ATTR,
// IOCTL_CONDRV_FILL_OUTPUT: conhost.c fill_output as for characters)
#[win32_derive::dllexport]
pub fn FillConsoleOutputAttribute(
    ctx: &mut Context,
    hConsoleOutput: u32,
    wAttribute: u32,
    nLength: u32,
    dwWriteCoord: u32,
    lpNumberOfAttrsWritten: u32,
) -> bool {
    if lpNumberOfAttrsWritten == 0 {
        super::set_last_error(ERROR_INVALID_ACCESS);
        return false;
    }
    if !crate::guest::write_bytes(&mut ctx.memory, lpNumberOfAttrsWritten, &0u32.to_le_bytes()) {
        crate::guest::bad_pointer("FillConsoleOutputAttribute", lpNumberOfAttrsWritten);
        return false;
    }
    let (x, y) = coord(dwWriteCoord);
    let attr = wAttribute as u16; // a WORD argument
    let Some(n) = with_console(ctx, hConsoleOutput, Kind::Output, |c| {
        let Some((s, n)) = span(x, y, nLength) else {
            return Ok(0u32);
        };
        if let Some(cells) = c.attrs.get_mut(s..s.saturating_add(n)) {
            cells.fill(attr);
        }
        Ok(n as u32)
    }) else {
        return false;
    };
    crate::guest::write_bytes(&mut ctx.memory, lpNumberOfAttrsWritten, &n.to_le_bytes());
    true
}

/// WriteConsoleOutputCharacterA: the `nLength` characters at `lpCharacter` written into the cells
/// from `dwWriteCoord` on (wrapping at a row's end, cut at the buffer's end), leaving the cursor
/// and attributes alone; the count written into `lpNumberOfCharsWritten`. A NULL string with a
/// nonzero length, or a NULL count, is ERROR_INVALID_ACCESS.
// provenance: wine-informed dlls/kernelbase/console.c WriteConsoleOutputCharacterA, WriteConsoleOutputCharacterW
// Wine: dlls/kernelbase/console.c WriteConsoleOutputCharacterA -> WriteConsoleOutputCharacterW
// (IOCTL_CONDRV_WRITE_OUTPUT, CHAR_INFO_MODE_TEXT, width 0: conhost.c write_output wraps rows)
#[win32_derive::dllexport]
pub fn WriteConsoleOutputCharacterA(
    ctx: &mut Context,
    hConsoleOutput: u32,
    lpCharacter: u32,
    nLength: u32,
    dwWriteCoord: u32,
    lpNumberOfCharsWritten: u32,
) -> bool {
    if (nLength > 0 && lpCharacter == 0) || lpNumberOfCharsWritten == 0 {
        super::set_last_error(ERROR_INVALID_ACCESS);
        return false;
    }
    let text = match usize::try_from(nLength).ok().and_then(|n| crate::guest::bytes(&ctx.memory, lpCharacter, n)) {
        Some(b) => b.to_vec(),
        None if nLength == 0 => Vec::new(),
        None => {
            crate::guest::bad_pointer("WriteConsoleOutputCharacterA", lpCharacter);
            return false;
        }
    };
    if !crate::guest::write_bytes(&mut ctx.memory, lpNumberOfCharsWritten, &0u32.to_le_bytes()) {
        crate::guest::bad_pointer("WriteConsoleOutputCharacterA", lpNumberOfCharsWritten);
        return false;
    }
    let (x, y) = coord(dwWriteCoord);
    let Some(n) = with_console(ctx, hConsoleOutput, Kind::Output, |c| {
        // conhost.c write_output: a start column past the row (x >= width, x unsigned) writes
        // nothing.
        if i32::from(x) as u32 >= WIDTH {
            return Ok(0u32);
        }
        let Some((s, n)) = span(x, y, nLength) else {
            return Ok(0u32);
        };
        let n = n.min(text.len());
        if let (Some(cells), Some(src)) = (c.chars.get_mut(s..s.saturating_add(n)), text.get(..n)) {
            cells.copy_from_slice(src);
        }
        log::debug!("console: write {:?} at ({x}, {y})", String::from_utf8_lossy(text.get(..n).unwrap_or(&[])));
        Ok(n as u32)
    }) else {
        return false;
    };
    crate::guest::write_bytes(&mut ctx.memory, lpNumberOfCharsWritten, &n.to_le_bytes());
    true
}

/// WriteConsoleW: on the console's screen buffer, the text goes to the log (as WriteConsoleA) and
/// the count is `nNumberOfCharsToWrite`; another handle is FALSE with ERROR_INVALID_HANDLE.
// provenance: wine-informed dlls/kernelbase/console.c WriteConsoleW
// Wine: dlls/kernelbase/console.c WriteConsoleW (*written = ret ? length : 0)
#[win32_derive::dllexport]
pub fn WriteConsoleW(
    ctx: &mut Context,
    hConsoleOutput: u32,
    lpBuffer: u32,
    nNumberOfCharsToWrite: u32,
    lpNumberOfCharsWritten: u32,
    _lpReserved: u32,
) -> bool {
    // Not the console's screen buffer (or no console): FALSE, ERROR_INVALID_HANDLE (Wine:
    // console_ioctl refuses it; C runtimes then write with WriteFile).
    if with_console(ctx, hConsoleOutput, Kind::Output, |_| Ok(())).is_none() {
        if lpNumberOfCharsWritten != 0 {
            crate::guest::write_bytes(&mut ctx.memory, lpNumberOfCharsWritten, &0u32.to_le_bytes());
        }
        return false;
    }
    let n = nNumberOfCharsToWrite.min(1 << 16) as usize;
    let Some(bytes) = crate::guest::bytes(&ctx.memory, lpBuffer, n.saturating_mul(2)) else {
        super::set_last_error(998); // ERROR_NOACCESS
        return false;
    };
    let units: Vec<u16> = bytes.chunks_exact(2).map(|c| u16::from_le_bytes(c.try_into().unwrap_or([0, 0]))).collect();
    log::info!("console: {}", String::from_utf16_lossy(&units).trim_end());
    if lpNumberOfCharsWritten != 0 {
        crate::guest::write_bytes(&mut ctx.memory, lpNumberOfCharsWritten, &nNumberOfCharsToWrite.to_le_bytes());
    }
    true
}

/// ReadConsoleW: no console input is ever available here: *count 0, FALSE with
/// ERROR_INVALID_HANDLE (as ReadConsoleA). Wine's would block on the console's input.
// provenance: wine-informed dlls/kernelbase/console.c ReadConsoleW
#[win32_derive::dllexport]
pub fn ReadConsoleW(
    ctx: &mut Context,
    _hConsoleInput: u32,
    _lpBuffer: u32,
    _nNumberOfCharsToRead: u32,
    lpNumberOfCharsRead: u32,
    _pInputControl: u32,
) -> bool {
    crate::faked::faked!("kernel32", "ReadConsoleW: no console input (ERROR_INVALID_HANDLE)");
    if lpNumberOfCharsRead != 0 {
        crate::guest::write_bytes(&mut ctx.memory, lpNumberOfCharsRead, &0u32.to_le_bytes());
    }
    super::set_last_error(ERROR_INVALID_HANDLE);
    false
}

/// ReadConsoleInputW: no console input here: *count 0, FALSE with ERROR_INVALID_HANDLE (as
/// ReadConsoleInputA). Wine's would block until an event arrives.
// provenance: wine-informed dlls/kernelbase/console.c ReadConsoleInputW
#[win32_derive::dllexport]
pub fn ReadConsoleInputW(
    ctx: &mut Context,
    _hConsoleInput: u32,
    _lpBuffer: u32,
    _nLength: u32,
    lpNumberOfEventsRead: u32,
) -> bool {
    crate::faked::faked!("kernel32", "ReadConsoleInputW: no console input (ERROR_INVALID_HANDLE)");
    if lpNumberOfEventsRead != 0 {
        crate::guest::write_bytes(&mut ctx.memory, lpNumberOfEventsRead, &0u32.to_le_bytes());
    }
    super::set_last_error(ERROR_INVALID_HANDLE);
    false
}

#[cfg(test)]
#[path = "console_tests.rs"]
mod console_tests;

#[cfg(test)]
#[path = "console_more_tests.rs"]
mod console_more_tests;

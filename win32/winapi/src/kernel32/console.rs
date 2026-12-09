// provenance-file: wine-informed dlls/kernelbase/console.c; programs/conhost/conhost.c (the ported rules are in console_wine.rs)
//! The console a GUI program opens for itself (AllocConsole): Jedi Knight's debug console, and
//! the like. A browser has no console window, so this one lives in memory: a screen buffer of
//! Wine's size, its cursor, attributes and title, which the calls below read and change as
//! Wine's conhost does, its title and fills logged. Nothing is ever shown.
//!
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

use super::console_wine;

/// winerror.h.
const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_ACCESS_DENIED: u32 = 5;
const ERROR_INVALID_ACCESS: u32 = 12;
const ERROR_INVALID_PARAMETER: u32 = 87;

/// The screen buffer conhost makes (Wine 12, as the probe records it): 80 x 150, the window the
/// top 80 x 25, attributes 0x0f (bright white on black), the largest window 80 x 46 (what Wine
/// fits on the probe's display), the cursor 25% high and visible.
pub(super) const WIDTH: u32 = 80;
pub(super) const HEIGHT: u32 = 150;
const WINDOW: [i16; 4] = [0, 0, 79, 24]; // left, top, right, bottom
const MAX_WINDOW: [i16; 2] = [80, 46];
const DEFAULT_ATTR: u16 = 0x0f;
const DEFAULT_CURSOR_SIZE: u32 = 25;

pub(super) struct Console {
    pub(super) chars: Vec<u8>,
    pub(super) cursor: (u32, u32),
    attr: u16,
    cursor_size: u32,
    cursor_visible: bool,
    title: Vec<u8>,
    /// The window onto the buffer: left, top, right, bottom (it follows the cursor).
    pub(super) win: [i16; 4],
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

// provenance: wine-informed dlls/kernelbase/console.c AllocConsole, alloc_console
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

// provenance: wine-informed dlls/kernelbase/console.c FreeConsole
/// FreeConsole: the process's console is gone (TRUE, with or without one).
// Wine: dlls/kernelbase/console.c FreeConsole
#[win32_derive::dllexport]
pub fn FreeConsole(_ctx: &mut Context) -> bool {
    if console().take().is_some() {
        log::info!("console: freed");
    }
    true
}

// provenance: wine-informed dlls/kernelbase/console.c GetConsoleScreenBufferInfo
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

// provenance: wine-informed dlls/kernelbase/console.c SetConsoleCursorInfo
/// SetConsoleCursorInfo: the cursor's height (as a short, 1..=100 percent of a cell, else
/// ERROR_INVALID_PARAMETER: console_wine::cursor_size) and visibility, from the CONSOLE_CURSOR_INFO at `lpInfo`.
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
        let size = console_wine::cursor_size(size).ok_or(ERROR_INVALID_PARAMETER)?;
        c.cursor_size = size;
        c.cursor_visible = visible != 0;
        Ok(())
    })
    .is_some()
}

// provenance: wine-informed dlls/kernelbase/console.c SetConsoleCursorPosition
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
        let pos = console_wine::cursor_pos(x, y).ok_or(ERROR_INVALID_PARAMETER)?;
        if c.cursor != pos {
            c.cursor = pos;
            console_wine::scroll_to_cursor(c);
        }
        Ok(())
    })
    .is_some()
}

// provenance: wine-informed dlls/kernelbase/console.c SetConsoleTextAttribute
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

// provenance: wine-informed dlls/kernelbase/console.c FillConsoleOutputCharacterA, FillConsoleOutputCharacterW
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
        let n = console_wine::fill_output(c, x, y, nLength, ch).unwrap_or_else(|| {
            // Wine answers success with no count (the probe saw whatever its reply buffer
            // held); 0 here.
            crate::faked::faked!(
                "kernel32",
                "FillConsoleOutputCharacterA past the buffer's last row: 0 written (Wine reports an unset count)"
            );
            0
        });
        log::debug!("console: fill {n} x {:?} at ({x}, {y})", ch as char);
        Ok(n)
    }) else {
        return false;
    };
    crate::guest::write_bytes(&mut ctx.memory, lpNumberOfCharsWritten, &n.to_le_bytes());
    true
}

// provenance: wine-informed dlls/kernelbase/console.c FlushConsoleInputBuffer
/// FlushConsoleInputBuffer: the console's pending input dropped (there is never any here).
// Wine: dlls/kernelbase/console.c FlushConsoleInputBuffer (IOCTL_CONDRV_FLUSH on an input
// handle; an output handle is refused)
#[win32_derive::dllexport]
pub fn FlushConsoleInputBuffer(ctx: &mut Context, hConsoleInput: u32) -> bool {
    with_console(ctx, hConsoleInput, Kind::Input, |_| Ok(())).is_some()
}

// provenance: wine-informed dlls/kernelbase/console.c SetConsoleTitleA, SetConsoleTitleW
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

#[cfg(test)]
#[path = "console_tests.rs"]
mod console_tests;

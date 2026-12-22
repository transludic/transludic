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
//!   calls AllocConsole), reported once (CreateConsoleScreenBuffer's own line for it), except a
//!   child of a process with a console here, which starts with a copy of it (console_inherit.rs).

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
pub(super) const MAX_WINDOW: [i16; 2] = [80, 46];
const DEFAULT_ATTR: u16 = 0x0f;
const DEFAULT_CURSOR_SIZE: u32 = 25;

pub(super) struct Console {
    pub(super) chars: Vec<u8>,
    /// Each cell's attributes (FillConsoleOutputAttribute), DEFAULT_ATTR at first.
    pub(super) attrs: Vec<u16>,
    pub(super) cursor: (u32, u32),
    pub(super) attr: u16,
    pub(super) cursor_size: u32,
    pub(super) cursor_visible: bool,
    pub(super) title: Vec<u8>,
    /// The window onto the buffer: left, top, right, bottom (it follows the cursor).
    pub(super) win: [i16; 4],
    /// The screen buffer's mode (GetConsoleMode on it): conhost's processed output and wrap at
    /// end of line to start with.
    pub(super) mode: u32,
    /// The console input's mode (GetConsoleMode on the input handle; only the first buffer's
    /// is used).
    pub(super) input_mode: u32,
    /// The console's input and output code pages (GetConsoleCP, GetConsoleOutputCP), GetOEMCP's
    /// at first; SetConsoleCP / SetConsoleOutputCP change them (console_cp.rs).
    pub(super) input_cp: u32,
    pub(super) output_cp: u32,
    /// The input records WriteConsoleInputW queued (INPUT_RECORD, 20 bytes each).
    input: std::collections::VecDeque<[u8; 20]>,
    /// A manual-reset event, set while input is queued: waits on the input handle wait on it.
    input_event: u32,
}

/// conhost's input mode for a new console: processed, line, echo, mouse, insert, quick edit,
/// extended flags and auto position (Wine: programs/conhost/conhost.c main, console.mode).
const DEFAULT_INPUT_MODE: u32 = 0x1f7;

impl Console {
    /// A blank screen buffer: `attr` its attributes, `win` its window.
    fn new(attr: u16, win: [i16; 4]) -> Console {
        Console {
            chars: vec![b' '; (WIDTH * HEIGHT) as usize],
            attrs: vec![attr; (WIDTH * HEIGHT) as usize],
            cursor: (0, 0),
            attr,
            cursor_size: DEFAULT_CURSOR_SIZE,
            cursor_visible: true,
            title: Vec::new(),
            win,
            mode: console_wine::ENABLE_PROCESSED_OUTPUT | console_wine::ENABLE_WRAP_AT_EOL_OUTPUT,
            input_mode: DEFAULT_INPUT_MODE,
            // Wine: programs/conhost/conhost.c main (console.input_cp = console.output_cp =
            // GetOEMCP(): 437 here, nls.rs)
            input_cp: 437,
            output_cp: 437,
            input: std::collections::VecDeque::new(),
            input_event: 0,
        }
    }
}

/// The screen buffers CreateConsoleScreenBuffer made, by handle (handles reserved in kernel32's
/// handle table, so no object shares the number). They go with FreeConsole or CloseHandle.
static BUFFERS: std::sync::Mutex<Vec<(u32, Console)>> = std::sync::Mutex::new(Vec::new());

fn buffers() -> std::sync::MutexGuard<'static, Vec<(u32, Console)>> {
    BUFFERS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Whether `h` is a screen buffer CreateConsoleScreenBuffer made.
pub(super) fn is_created_buffer(h: u32) -> bool {
    h != 0 && buffers().iter().any(|(b, _)| *b == h)
}

/// CloseHandle of a created screen buffer: TRUE if `h` was one.
pub(super) fn close_buffer(h: u32) -> bool {
    let mut b = buffers();
    let before = b.len();
    b.retain(|(bh, _)| *bh != h);
    b.len() != before
}

/// The event a wait on the console's input handle waits on instead (set while input is
/// queued), if `h` is that handle and there is a console.
pub(crate) fn input_wait_handle(h: u32) -> Option<u32> {
    if kind(h) != Kind::Input {
        return None;
    }
    console()
        .as_ref()
        .map(|c| c.input_event)
        .filter(|&e| e != 0)
}

/// WriteFile on a console screen buffer: the bytes written as WriteConsoleA writes them. FALSE
/// if `h` is no screen buffer (or there is no console).
pub(super) fn write_file(h: u32, bytes: &[u8]) -> bool {
    let mut guard = console();
    let Some(main) = guard.as_mut() else {
        return false;
    };
    if kind(h) == Kind::Output {
        console_wine::write_console(main, bytes);
        return true;
    }
    let mut b = buffers();
    match b.iter_mut().find(|(bh, _)| *bh == h) {
        Some((_, c)) => {
            console_wine::write_console(c, bytes);
            true
        }
        None => false,
    }
}

static CONSOLE: std::sync::Mutex<Option<Console>> = std::sync::Mutex::new(None);

/// Whether the program has a console (AllocConsole and no FreeConsole since).
pub(super) fn exists() -> bool {
    console().is_some()
}

fn console() -> std::sync::MutexGuard<'static, Option<Console>> {
    CONSOLE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// `f` on the process's console (the one AllocConsole made), None without one.
pub(super) fn with_main<T>(f: impl FnOnce(&mut Console) -> T) -> Option<T> {
    console().as_mut().map(f)
}

/// What a handle is to the console: its screen buffer (the standard output or error handle it
/// starts with, which CreateFile("CONOUT$") also returns), its input, or neither. Only the
/// console's own handles count: a file installed with SetStdHandle isn't a console (the MS CRT
/// tells a console from a file by GetConsoleMode on the standard handle).
#[derive(PartialEq)]
pub(super) enum Kind {
    Output,
    Input,
    None,
}

pub(super) fn kind(h: u32) -> Kind {
    let [input, output, error] = super::file::CONSOLE_HANDLES;
    if h == 0 {
        Kind::None
    } else if h == output || h == error {
        Kind::Output
    } else if h == input {
        Kind::Input
    } else {
        Kind::None
    }
}

/// The console, if `h` is its handle of the kind wanted; else ERROR_INVALID_HANDLE (Wine:
/// console_ioctl on a handle that isn't a console's, or of the other kind: conhost refuses the
/// ioctl, STATUS_INVALID_HANDLE).
pub(super) fn with_console<T>(
    _ctx: &mut Context,
    h: u32,
    want: Kind,
    f: impl FnOnce(&mut Console) -> Result<T, u32>,
) -> Option<T> {
    let k = kind(h);
    let mut guard = console();
    let created = guard.is_some() && k == Kind::None && want == Kind::Output && h != 0;
    let mut b = buffers();
    let result = match guard.as_mut() {
        Some(_) if created && b.iter().any(|(bh, _)| *bh == h) => {
            match b.iter_mut().find(|(bh, _)| *bh == h) {
                Some((_, c)) => f(c),
                None => Err(ERROR_INVALID_HANDLE),
            }
        }
        Some(c) if k == want => f(c),
        None if k != Kind::None => {
            // A GUI process gets this answer on Windows too (no console: ERROR_INVALID_HANDLE),
            // and the CRT's _write probes GetConsoleMode(stdout) on every printf, since
            // GetFileType says FILE_TYPE_CHAR: so the mark is soft, never a strict-mode stop,
            // as CreateFile(CONOUT$)'s is (file.rs console_device; issue 2254).
            // Wine: dlls/kernelbase/console.c GetConsoleMode (console_ioctl on a handle that is
            // no console: STATUS_INVALID_HANDLE)
            crate::faked::faked!(
                kind: "differs",
                "kernel32",
                "console call on a standard handle before AllocConsole: ERROR_INVALID_HANDLE (a console program's inherited console isn't modelled)"
            );
            Err(ERROR_INVALID_HANDLE)
        }
        _ => Err(ERROR_INVALID_HANDLE),
    };
    drop(b);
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
pub(super) fn coord(c: u32) -> (i16, i16) {
    let [x0, x1, y0, y1] = c.to_le_bytes();
    (i16::from_le_bytes([x0, x1]), i16::from_le_bytes([y0, y1]))
}

// provenance: wine-informed dlls/kernelbase/console.c AllocConsole, alloc_console
/// AllocConsole: a new console (in memory here); FALSE with ERROR_ACCESS_DENIED if the process
/// has one already.
// Wine: dlls/kernelbase/console.c AllocConsole -> alloc_console (a console already open:
// ERROR_ACCESS_DENIED; the title is the startup info's or the module's file name)
#[win32_derive::dllexport]
pub fn AllocConsole(ctx: &mut Context) -> bool {
    let c = console();
    if c.is_some() {
        drop(c);
        super::set_last_error(ERROR_ACCESS_DENIED);
        return false;
    }
    crate::faked::faked!(
        "kernel32",
        "AllocConsole: an in-memory console without a window (its title and fills go to the log)"
    );
    let mut new = Console::new(DEFAULT_ATTR, WINDOW);
    // (Not under the console's lock: the event is a handle-table object.)
    drop(c);
    new.input_event =
        super::CreateEventA(ctx, crate::Ptr::new(0), true, false, crate::Ptr::new(0)).to_raw();
    let reference = new.input_event;
    let mut c = console();
    *c = Some(new);
    log::info!("console: allocated ({WIDTH}x{HEIGHT})");
    drop(c);
    super::console_inherit::set_peb_console(ctx, reference);
    // Wine: alloc_console ends SetLastError( ERROR_SUCCESS ).
    super::set_last_error(0);
    true
}

// provenance: wine-informed dlls/kernelbase/console.c FreeConsole
/// FreeConsole: the process's console is gone (TRUE, with or without one).
// Wine: dlls/kernelbase/console.c FreeConsole
#[win32_derive::dllexport]
pub fn FreeConsole(ctx: &mut Context) -> bool {
    let old = console().take();
    super::console_inherit::set_peb_console(ctx, 0);
    super::console_echo::set_inherited(false);
    if let Some(old) = old {
        log::info!("console: freed");
        buffers().clear();
        if old.input_event != 0 {
            super::CloseHandle(ctx, crate::HANDLE::from_raw(old.input_event));
        }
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
        // Wine passes bVisible to condrv's cursor_visible, a short: only the low 16 bits count
        // (issue 1135: {25, 0x10000} hides the cursor).
        c.cursor_visible = visible as u16 != 0;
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
            // A deliberate difference (issue 1136): soft, never a strict-mode stop.
            crate::faked::faked!(
                kind: "differs",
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
    let Some(event) = with_console(ctx, hConsoleInput, Kind::Input, |c| {
        c.input.clear();
        Ok(c.input_event)
    }) else {
        return false;
    };
    super::ResetEvent(ctx, crate::HANDLE::from_raw(event));
    true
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
    let mut info = Vec::with_capacity(8);
    info.extend_from_slice(&size.to_le_bytes());
    info.extend_from_slice(&visible.to_le_bytes());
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
    let text = match usize::try_from(nLength)
        .ok()
        .and_then(|n| crate::guest::bytes(&ctx.memory, lpCharacter, n))
    {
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
        if let Some(cells) = c.chars.get_mut(s..s.saturating_add(n)) {
            for (cell, b) in cells.iter_mut().zip(text.iter().copied()) {
                *cell = b;
            }
        }
        log::debug!(
            "console: write {:?} at ({x}, {y})",
            String::from_utf8_lossy(text.get(..n).unwrap_or(&[]))
        );
        Ok(n as u32)
    }) else {
        return false;
    };
    crate::guest::write_bytes(&mut ctx.memory, lpNumberOfCharsWritten, &n.to_le_bytes());
    true
}

/// WriteConsoleW: on the console's screen buffer, the text goes to the host's stdout (an
/// inherited console's own buffer: console_echo.rs) or the log, as WriteConsoleA's, and the
/// count is `nNumberOfCharsToWrite`; another handle is FALSE with ERROR_INVALID_HANDLE.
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
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes(c.try_into().unwrap_or([0, 0])))
        .collect();
    let cells: Vec<u8> = units.iter().map(|&u| to_oem(u)).collect();
    with_console(ctx, hConsoleOutput, Kind::Output, |c| {
        console_wine::write_console(c, &cells);
        Ok(())
    });
    // An inherited console's own screen buffer: the host's stdout (console_echo.rs); else the log.
    if !super::console_echo::echo_wide(hConsoleOutput, &units) {
        log::info!("console: {}", String::from_utf16_lossy(&units).trim_end());
    }
    if lpNumberOfCharsWritten != 0 {
        crate::guest::write_bytes(
            &mut ctx.memory,
            lpNumberOfCharsWritten,
            &nNumberOfCharsToWrite.to_le_bytes(),
        );
    }
    true
}

/// ReadConsoleW: a length past INT_MAX is ERROR_NOT_ENOUGH_MEMORY; otherwise no console input
/// is ever available here: *count 0, FALSE with
/// ERROR_INVALID_HANDLE (as ReadConsoleA). Wine's would block on the console's input.
// provenance: wine-informed dlls/kernelbase/console.c ReadConsoleW
#[win32_derive::dllexport]
pub fn ReadConsoleW(
    ctx: &mut Context,
    _hConsoleInput: u32,
    _lpBuffer: u32,
    nNumberOfCharsToRead: u32,
    lpNumberOfCharsRead: u32,
    _pInputControl: u32,
) -> bool {
    // Wine: dlls/kernelbase/console.c ReadConsoleW (length > INT_MAX: ERROR_NOT_ENOUGH_MEMORY,
    // *count untouched; Windows 8 and 10 say ERROR_NOACCESS: console.c test_ReadConsole).
    if nNumberOfCharsToRead > i32::MAX as u32 {
        super::set_last_error(8); // ERROR_NOT_ENOUGH_MEMORY
        return false;
    }
    crate::faked::faked!(
        "kernel32",
        "ReadConsoleW: no console input (ERROR_INVALID_HANDLE)"
    );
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
    crate::faked::faked!(
        "kernel32",
        "ReadConsoleInputW: no console input (ERROR_INVALID_HANDLE)"
    );
    if lpNumberOfEventsRead != 0 {
        crate::guest::write_bytes(&mut ctx.memory, lpNumberOfEventsRead, &0u32.to_le_bytes());
    }
    super::set_last_error(ERROR_INVALID_HANDLE);
    false
}

/// A cell's character as UTF-16: the cells hold code page 437 (GetConsoleOutputCP).
fn to_wide(b: u8) -> u16 {
    match b.checked_sub(0x80) {
        Some(i) => super::cp437::HIGH
            .get(usize::from(i))
            .copied()
            .unwrap_or(0x3f),
        None => u16::from(b),
    }
}

/// A UTF-16 character as a code page 437 cell: its byte, a best-fit byte, else '?'.
fn to_oem(w: u16) -> u8 {
    if w < 0x80 {
        return w as u8;
    }
    if let Some(i) = super::cp437::HIGH.iter().position(|&h| h == w) {
        return 0x80u8.wrapping_add(i as u8);
    }
    if let Some(&(_, b)) = super::cp437::BEST_FIT.iter().find(|&&(u, _)| u == w) {
        return b;
    }
    crate::faked::faked!(
        kind: "differs",
        "kernel32",
        "console: the screen buffer holds code page 437 cells; a character outside it is '?'"
    );
    b'?'
}

/// WriteConsoleA's text as conhost writes it (console_wine::write_console). The bytes are code
/// page 437, the console's output code page, as the cells hold them.
pub(super) fn write_console_a(ctx: &mut Context, h: u32, bytes: &[u8]) -> bool {
    with_console(ctx, h, Kind::Output, |c| {
        console_wine::write_console(c, bytes);
        Ok(())
    })
    .is_some()
}

const ENABLE_ECHO_INPUT: u32 = 0x4;
const ENABLE_LINE_INPUT: u32 = 0x2;

// provenance: wine-informed dlls/kernelbase/console.c GetConsoleMode; programs/conhost/conhost.c (IOCTL_CONDRV_GET_MODE)
/// GetConsoleMode: the screen buffer's output mode, or the console's input mode; any other
/// handle (and no console) is ERROR_INVALID_HANDLE with *mode untouched.
// Wine: dlls/kernelbase/console.c GetConsoleMode (IOCTL_CONDRV_GET_MODE: conhost answers on a
// screen buffer with its mode and on the input with the console's)
#[win32_derive::dllexport]
pub fn GetConsoleMode(ctx: &mut Context, hConsoleHandle: u32, lpMode: u32) -> bool {
    let mode = if kind(hConsoleHandle) == Kind::Input {
        with_console(ctx, hConsoleHandle, Kind::Input, |c| Ok(c.input_mode))
    } else {
        with_console(ctx, hConsoleHandle, Kind::Output, |c| Ok(c.mode))
    };
    let Some(mode) = mode else {
        return false;
    };
    if !crate::guest::write_bytes(&mut ctx.memory, lpMode, &mode.to_le_bytes()) {
        crate::guest::bad_pointer("GetConsoleMode", lpMode);
        super::set_last_error(998); // ERROR_NOACCESS
        return false;
    }
    true
}

// provenance: wine-informed dlls/kernelbase/console.c SetConsoleMode; programs/conhost/conhost.c (IOCTL_CONDRV_SET_MODE)
/// SetConsoleMode: the screen buffer's or the input's mode, as given (conhost keeps any value);
/// any other handle is ERROR_INVALID_HANDLE.
// Wine: dlls/kernelbase/console.c SetConsoleMode -> conhost.c IOCTL_CONDRV_SET_MODE
#[win32_derive::dllexport]
pub fn SetConsoleMode(ctx: &mut Context, hConsoleHandle: u32, dwMode: u32) -> bool {
    if kind(hConsoleHandle) == Kind::Input {
        if dwMode & ENABLE_ECHO_INPUT != 0 && dwMode & ENABLE_LINE_INPUT == 0 {
            log::debug!("SetConsoleMode: echo without line input (kept, as conhost does)");
        }
        return with_console(ctx, hConsoleHandle, Kind::Input, |c| {
            c.input_mode = dwMode;
            Ok(())
        })
        .is_some();
    }
    with_console(ctx, hConsoleHandle, Kind::Output, |c| {
        c.mode = dwMode;
        Ok(())
    })
    .is_some()
}

/// The cells ReadConsoleOutputCharacter/Attribute read: from (x, y) on, rows wrapping, up to
/// the buffer's end; none if the start is outside the buffer.
// Wine: programs/conhost/conhost.c read_output (CHAR_INFO_MODE_TEXT / _ATTR)
fn read_span(x: i16, y: i16, length: u32) -> std::ops::Range<usize> {
    let (x, y) = (i32::from(x) as u32, i32::from(y) as u32);
    if x >= WIDTH || y >= HEIGHT {
        return 0..0;
    }
    // (x < WIDTH and y < HEIGHT: no overflow.)
    let start = y.wrapping_mul(WIDTH).wrapping_add(x);
    let n = WIDTH.wrapping_mul(HEIGHT).saturating_sub(start).min(length) as usize;
    let start = start as usize;
    start..start.saturating_add(n)
}

/// ReadConsoleOutputCharacterA/W and ReadConsoleOutputAttribute: the cells' characters (as
/// `wide` UTF-16 or code page 437 bytes) or attributes into `buffer`, their number into
/// `count` (NULL: ERROR_INVALID_ACCESS).
fn read_output(
    ctx: &mut Context,
    name: &str,
    h: u32,
    buffer: u32,
    length: u32,
    coord_: u32,
    count: u32,
    what: u8,
) -> bool {
    if count == 0 {
        super::set_last_error(ERROR_INVALID_ACCESS);
        return false;
    }
    let (x, y) = coord(coord_);
    let Some(bytes) = with_console(ctx, h, Kind::Output, |c| {
        let r = read_span(x, y, length);
        let n = r.len();
        let out: Vec<u8> = match what {
            b'A' => c.chars.get(r).unwrap_or(&[]).to_vec(),
            b'W' => c
                .chars
                .get(r)
                .unwrap_or(&[])
                .iter()
                .flat_map(|&b| to_wide(b).to_le_bytes())
                .collect(),
            _ => c
                .attrs
                .get(r)
                .unwrap_or(&[])
                .iter()
                .flat_map(|a| a.to_le_bytes())
                .collect(),
        };
        Ok((n as u32, out))
    }) else {
        if !crate::guest::write_bytes(&mut ctx.memory, count, &0u32.to_le_bytes()) {
            crate::guest::bad_pointer(name, count);
        }
        return false;
    };
    let (n, out) = bytes;
    if !crate::guest::write_bytes(&mut ctx.memory, buffer, &out) {
        crate::guest::bad_pointer(name, buffer);
        super::set_last_error(998); // ERROR_NOACCESS
        return false;
    }
    if !crate::guest::write_bytes(&mut ctx.memory, count, &n.to_le_bytes()) {
        crate::guest::bad_pointer(name, count);
        return false;
    }
    true
}

// provenance: wine-informed dlls/kernelbase/console.c ReadConsoleOutputCharacterA
// Wine: dlls/kernelbase/console.c ReadConsoleOutputCharacterA (W, then to GetConsoleOutputCP)
#[win32_derive::dllexport]
pub fn ReadConsoleOutputCharacterA(
    ctx: &mut Context,
    hConsoleOutput: u32,
    lpCharacter: u32,
    nLength: u32,
    dwReadCoord: u32,
    lpNumberOfCharsRead: u32,
) -> bool {
    read_output(
        ctx,
        "ReadConsoleOutputCharacterA",
        hConsoleOutput,
        lpCharacter,
        nLength,
        dwReadCoord,
        lpNumberOfCharsRead,
        b'A',
    )
}

// provenance: wine-informed dlls/kernelbase/console.c ReadConsoleOutputCharacterW
// Wine: dlls/kernelbase/console.c ReadConsoleOutputCharacterW (IOCTL_CONDRV_READ_OUTPUT, text)
#[win32_derive::dllexport]
pub fn ReadConsoleOutputCharacterW(
    ctx: &mut Context,
    hConsoleOutput: u32,
    lpCharacter: u32,
    nLength: u32,
    dwReadCoord: u32,
    lpNumberOfCharsRead: u32,
) -> bool {
    read_output(
        ctx,
        "ReadConsoleOutputCharacterW",
        hConsoleOutput,
        lpCharacter,
        nLength,
        dwReadCoord,
        lpNumberOfCharsRead,
        b'W',
    )
}

// provenance: wine-informed dlls/kernelbase/console.c ReadConsoleOutputAttribute
// Wine: dlls/kernelbase/console.c ReadConsoleOutputAttribute (IOCTL_CONDRV_READ_OUTPUT, attributes)
#[win32_derive::dllexport]
pub fn ReadConsoleOutputAttribute(
    ctx: &mut Context,
    hConsoleOutput: u32,
    lpAttribute: u32,
    nLength: u32,
    dwReadCoord: u32,
    lpNumberOfAttrsRead: u32,
) -> bool {
    read_output(
        ctx,
        "ReadConsoleOutputAttribute",
        hConsoleOutput,
        lpAttribute,
        nLength,
        dwReadCoord,
        lpNumberOfAttrsRead,
        b'a',
    )
}

// provenance: wine-informed dlls/kernelbase/console.c WriteConsoleOutputAttribute
/// WriteConsoleOutputAttribute: `nLength` attributes from `dwWriteCoord` on, rows wrapping, up
/// to the buffer's end; the number written into `lpNumberOfAttrsWritten`.
// Wine: dlls/kernelbase/console.c WriteConsoleOutputAttribute (CHAR_INFO_MODE_ATTR, width 0:
// conhost.c write_output; NULL attributes with a length, or NULL count: ERROR_INVALID_ACCESS)
#[win32_derive::dllexport]
pub fn WriteConsoleOutputAttribute(
    ctx: &mut Context,
    hConsoleOutput: u32,
    lpAttribute: u32,
    nLength: u32,
    dwWriteCoord: u32,
    lpNumberOfAttrsWritten: u32,
) -> bool {
    if (nLength > 0 && lpAttribute == 0) || lpNumberOfAttrsWritten == 0 {
        super::set_last_error(ERROR_INVALID_ACCESS);
        return false;
    }
    let len = nLength.min(WIDTH * HEIGHT);
    let size = (len as usize).saturating_mul(2);
    let Some(raw) = crate::guest::bytes(&ctx.memory, lpAttribute, size).map(<[u8]>::to_vec) else {
        crate::guest::bad_pointer("WriteConsoleOutputAttribute", lpAttribute);
        super::set_last_error(998); // ERROR_NOACCESS
        return false;
    };
    let (x, y) = coord(dwWriteCoord);
    let Some(n) = with_console(ctx, hConsoleOutput, Kind::Output, |c| {
        let r = read_span(x, y, len);
        let n = r.len();
        if let Some(cells) = c.attrs.get_mut(r) {
            for (cell, a) in cells.iter_mut().zip(raw.chunks_exact(2)) {
                *cell = a.try_into().map(u16::from_le_bytes).unwrap_or(0);
            }
        }
        Ok(n as u32)
    }) else {
        return false;
    };
    crate::guest::write_bytes(&mut ctx.memory, lpNumberOfAttrsWritten, &n.to_le_bytes());
    true
}

const CONSOLE_TEXTMODE_BUFFER: u32 = 1;
/// The attributes of a new screen buffer's cells: white on black (Wine: conhost.c
/// empty_char_info).
const EMPTY_CELL_ATTR: u16 = 0x0007;

// provenance: wine-informed dlls/kernelbase/console.c CreateConsoleScreenBuffer; programs/conhost/conhost.c create_screen_buffer
/// CreateConsoleScreenBuffer: a new text-mode screen buffer of the console's size, every cell a
/// space with attributes 0x0007, its current attributes and window size the first buffer's, its
/// cursor 25 high and visible; flags other than CONSOLE_TEXTMODE_BUFFER, or data, are
/// ERROR_INVALID_PARAMETER; without a console ERROR_INVALID_HANDLE (faked!: a console program's
/// inherited console isn't modelled). The handle closes with CloseHandle.
// Wine: dlls/kernelbase/console.c CreateConsoleScreenBuffer (NtCreateFile of
// \Device\ConDrv\ScreenBuffer; server/console.c console_device_lookup_name 1407-1412: no
// console is STATUS_INVALID_HANDLE); conhost.c create_screen_buffer (cursor_size 25 and visible,
// 90-91; the active buffer's attr and window, 96-101; every cell empty_char_info {' ', 0x0007},
// 32 and 146-148)
#[win32_derive::dllexport]
pub fn CreateConsoleScreenBuffer(
    _ctx: &mut Context,
    _dwDesiredAccess: u32,
    _dwShareMode: u32,
    _lpSecurityAttributes: u32,
    dwFlags: u32,
    lpScreenBufferData: u32,
) -> u32 {
    if dwFlags != CONSOLE_TEXTMODE_BUFFER || lpScreenBufferData != 0 {
        super::set_last_error(ERROR_INVALID_PARAMETER);
        return u32::MAX;
    }
    let guard = console();
    let Some(main) = guard.as_ref() else {
        drop(guard);
        crate::faked::faked!(
            "kernel32",
            "CreateConsoleScreenBuffer before AllocConsole: ERROR_INVALID_HANDLE (a console program's inherited console isn't modelled)"
        );
        super::set_last_error(ERROR_INVALID_HANDLE);
        return u32::MAX;
    };
    let [l, t, r, b] = main.win;
    let mut new = Console::new(main.attr, [0, 0, r.wrapping_sub(l), b.wrapping_sub(t)]);
    new.attrs.fill(EMPTY_CELL_ATTR);
    drop(guard);
    let h = super::lock().objects.reserve().to_raw();
    buffers().push((h, new));
    log::info!("console: screen buffer {h:#x} created");
    h
}

/// INPUT_RECORD's size (wincon.h).
const INPUT_RECORD_SIZE: u32 = 20;

// provenance: wine-informed dlls/kernelbase/console.c WriteConsoleInputW; programs/conhost/conhost.c write_console_input
/// WriteConsoleInputW: the records join the console's input queue, and its input handle is
/// signalled; their number into `lpNumberOfEventsWritten`. NULL records with a count, or a NULL
/// count, are ERROR_INVALID_ACCESS; a handle that isn't the console's input ERROR_INVALID_HANDLE.
// Wine: dlls/kernelbase/console.c WriteConsoleInputW (IOCTL_CONDRV_WRITE_INPUT, then *written =
// count) -> conhost.c write_console_input
#[win32_derive::dllexport]
pub fn WriteConsoleInputW(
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
    let size = nLength.saturating_mul(INPUT_RECORD_SIZE) as usize;
    let Some(raw) = crate::guest::bytes(&ctx.memory, lpBuffer, size).map(<[u8]>::to_vec) else {
        crate::guest::bad_pointer("WriteConsoleInputW", lpBuffer);
        super::set_last_error(998); // ERROR_NOACCESS
        return false;
    };
    let Some(event) = with_console(ctx, hConsoleInput, Kind::Input, |c| {
        let (records, _) = raw.as_chunks::<{ INPUT_RECORD_SIZE as usize }>();
        c.input.extend(records.iter().copied());
        Ok((!c.input.is_empty()).then_some(c.input_event))
    }) else {
        return false;
    };
    if nLength > 0 {
        crate::faked::faked!(
            kind: "differs",
            "kernel32",
            "WriteConsoleInputW: records are queued as written (conhost's processed-input Ctrl+C handling isn't modelled)"
        );
    }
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

/// The number of input records queued (GetNumberOfConsoleInputEvents), if `h` is the console's
/// input.
pub(super) fn input_count(ctx: &mut Context, h: u32) -> Option<u32> {
    with_console(ctx, h, Kind::Input, |c| Ok(c.input.len() as u32))
}

#[cfg(test)]
#[path = "console_tests.rs"]
mod console_tests;

#[cfg(test)]
#[path = "console_more_tests.rs"]
mod console_more_tests;

use runtime::Context;

use super::*;
use crate::{Ptr, RECT, stub};

#[win32_derive::dllexport]
pub fn GetSystemMetrics(_ctx: &mut Context, nIndex: u32 /* SYSTEM_METRICS_INDEX */) -> i32 {
    // These were dumped from a win2k VM running at 640x480.
    // See retrowin32's exe/cpp/metrics.cc.
    const METRICS: [i32; 100] = [
        640, 480, 16, 16, 19, 1, 1, 3, 3, 16, 16, 32, 32, 32, 32, 19, 640, 433, 0, 1, 16, 16, 0, 0,
        0, 0, 0, 0, 112, 27, 18, 18, 4, 4, 112, 27, 4, 4, 75, 75, 0, 0, 0, 5, 0, 2, 2, 160, 24, 16,
        16, 16, 12, 15, 18, 18, 8, 160, 24, 652, 492, 648, 460, 3, 0, 0, 0, 0, 4, 4, 0, 13, 13, 0,
        0, 1, 0, 0, 640, 480, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    ];
    // The screen size follows THESEUS_SCREEN (user32::screen): SM_CXSCREEN/CYSCREEN and the
    // work-area-less SM_CXFULLSCREEN/CYFULLSCREEN, so a program sizes itself to it.
    let (w, h) = crate::user32::screen();
    if matches!(nIndex, 0 | 1 | 16 | 17) && (w, h) != crate::user32::DESKTOP_SIZE {
        // On Windows the screen, the desktop window's rect and the display mode agree; here the
        // screen (THESEUS_SCREEN, 640x480) and the desktop (DESKTOP_SIZE, Direct3D 9's mode)
        // are still two sizes (branch desktop-unify-fixes makes them one).
        crate::faked::faked!(
            "user32",
            "GetSystemMetrics(SM_CXSCREEN/SM_CYSCREEN): the screen isn't the desktop window's size"
        );
    }
    match nIndex {
        0 | 16 => w as i32, // SM_CXSCREEN, SM_CXFULLSCREEN
        1 | 17 => h as i32, // SM_CYSCREEN, SM_CYFULLSCREEN
        // An index past the table (SM_CMONITORS 80 is in it; SM_REMOTESESSION 0x1000 and
        // SM_SHUTTINGDOWN 0x2000 aren't) is one Windows 2000 doesn't know: 0, as there.
        _ => METRICS.get(nIndex as usize).copied().unwrap_or(0),
    }
}

#[win32_derive::dllexport]
pub fn ShowCursor(_ctx: &mut Context, bShow: bool) -> i32 {
    // The display counter (the host's cursor isn't touched). Programs that draw their own
    // cursor hide this one; see Mouse::drives_own.
    let mouse = &mut state().input.borrow_mut().mouse;
    mouse.show_count += if bShow { 1 } else { -1 };
    if mouse.show_count >= 0 {
        mouse.warped = false;
    }
    mouse.show_count
}

#[win32_derive::dllexport(stub)]
pub fn CreateCursor(
    _ctx: &mut Context,
    _hInst: HINSTANCE,
    _xHotSpot: i32,
    _yHotSpot: i32,
    _nWidth: i32,
    _nHeight: i32,
    _pvANDPlane: Ptr<u8>,
    _pvXORPlane: Ptr<u8>,
) -> HCURSOR {
    stub!(0)
}

#[win32_derive::dllexport]
pub fn WinHelpW(
    _ctx: &mut Context,
    _hWndMain: HWND,
    _lpszHelp: Ptr<u16>, /* WSTR */
    _uCommand: u32,
    _dwData: u32,
) -> bool {
    todo!()
}

#[win32_derive::dllexport(stub)]
pub fn CheckMenuItem(_ctx: &mut Context, _hMenu: HMENU, _uIDCheckItem: u32, _uCheck: u32) -> u32 {
    stub!(0) // previously unchecked
}

pub type LRESULT = i32;

#[win32_derive::dllexport]
pub fn GetMenuItemRect(
    _ctx: &mut Context,
    _hWnd: HWND,
    _hMenu: HMENU,
    _uItem: u32,
    _lprcItem: Ptr<RECT>,
) -> bool {
    todo!()
}

/// A SetTimer timer: WM_TIMER for (hwnd, id) every `elapse` ms, or `proc` called at dispatch.
struct UserTimer {
    hwnd: u32,
    id: u32,
    elapse: u32,
    proc_: u32,
    due: u32,
}

static TIMERS: std::sync::Mutex<Vec<UserTimer>> = std::sync::Mutex::new(Vec::new());

fn now_ms() -> u32 {
    (crate::idle::clock_ns() / 1_000_000) as u32
}

/// The WM_TIMER messages due now, as Windows makes them: one per timer at most, only when no
/// other message is pending (`idle`), and none for a timer whose WM_TIMER is still queued
/// (`queued`).
/// Each as (hwnd, id, callback, time).
pub(super) fn due_timers(
    idle: bool,
    queued: impl Fn(u32, u32) -> bool,
) -> Vec<(u32, u32, u32, u32)> {
    let mut timers = TIMERS.lock().unwrap();
    if !idle || timers.is_empty() {
        return Vec::new();
    }
    let now = now_ms();
    let mut out = Vec::new();
    for t in timers.iter_mut() {
        if now.wrapping_sub(t.due) as i32 >= 0 && !queued(t.hwnd, t.id) {
            t.due = now.wrapping_add(t.elapse.max(10));
            out.push((t.hwnd, t.id, t.proc_, now));
        }
    }
    out
}

/// Time (ms) until the next SetTimer timer is due (0: due now), or None without timers: how
/// long GetMessage may wait for input before it makes a WM_TIMER.
pub(super) fn next_timer_in() -> Option<u32> {
    let now = now_ms();
    TIMERS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .map(|t| (t.due.wrapping_sub(now) as i32).max(0) as u32)
        .min()
}

#[win32_derive::dllexport]
pub fn KillTimer(_ctx: &mut Context, hWnd: HWND, uIDEvent: u32) -> bool {
    let mut timers = TIMERS.lock().unwrap();
    let n = timers.len();
    timers.retain(|t| !(t.hwnd == hWnd.to_raw() && t.id == uIDEvent));
    timers.len() != n
}

// Wine: dlls/user32/msgbox.c MessageBoxA (the default button: message_box_answer)
#[win32_derive::dllexport]
pub fn MessageBoxA(
    ctx: &mut Context,
    _hWnd: HWND,
    lpText: Ptr<u8>,
    lpCaption: Ptr<u8>,
    _uType: u32, /* MESSAGEBOX_STYLE */
) -> u32 /* MESSAGEBOX_RESULT */ {
    // We have no dialogs, but the C runtime reports fatal errors this way, so
    // the text is worth surfacing.
    let read = |ptr: Ptr<u8>| {
        if ptr.addr == 0 {
            String::new()
        } else {
            ctx.memory.read_str(ptr.addr)
        }
    };
    let (caption, text) = (read(lpCaption), read(lpText));
    log::warn!("MessageBox: {caption} / {text}");
    // Programs show fatal errors this way (UE1's appError, the C runtime's): a failure for
    // test runs (crash.rs).
    crate::crash::report_fatal(&caption, &text);
    message_box_answer(_uType)
}

/// MessageBox's answer with no dialog shown: its default button, as pressing Enter at once
/// would give. Wine: dlls/user32/msgbox.c MSGBOX_OnInit (the buttons of the MB_TYPEMASK type,
/// in buttonOrder; the default is the (MB_DEFMASK >> 8)th shown, MB_HELP adds IDHELP).
/// Faked: nobody is asked.
pub(crate) fn message_box_answer(ty: u32) -> u32 {
    const IDOK: u32 = 1;
    const IDCANCEL: u32 = 2;
    const IDABORT: u32 = 3;
    const IDRETRY: u32 = 4;
    const IDIGNORE: u32 = 5;
    const IDYES: u32 = 6;
    const IDNO: u32 = 7;
    const IDHELP: u32 = 9;
    const IDTRYAGAIN: u32 = 10;
    const IDCONTINUE: u32 = 11;
    const MB_HELP: u32 = 0x4000;
    crate::faked::faked!(
        "user32",
        "MessageBox: no dialog is shown, the default button is the answer"
    );
    let mut buttons: Vec<u32> = match ty & 0xf {
        1 => vec![IDOK, IDCANCEL],                   // MB_OKCANCEL
        2 => vec![IDABORT, IDRETRY, IDIGNORE],       // MB_ABORTRETRYIGNORE
        3 => vec![IDYES, IDNO, IDCANCEL],            // MB_YESNOCANCEL
        4 => vec![IDYES, IDNO],                      // MB_YESNO
        5 => vec![IDRETRY, IDCANCEL],                // MB_RETRYCANCEL
        6 => vec![IDCANCEL, IDTRYAGAIN, IDCONTINUE], // MB_CANCELTRYCONTINUE
        _ => vec![IDOK],                             // MB_OK (and unknown types)
    };
    if ty & MB_HELP != 0 {
        buttons.push(IDHELP);
    }
    // (buttonOrder: IDYES, IDNO, IDOK, IDABORT, IDRETRY, IDCANCEL, IDIGNORE, IDTRYAGAIN,
    // IDCONTINUE, IDHELP; each list above is already in that order.)
    let default = ((ty & 0xf00) >> 8) as usize; // MB_DEFMASK
    buttons
        .get(default)
        .or(buttons.first())
        .copied()
        .unwrap_or(IDOK)
}

/// No other program's windows exist, so a lookup by class or title (typically "is another copy
/// of me, or a companion program, running?", before the program makes its own window) finds
/// nothing.
#[win32_derive::dllexport]
pub fn FindWindowA(_ctx: &mut Context, _lpClassName: u32, _lpWindowName: u32) -> HWND {
    HWND::null()
}

#[win32_derive::dllexport]
pub fn GetActiveWindow(_ctx: &mut Context) -> HWND {
    // Only ever one window, and it's always the active one.
    match state().window.borrow().as_ref() {
        Some(window) => window.borrow().hwnd,
        None => HWND::null(),
    }
}

// Wine: dlls/user32/msgbox.c MessageBoxW (the default button: message_box_answer)
#[win32_derive::dllexport]
pub fn MessageBoxW(
    ctx: &mut Context,
    _hWnd: HWND,
    lpText: Ptr<u16>,    /* WSTR */
    lpCaption: Ptr<u16>, /* WSTR */
    _uType: u32,         /* MESSAGEBOX_STYLE */
) -> u32 /* MESSAGEBOX_RESULT */ {
    let read = |ptr: Ptr<u16>| {
        if ptr.addr == 0 {
            String::new()
        } else {
            ctx.memory.read_wstr(ptr.addr).to_string_lossy()
        }
    };
    let (caption, text) = (read(lpCaption), read(lpText));
    log::warn!("MessageBoxW: {caption} / {text}");
    crate::crash::report_fatal(&caption, &text);
    message_box_answer(_uType)
}

#[win32_derive::dllexport(stub)]
pub fn SetMenu(_ctx: &mut Context, _hWnd: HWND, _hMenu: HMENU) -> bool {
    stub!(true) // success
}

#[win32_derive::dllexport]
pub fn SetTimer(
    _ctx: &mut Context,
    hWnd: HWND,
    nIDEvent: u32,
    uElapse: u32,
    lpTimerFunc: Ptr<()>, /* TIMERPROC */
) -> u32 {
    let mut timers = TIMERS.lock().unwrap();
    let hwnd = hWnd.to_raw();
    // Without a window, the id is the system's choice, unless nIDEvent is a timer of this kind
    // already: that one is replaced (its elapse and callback), as Windows and Wine do.
    let id = if hwnd == 0 && nIDEvent != 0 && timers.iter().any(|t| t.hwnd == 0 && t.id == nIDEvent)
    {
        nIDEvent
    } else if hwnd == 0 {
        (1..)
            .find(|i| !timers.iter().any(|t| t.hwnd == 0 && t.id == *i))
            .unwrap()
    } else {
        nIDEvent
    };
    timers.retain(|t| !(t.hwnd == hwnd && t.id == id));
    timers.push(UserTimer {
        hwnd,
        id,
        elapse: uElapse,
        proc_: lpTimerFunc.addr,
        due: now_ms().wrapping_add(uElapse.max(10)),
    });
    if hwnd == 0 { id } else { 1 }
}

/// Documented maximum output of wsprintf, including the nul.
const WSPRINTF_MAX_LEN: usize = 1024;

/// The formatting shared by wsprintfA/W, over UTF-16 code units (bytes for the A version).
/// `wide`: %s takes a wide string and %S a narrow one (the W version), else the reverse.
fn wsprintf_core(ctx: &Context, fmt: &[u16], mut arg_addr: u32, wide: bool) -> Vec<u16> {
    // Varargs are 4-byte slots in 32-bit code, 8-byte ones in 64-bit code (win64_home put
    // the register arguments in their slots); 32-bit values and addresses are the low half.
    let slot = varargs_slot(ctx);
    let bytes = fmt;
    let mut out: Vec<u16> = Vec::new();
    let mut i = 0;
    let is = |c: Option<&u16>, ch: u8| c == Some(&(ch as u16));
    while i < bytes.len() {
        let c = bytes[i];
        i += 1;
        if c != b'%' as u16 {
            out.push(c);
            continue;
        }
        let mut left = false;
        let mut zero = false;
        loop {
            match bytes.get(i).map(|&c| c as u8 as char) {
                Some('-') => {
                    left = true;
                    i += 1;
                }
                Some('0') => {
                    zero = true;
                    i += 1;
                }
                Some('#') => i += 1,
                _ => break,
            }
        }
        let digit = |c: Option<&u16>| {
            c.filter(|&&c| (b'0' as u16..=b'9' as u16).contains(&c))
                .map(|&c| (c - b'0' as u16) as usize)
        };
        let mut width = 0usize;
        while let Some(d) = digit(bytes.get(i)) {
            // Clamped because the width sizes an allocation here, and a format string can
            // ask for gigabytes of padding.
            width = (width * 10 + d).min(WSPRINTF_MAX_LEN);
            i += 1;
        }
        let mut precision = None;
        if is(bytes.get(i), b'.') {
            i += 1;
            let mut p = 0usize;
            while let Some(d) = digit(bytes.get(i)) {
                p = (p * 10 + d).min(WSPRINTF_MAX_LEN);
                i += 1;
            }
            precision = Some(p);
        }
        let mut long = false;
        let mut short = false;
        while is(bytes.get(i), b'l') || is(bytes.get(i), b'h') {
            long |= is(bytes.get(i), b'l');
            short |= is(bytes.get(i), b'h');
            i += 1;
        }
        let spec = bytes.get(i).copied().unwrap_or(b'%' as u16) as u8;
        i += 1;
        let mut next_arg = || {
            let value = ctx.memory.read::<u32>(arg_addr);
            arg_addr += slot;
            value
        };
        let units = |s: String| -> Vec<u16> { s.encode_utf16().collect() };
        // String arguments: hs is always narrow, ls always wide, plain s/S per the version.
        let wide_str = |spec: u8| match spec {
            b's' => {
                if short {
                    false
                } else if long {
                    true
                } else {
                    wide
                }
            }
            _ => {
                if short {
                    false
                } else if long {
                    true
                } else {
                    !wide
                }
            }
        };
        let mut formatted: Vec<u16> = match spec {
            b'%' => vec![b'%' as u16],
            b'd' | b'i' => units(format!("{}", next_arg() as i32)),
            b'u' => units(format!("{}", next_arg())),
            b'x' => units(format!("{:x}", next_arg())),
            b'X' => units(format!("{:X}", next_arg())),
            b'c' | b'C' => vec![next_arg() as u16],
            b's' | b'S' => {
                let addr = next_arg();
                if addr == 0 {
                    units("(null)".into())
                } else if wide_str(spec) {
                    ctx.memory.read_wstr(addr).into_vec()
                } else {
                    ctx.memory
                        .read_cstr(addr)
                        .iter()
                        .map(|&b| b as u16)
                        .collect()
                }
            }
            _ => {
                // Consume the arg anyway: skipping it would shift every argument after
                // this one.
                next_arg();
                log::warn!("wsprintf: unhandled %{}", spec as char);
                vec![b'%' as u16, spec as u16]
            }
        };
        if matches!(spec, b's' | b'S') {
            if let Some(p) = precision {
                formatted.truncate(p);
            }
        }
        if formatted.len() < width {
            let pad = if zero && !left { b'0' } else { b' ' } as u16;
            let padding = std::iter::repeat(pad).take(width - formatted.len());
            if left {
                out.extend(formatted);
                out.extend(padding);
            } else {
                out.extend(padding);
                out.extend(formatted);
            }
        } else {
            out.extend(formatted);
        }
    }
    // The real wsprintf writes at most 1024 characters including the nul, and callers
    // size their buffers for that.
    out.truncate(WSPRINTF_MAX_LEN - 1);
    out
}

/// The size of a varargs slot: 4 bytes in 32-bit code, 8 in 64-bit code.
fn varargs_slot(ctx: &Context) -> u32 {
    if ctx.cpu.long_mode() { 8 } else { 4 }
}

/// The stack pointer a varargs builtin's arguments are found at: [sp] is the return
/// address, then one slot per argument.
fn varargs_sp(ctx: &Context) -> u32 {
    if ctx.cpu.long_mode() {
        crate::rsp(ctx)
    } else {
        ctx.cpu.regs.esp
    }
}

#[win32_derive::dllexport]
pub fn wsprintfW(ctx: &mut Context) -> i32 {
    // Cdecl varargs: declared with no args so the wrapper leaves the caller's stack alone.
    // [sp] = return addr, [sp+slot] = dst, [sp+2*slot] = fmt, [sp+3*slot...] = args.
    let (sp, slot) = (varargs_sp(ctx), varargs_slot(ctx));
    let dst = ctx.memory.read::<u32>(sp + slot);
    let fmt = ctx
        .memory
        .read_wstr(ctx.memory.read::<u32>(sp + 2 * slot))
        .into_vec();
    let out = wsprintf_core(ctx, &fmt, sp + 3 * slot, true);
    for (i, u) in out.iter().chain(std::iter::once(&0)).enumerate() {
        ctx.memory.write::<u16>(dst + 2 * i as u32, *u);
    }
    out.len() as i32
}

#[win32_derive::dllexport]
pub fn wsprintfA(ctx: &mut Context) -> i32 {
    let (sp, slot) = (varargs_sp(ctx), varargs_slot(ctx));
    let dst = ctx.memory.read::<u32>(sp + slot);
    let fmt: Vec<u16> = ctx
        .memory
        .read_cstr(ctx.memory.read::<u32>(sp + 2 * slot))
        .iter()
        .map(|&b| b as u16)
        .collect();
    let out = wsprintf_core(ctx, &fmt, sp + 3 * slot, false);
    for (i, u) in out.iter().chain(std::iter::once(&0)).enumerate() {
        ctx.memory.write::<u8>(dst + i as u32, *u as u8);
    }
    out.len() as i32
}

/// wvsprintfA: wsprintfA with its arguments in a va_list.
#[win32_derive::dllexport]
pub fn wvsprintfA(ctx: &mut Context, lpOutput: u32, lpFmt: u32, arglist: u32) -> i32 {
    let fmt: Vec<u16> = ctx
        .memory
        .read_cstr(lpFmt)
        .iter()
        .map(|&b| b as u16)
        .collect();
    let out = wsprintf_core(ctx, &fmt, arglist, false);
    for (i, u) in out.iter().chain(std::iter::once(&0)).enumerate() {
        ctx.memory.write::<u8>(lpOutput + i as u32, *u as u8);
    }
    out.len() as i32
}

#[win32_derive::dllexport]
pub fn GetForegroundWindow(ctx: &mut Context) -> HWND {
    GetActiveWindow(ctx)
}

/// The Windows 98 "Windows Standard" scheme.
#[win32_derive::dllexport]
pub fn GetSysColor(_ctx: &mut Context, nIndex: i32) -> u32 {
    const COLORS: [u32; 25] = [
        0xc0c0c0, 0x808000, 0x800000, 0x808080, 0xc0c0c0, 0xffffff, 0x000000, 0x000000, 0x000000,
        0xffffff, 0xc0c0c0, 0xc0c0c0, 0x808080, 0x800000, 0xffffff, 0xc0c0c0, 0x808080, 0x808080,
        0x000000, 0xc0c0c0, 0xffffff, 0x000000, 0xdfdfdf, 0x000000, 0xe1ffff,
    ];
    COLORS.get(nIndex as usize).copied().unwrap_or(0)
}

/// Window chrome isn't drawn here.
#[win32_derive::dllexport]
pub fn DrawFocusRect(_ctx: &mut Context, _hDC: u32, _lprc: u32) -> bool {
    true
}

/// No menus are shown: as if the user dismissed it.
#[win32_derive::dllexport(stub)]
pub fn TrackPopupMenu(
    _ctx: &mut Context,
    _hMenu: u32,
    _uFlags: u32,
    _x: i32,
    _y: i32,
    _nReserved: i32,
    _hWnd: HWND,
    _prcRect: u32,
) -> u32 {
    stub!(0)
}

#[win32_derive::dllexport]
pub fn DefMDIChildProcA(
    ctx: &mut Context,
    hWnd: HWND,
    msg: Result<WM, u32>,
    wParam: u32,
    lParam: u32,
) -> u32 {
    DefWindowProcW(ctx, hWnd, msg, wParam, lParam)
}

#[win32_derive::dllexport]
pub fn DefMDIChildProcW(
    ctx: &mut Context,
    hWnd: HWND,
    msg: Result<WM, u32>,
    wParam: u32,
    lParam: u32,
) -> u32 {
    DefWindowProcW(ctx, hWnd, msg, wParam, lParam)
}

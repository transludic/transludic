// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
use runtime::Context;

use super::*;
use crate::Ptr;

// Wine: dlls/win32u/sysparams.c get_system_metrics (the values: system_metric's table)
#[win32_derive::dllexport(nolock)]
pub fn GetSystemMetrics(_ctx: &mut Context, nIndex: u32 /* SYSTEM_METRICS_INDEX */) -> i32 {
    system_metric(nIndex)
}

/// GetSystemMetrics' value for `nIndex` (no Context needed: the non-client frame uses it).
pub(crate) fn system_metric(nIndex: u32) -> i32 {
    // These were dumped from a win2k VM running at 640x480.
    // See retrowin32's exe/cpp/metrics.cc.
    const METRICS: [i32; 100] = [
        640, 480, 16, 16, 19, 1, 1, 3, 3, 16, 16, 32, 32, 32, 32, 19, 640, 433, 0, 1, 16, 16, 0, 0,
        0, 0, 0, 0, 112, 27, 18, 18, 4, 4, 112, 27, 4, 4, 75, 75, 0, 0, 0, 5, 0, 2, 2, 160, 24, 16,
        16, 16, 12, 15, 18, 18, 8, 160, 24, 652, 492, 648, 460, 3, 0, 0, 0, 0, 4, 4, 0, 13, 13, 0,
        0, 1, 0, 0, 640, 480, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    ];
    // The screen size is the display mode's (user32::display_mode: ChangeDisplaySettings' or
    // DirectDraw's SetDisplayMode, else THESEUS_SCREEN, user32::screen): SM_CXSCREEN/CYSCREEN
    // and the work-area-less SM_CXFULLSCREEN/CYFULLSCREEN, so a program sizes itself to it.
    // Wine: dlls/win32u/sysparams.c get_system_metrics SM_CXSCREEN (the primary monitor's
    // current mode).
    let (w, h, _) = crate::user32::display_mode();
    if matches!(nIndex, 0 | 1 | 16 | 17) && (w, h) != crate::user32::desktop_size() {
        // On Windows the screen, the desktop window's rect and the display mode agree; here the
        // screen (THESEUS_SCREEN, default 1024x768) and the desktop (DESKTOP_SIZE, Direct3D 9's mode)
        // are still two sizes (branch desktop-unify-fixes makes them one).
        crate::faked::faked!(
            "user32",
            "GetSystemMetrics(SM_CXSCREEN/SM_CYSCREEN): the screen isn't the desktop window's size"
        );
    }
    // The other metrics that follow the screen's size keep the table's offsets from 640x480
    // (issue 1030: the virtual screen, maximized and max-track sizes stayed 640x480's, so SDL,
    // clamping to the virtual screen, kept itself to 640x480).
    let dx = (w as i32).wrapping_sub(640);
    let dy = (h as i32).wrapping_sub(480);
    let table = |i: u32| METRICS.get(i as usize).copied().unwrap_or(0);
    if let Some(v) = super::sysparams::metric_override(nIndex) {
        return v;
    }
    match nIndex {
        0 | 16 => w as i32, // SM_CXSCREEN, SM_CXFULLSCREEN
        1 | 17 => h as i32, // SM_CYSCREEN, SM_CYFULLSCREEN
        // Wine: dlls/win32u/sysparams.c get_system_metrics: SM_CX/CYMAXTRACK and SM_CXMAXIMIZED
        // track SM_CXFRAME/SM_CYFRAME (border_width + 3).
        59 => (w as i32)
            .wrapping_add(4)
            .wrapping_add(system_metric(32).wrapping_mul(2)), // SM_CXMAXTRACK
        60 => (h as i32)
            .wrapping_add(4)
            .wrapping_add(system_metric(33).wrapping_mul(2)), // SM_CYMAXTRACK
        61 => (w as i32).wrapping_add(system_metric(32).wrapping_mul(2)), // SM_CXMAXIMIZED
        62 => table(62)
            .wrapping_add(dy)
            .wrapping_sub(8)
            .wrapping_add(system_metric(33).wrapping_mul(2)), // SM_CYMAXIMIZED
        // SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN
        78 => table(nIndex).wrapping_add(dx),
        79 => table(nIndex).wrapping_add(dy),
        // An index past the table (SM_CMONITORS 80 is in it; SM_REMOTESESSION 0x1000 and
        // SM_SHUTTINGDOWN 0x2000 aren't) is one Windows 2000 doesn't know: 0, as there.
        _ => table(nIndex),
    }
}

/// The display counter of the calling thread's input (the host's cursor isn't touched).
/// Programs that draw their own cursor hide the main thread's; see Mouse::drives_own.
/// Wine: dlls/win32u/cursoricon.c NtUserShowCursor (set_cursor with SET_CURSOR_COUNT: the
/// thread's queue's count and its input's move by one; the input's new count); per thread
/// input in thread_input.rs.
#[win32_derive::dllexport(nolock)]
pub fn ShowCursor(ctx: &mut Context, bShow: bool) -> i32 {
    let is_main = ctx.thread_id == super::message::MAIN_THREAD_ID;
    let mut st = super::lock();
    let count = st
        .input
        .show_cursor(ctx.thread_id, is_main, if bShow { 1 } else { -1 });
    if st.input.mouse.show_count >= 0 {
        st.input.mouse.warped = false;
    }
    count
}

/// Joins (or parts) two threads' inputs: their key state and cursor show count become one.
/// Wine: dlls/win32u/input.c NtUserAttachThreadInput, server/queue.c
/// DECL_HANDLER(attach_thread_input): a thread id that isn't a live thread, or one with no
/// queue (the caller's is made), is FALSE with ERROR_INVALID_PARAMETER (STATUS_INVALID_CID,
/// STATUS_INVALID_PARAMETER), a thread with itself ERROR_ACCESS_DENIED, parting threads that
/// weren't joined ERROR_INVALID_PARAMETER. The windows' focus and activation aren't shared
/// between joined threads here (faked).
#[win32_derive::dllexport(nolock)]
pub fn AttachThreadInput(ctx: &mut Context, idAttach: u32, idAttachTo: u32, fAttach: bool) -> bool {
    const ERROR_ACCESS_DENIED: u32 = 5;
    const ERROR_INVALID_PARAMETER: u32 = 87;
    let main = super::message::MAIN_THREAD_ID;
    let alive = |t: u32| t == main || crate::kernel32::thread_alive(t);
    if !alive(idAttach) || !alive(idAttachTo) {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let result = {
        let mut st = super::lock();
        // A thread that made a window has a queue (Wine: server/window.c create_window,
        // init_thread_queue).
        for thread in [idAttach, idAttachTo] {
            let made_window = thread != main && st.windows.threads.values().any(|&t| t == thread);
            if made_window {
                st.input.thread_has_queue(thread);
            }
        }
        st.input
            .attach_thread_input((idAttach, idAttachTo), fAttach, ctx.thread_id, main)
    };
    match result {
        Ok(()) => {
            if fAttach {
                crate::faked::faked!(
                    "user32",
                    "AttachThreadInput: key state and cursor count joined; focus and active window not shared"
                );
            }
            true
        }
        Err(e) => {
            crate::kernel32::set_last_error(match e {
                super::thread_input::AttachError::AccessDenied => ERROR_ACCESS_DENIED,
                super::thread_input::AttachError::InvalidParameter => ERROR_INVALID_PARAMETER,
                super::thread_input::AttachError::NoQueue => {
                    crate::faked::faked!(
                        "user32",
                        "AttachThreadInput: FALSE/87 for a thread with no queue as we track them (Wine makes one in more calls: SendMessage, SetCursor, SetFocus, SetCapture, MsgWaitForMultipleObjects)"
                    );
                    ERROR_INVALID_PARAMETER
                }
            });
            false
        }
    }
}

/// Wine: dlls/user32/cursoricon.c CreateCursor (CreateIconIndirect of combined AND/XOR mask).
#[win32_derive::dllexport(nolock)]
pub fn CreateCursor(
    ctx: &mut Context,
    _hInst: HINSTANCE,
    xHotSpot: i32,
    yHotSpot: i32,
    nWidth: i32,
    nHeight: i32,
    pvANDPlane: Ptr<u8>,
    pvXORPlane: Ptr<u8>,
) -> HCURSOR {
    super::cursoricon::create_cursor(
        ctx,
        xHotSpot,
        yHotSpot,
        nWidth,
        nHeight,
        pvANDPlane.addr,
        pvXORPlane.addr,
    )
}

/// Wine: dlls/user32/cursoricon.c CreateIcon (CreateIconIndirect of mask and optional color
/// bitmap from AND/XOR planes, hotspot at the centre).
#[win32_derive::dllexport(nolock)]
pub fn CreateIcon(
    ctx: &mut Context,
    _hInstance: u32,
    nWidth: i32,
    nHeight: i32,
    cPlanes: u32,
    cBitsPixel: u32,
    lpbANDbits: u32,
    lpbXORbits: u32,
) -> u32 {
    super::cursoricon::create_icon(
        ctx, nWidth, nHeight, cPlanes, cBitsPixel, lpbANDbits, lpbXORbits,
    )
}

// provenance: wine-informed dlls/user32/winhelp.c WinHelpA
#[win32_derive::dllexport(nolock)]
pub fn WinHelpW(
    _ctx: &mut Context,
    _hWndMain: HWND,
    _lpszHelp: Ptr<u16>, /* WSTR */
    _uCommand: u32,
    _dwData: u32,
) -> bool {
    // Wine: dlls/user32/winhelp.c WinHelpA starts winhlp32.exe and fails (FALSE) when it can't.
    // There is no help viewer here, reported.
    crate::faked::faked!("user32", "WinHelpW: no help viewer (FALSE)");
    false
}

pub type LRESULT = i32;

/// A SetTimer timer: WM_TIMER for (hwnd, id) every `elapse` ms, or `proc` called at dispatch.
struct UserTimer {
    hwnd: u32,
    /// The program's UINT_PTR, whole.
    id: u64,
    elapse: u32,
    proc_: u32,
    due: u32,
}

static TIMERS: std::sync::Mutex<Vec<UserTimer>> = std::sync::Mutex::new(Vec::new());

fn now_ms() -> u32 {
    // Read the host clock directly: `due_timers` runs under `user32::STATE` (rank 35) and
    // `TIMERS`, so calling `idle::clock_ns()` would risk `idle::poll` acquiring `winmm::STATE`
    // (rank 33) or sleeping under locks.
    let ns = if host::vclock::on() {
        host::vclock::now_ns()
    } else {
        host::host().time_ns()
    };
    (ns / 1_000_000) as u32
}

/// The WM_TIMER messages due now, as Windows makes them: one per timer at most, only when no
/// other message is pending (`idle`), and none for a timer whose WM_TIMER is still queued
/// (`queued`).
/// Each as (hwnd, id, callback, time).
#[cfg(test)]
pub(super) fn due_timers(
    idle: bool,
    queued: impl Fn(u32, u64) -> bool,
) -> Vec<(u32, u64, u32, u32)> {
    if !idle {
        return Vec::new();
    }
    due_timers_for(|_| true, queued)
}

/// Due SetTimer timers whose window matches `want_hwnd` and aren't already queued.
// Wine: server/queue.c get_message -> find_expired_timer (matched against the caller's hwnd filter)
pub(super) fn due_timers_for(
    want_hwnd: impl Fn(u32) -> bool,
    queued: impl Fn(u32, u64) -> bool,
) -> Vec<(u32, u64, u32, u32)> {
    let mut timers = TIMERS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if timers.is_empty() {
        return Vec::new();
    }
    let now = now_ms();
    let mut out = Vec::new();
    for t in timers.iter_mut() {
        if want_hwnd(t.hwnd) && now.wrapping_sub(t.due) as i32 >= 0 && !queued(t.hwnd, t.id) {
            t.due = now.wrapping_add(t.elapse);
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

/// Drop every timer of window `hwnd` (DestroyWindow).
pub(super) fn kill_window_timers(hwnd: u32) {
    TIMERS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .retain(|t| t.hwnd != hwnd);
}

// Wine: dlls/win32u/message.c NtUserKillTimer. No such timer: ERROR_INVALID_PARAMETER (recorded:
// "killtimer.full" and "killtimer.low_only" in testdata/user32_64_values{,.w64}.wine.txt).
#[win32_derive::dllexport(nolock)]
pub fn KillTimer(_ctx: &mut Context, hWnd: HWND, uIDEvent: crate::Uptr) -> bool {
    let killed = {
        let mut timers = TIMERS.lock().unwrap();
        let n = timers.len();
        timers.retain(|t| !(t.hwnd == hWnd.to_raw() && t.id == uIDEvent.0));
        timers.len() != n
    };
    if !killed {
        crate::kernel32::set_last_error(87);
    }
    killed
}

// Wine: dlls/user32/msgbox.c MessageBoxA (the default button: message_box_answer; under THE
// SWITCH, dialog_modal.rs, the real box: dialog_wine.rs message_box)
#[win32_derive::dllexport(nolock)]
pub fn MessageBoxA(
    ctx: &mut Context,
    _hWnd: HWND,
    lpText: Ptr<u8>,
    lpCaption: Ptr<u8>,
    _uType: u32, /* MESSAGEBOX_STYLE */
) -> u32 /* MESSAGEBOX_RESULT */ {
    // We have no dialogs, but the C runtime reports fatal errors this way, so
    // the text is worth surfacing.
    // (An unreadable string: Windows faults converting it; 0 here, issue 1022.)
    let read = |addr: u32| {
        if addr == 0 {
            Some(String::new())
        } else {
            super::guestmem::str_a(&ctx.memory, addr)
        }
    };
    let (caption, text) = (read(lpCaption.addr), read(lpText.addr));
    let (Some(caption), Some(text)) = (caption.clone(), text.clone()) else {
        let bad = if text.is_none() {
            lpText.addr
        } else {
            lpCaption.addr
        };
        crate::guest::bad_pointer("MessageBoxA", bad);
        // (The readable part still reports a fatal error: crash.rs.)
        if let Some(text) = text {
            crate::crash::report_fatal("", &text);
        }
        return 0;
    };
    log::warn!("MessageBox: {caption} / {text}");
    // Programs show fatal errors this way (UE1's appError, the C runtime's): a failure for
    // test runs (crash.rs).
    crate::crash::report_fatal(&caption, &text);
    if hidden_by_vulkan() {
        return 0;
    }
    if let super::dialog_modal::Mode::Real { rules, strict } = super::dialog_modal::mode() {
        let caption = (lpCaption.addr != 0).then_some(caption.as_str());
        return super::dialog_wine::message_box(
            ctx,
            &rules,
            strict,
            _hWnd.to_raw(),
            &text,
            caption,
            _uType,
        );
    }
    message_box_answer(_uType)
}

/// Whether a player would have to answer a box that can't be seen: the dialogs are drawn with the
/// window's 2D content, which a live Vulkan surface covers. The box then fails (0, as Microsoft
/// documents for one that can't be shown) instead of waiting forever; its text is in the log.
/// Boxes that THESEUS_DIALOG_AUTO or a run without a player answers go on as ever.
fn hidden_by_vulkan() -> bool {
    #[cfg(target_family = "wasm")]
    return false;
    #[cfg(not(target_family = "wasm"))]
    {
        let hidden = super::dialog_modal::drawn() && super::vulkan::surface_in_use();
        if hidden {
            crate::faked::faked!(
                "user32",
                "MessageBox while Vulkan draws in the window: not shown, returns 0 (issue 3575)"
            );
        }
        hidden
    }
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

/// The program's own top-level window of that class and title (wnd.rs find_window). No other
/// program's windows exist, so a lookup for one (typically "is another copy of me, or a
/// companion program, running?", before the program makes its own window) finds nothing.
// Wine: dlls/user32/win.c FindWindowA (FindWindowExA from the desktop)
#[win32_derive::dllexport(nolock)]
pub fn FindWindowA(ctx: &mut Context, lpClassName: u32, lpWindowName: u32) -> HWND {
    super::find_window(ctx, 0, 0, lpClassName, lpWindowName, false)
}

// Wine: dlls/user32/win.c FindWindowW (FindWindowExW from the desktop)
#[win32_derive::dllexport]
pub fn FindWindowW(ctx: &mut Context, lpClassName: u32, lpWindowName: u32) -> HWND {
    super::find_window(ctx, 0, 0, lpClassName, lpWindowName, true)
}

/// Wine: dlls/user32/message.c WaitForInputIdle -> dlls/win32u/message.c NtUserWaitForInputIdle:
/// validates `hProcess` (returns WAIT_FAILED for invalid handles or already-exited processes)
/// and returns 0 (idle) for a live process.
// provenance: wine-informed dlls/user32/message.c WaitForInputIdle
#[win32_derive::dllexport]
pub fn WaitForInputIdle(ctx: &mut Context, hProcess: crate::HANDLE, _dwMilliseconds: u32) -> u32 {
    const WAIT_OBJECT_0: u32 = 0;
    const WAIT_FAILED: u32 = 0xffff_ffff;
    if !crate::kernel32::GetExitCodeProcess(ctx, hProcess.to_raw(), 0) {
        return WAIT_FAILED;
    }
    if crate::kernel32::WaitForSingleObject(ctx, hProcess, 0) == WAIT_OBJECT_0 {
        return WAIT_FAILED;
    }
    crate::faked::faked!(
        "user32",
        "WaitForInputIdle: returns 0 (idle) immediately without waiting for target process message queue"
    );
    0
}

/// Wine: dlls/win32u/input.c get_active_window (NtUserGetGUIThreadInfo hwndActive): the
/// calling thread's active window (activate.rs; before any activation, the host window).
#[win32_derive::dllexport(nolock)]
pub fn GetActiveWindow(ctx: &mut Context) -> HWND {
    super::activate::get_active(ctx)
}

// Wine: dlls/user32/msgbox.c MessageBoxW (the default button: message_box_answer; under THE
// SWITCH, dialog_modal.rs, the real box: dialog_wine.rs message_box)
#[win32_derive::dllexport(nolock)]
pub fn MessageBoxW(
    ctx: &mut Context,
    _hWnd: HWND,
    lpText: Ptr<u16>,    /* WSTR */
    lpCaption: Ptr<u16>, /* WSTR */
    _uType: u32,         /* MESSAGEBOX_STYLE */
) -> u32 /* MESSAGEBOX_RESULT */ {
    // (An unreadable string: Windows faults converting it; 0 here, issue 1022.)
    let read = |addr: u32| {
        if addr == 0 {
            Some(String::new())
        } else {
            super::guestmem::str_w(&ctx.memory, addr)
        }
    };
    let (caption, text) = (read(lpCaption.addr), read(lpText.addr));
    let (Some(caption), Some(text)) = (caption.clone(), text.clone()) else {
        let bad = if text.is_none() {
            lpText.addr
        } else {
            lpCaption.addr
        };
        crate::guest::bad_pointer("MessageBoxW", bad);
        // (The readable part still reports a fatal error: crash.rs.)
        if let Some(text) = text {
            crate::crash::report_fatal("", &text);
        }
        return 0;
    };
    log::warn!("MessageBoxW: {caption} / {text}");
    crate::crash::report_fatal(&caption, &text);
    if hidden_by_vulkan() {
        return 0;
    }
    if let super::dialog_modal::Mode::Real { rules, strict } = super::dialog_modal::mode() {
        let caption = (lpCaption.addr != 0).then_some(caption.as_str());
        return super::dialog_wine::message_box(
            ctx,
            &rules,
            strict,
            _hWnd.to_raw(),
            &text,
            caption,
            _uType,
        );
    }
    message_box_answer(_uType)
}

// Wine: dlls/win32u/message.c NtUserSetTimer. The id is a UINT_PTR: a 64-bit program's is kept
// whole.
#[win32_derive::dllexport(nolock)]
pub fn SetTimer(
    _ctx: &mut Context,
    hWnd: HWND,
    nIDEvent: crate::Uptr,
    uElapse: u32,
    lpTimerFunc: Ptr<()>, /* TIMERPROC */
) -> crate::Uptr {
    let nIDEvent = nIDEvent.0;
    let hwnd = hWnd.to_raw();
    // Wine: dlls/win32u/message.c NtUserSetTimer (the server's set_win_timer): a handle that
    // isn't a window is 0 with ERROR_INVALID_WINDOW_HANDLE.
    if hwnd != 0 && !super::wnd::is_window(hwnd) {
        crate::kernel32::set_last_error(1400);
        return crate::Uptr(0);
    }
    let mut timers = TIMERS.lock().unwrap();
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
    // Wine: dlls/win32u/message.c NtUserSetTimer: the elapse is clamped to
    // USER_TIMER_MINIMUM..=USER_TIMER_MAXIMUM (issue 1018: INFINITE wrapped the due time to
    // the past, and the timer fired at every look); the result is the timer's id (the
    // server's reply), TRUE if that is 0.
    let elapse = uElapse.clamp(0xa, 0x7fff_ffff);
    timers.retain(|t| !(t.hwnd == hwnd && t.id == id));
    timers.push(UserTimer {
        hwnd,
        id,
        elapse,
        proc_: lpTimerFunc.addr,
        due: now_ms().wrapping_add(elapse),
    });
    crate::Uptr(if id == 0 { 1 } else { id })
}

/// Documented maximum output of wsprintf, including the nul.
const WSPRINTF_MAX_LEN: usize = 1024;

/// The formatting shared by wsprintfA/W and wvsprintfA: Wine's dlls/user32/wsprintf.c
/// (WPRINTF_ParseFormatA/W, WPRINTF_GetLen, wvsnprintfA/W) over UTF-16 code units, which are
/// bytes for the A versions (`wide` false). The ANSI code page is Windows-1252 (GetACP): no
/// lead bytes, one byte a character, and a character it lacks is '?' (WideCharToMultiByte's
/// default char). Returns the output, without the nul; wsprintf's result is its length, or 1024
/// when it was cut at 1024 units including the nul.
fn wsprintf_core(ctx: &Context, fmt: &[u16], mut arg_addr: u32, wide: bool) -> (Vec<u16>, i32) {
    const LEFTALIGN: u32 = 0x1;
    const PREFIX_HEX: u32 = 0x2;
    const ZEROPAD: u32 = 0x4;
    const LONG: u32 = 0x8;
    const SHORT: u32 = 0x10;
    const UPPER_HEX: u32 = 0x20;
    const WIDE: u32 = 0x40;
    const INTPTR: u32 = 0x80;
    const I64: u32 = 0x100;
    #[derive(Clone, Copy, PartialEq)]
    enum Ty {
        Unknown,
        Char,
        WChar,
        Str,
        WStr,
        Signed,
        Unsigned,
        Hexa,
    }
    // Varargs are 4-byte slots in 32-bit code, 8-byte ones in 64-bit code (win64_home put
    // the register arguments in their slots); a LONGLONG takes two 32-bit slots.
    let slot = varargs_slot(ctx);
    let acp_of = |u: u16| crate::kernel32::unicode_to_cp1252(u).unwrap_or(b'?') as u16;
    let unicode_of = |b: u8| crate::kernel32::cp1252_to_unicode(b);
    let at = |i: usize| fmt.get(i).copied().unwrap_or(0);
    let is = |i: usize, c: u8| at(i) == c as u16;
    let digit = |i: usize| (b'0' as u16..=b'9' as u16).contains(&at(i));
    let mut out: Vec<u16> = Vec::new();
    let mut maxlen: u32 = WSPRINTF_MAX_LEN as u32;
    let mut i: usize = 0;
    while at(i) != 0 && maxlen > 1 {
        if !is(i, b'%') {
            out.push(at(i));
            i = i.wrapping_add(1);
            maxlen = maxlen.saturating_sub(1);
            continue;
        }
        i = i.wrapping_add(1);
        if is(i, b'%') {
            out.push(b'%' as u16);
            i = i.wrapping_add(1);
            maxlen = maxlen.saturating_sub(1);
            continue;
        }
        // WPRINTF_ParseFormatA/W: [-][#][0][width][.precision][l|h|w|I64|I32|I]type
        let (mut flags, mut width, mut precision) = (0u32, 0u32, 0u32);
        if is(i, b'-') {
            flags |= LEFTALIGN;
            i = i.wrapping_add(1);
        }
        if is(i, b'#') {
            flags |= PREFIX_HEX;
            i = i.wrapping_add(1);
        }
        if is(i, b'0') {
            flags |= ZEROPAD;
            i = i.wrapping_add(1);
        }
        while digit(i) {
            width = width
                .wrapping_mul(10)
                .wrapping_add(at(i).wrapping_sub(b'0' as u16) as u32);
            i = i.wrapping_add(1);
        }
        if is(i, b'.') {
            i = i.wrapping_add(1);
            while digit(i) {
                precision = precision
                    .wrapping_mul(10)
                    .wrapping_add(at(i).wrapping_sub(b'0' as u16) as u32);
                i = i.wrapping_add(1);
            }
        }
        if is(i, b'l') {
            flags |= LONG;
            i = i.wrapping_add(1);
        } else if is(i, b'h') {
            flags |= SHORT;
            i = i.wrapping_add(1);
        } else if is(i, b'w') {
            flags |= WIDE;
            i = i.wrapping_add(1);
        } else if is(i, b'I') {
            if is(i.wrapping_add(1), b'6') && is(i.wrapping_add(2), b'4') {
                flags |= I64;
                i = i.wrapping_add(3);
            } else if is(i.wrapping_add(1), b'3') && is(i.wrapping_add(2), b'2') {
                i = i.wrapping_add(3);
            } else {
                flags |= INTPTR;
                i = i.wrapping_add(1);
            }
        }
        let ty = match at(i) as u8 as char {
            // The A and W versions differ in what plain c/C and s/S mean.
            'c' if !wide => {
                if flags & LONG != 0 {
                    Ty::WChar
                } else {
                    Ty::Char
                }
            }
            'c' => {
                if flags & SHORT != 0 {
                    Ty::Char
                } else {
                    Ty::WChar
                }
            }
            'C' if !wide => {
                if flags & SHORT != 0 {
                    Ty::Char
                } else {
                    Ty::WChar
                }
            }
            'C' => {
                if flags & LONG != 0 {
                    Ty::WChar
                } else {
                    Ty::Char
                }
            }
            'd' | 'i' => Ty::Signed,
            's' if !wide => {
                if flags & (LONG | WIDE) != 0 {
                    Ty::WStr
                } else {
                    Ty::Str
                }
            }
            's' => {
                if flags & SHORT != 0 && flags & WIDE == 0 {
                    Ty::Str
                } else {
                    Ty::WStr
                }
            }
            'S' if !wide => {
                if flags & (SHORT | WIDE) != 0 {
                    Ty::Str
                } else {
                    Ty::WStr
                }
            }
            'S' => {
                if flags & (LONG | WIDE) != 0 {
                    Ty::WStr
                } else {
                    Ty::Str
                }
            }
            'u' => Ty::Unsigned,
            'p' => {
                width = slot.wrapping_mul(2);
                flags |= ZEROPAD | INTPTR | UPPER_HEX;
                Ty::Hexa
            }
            'X' => {
                flags |= UPPER_HEX;
                Ty::Hexa
            }
            'x' => Ty::Hexa,
            _ => Ty::Unknown,
        };
        if ty != Ty::Unknown {
            i = i.wrapping_add(1); // (an unknown type character is printed as a normal one)
        }
        let mut next = |n: u32| {
            // (An unreadable argument list reads as 0: Windows faults there, issue 1022.)
            let v = crate::guest::user_bytes(&ctx.memory, arg_addr, if n == 8 { 8 } else { 4 })
                .map_or(0, |b| {
                    let mut w = [0u8; 8];
                    for (d, s) in w.iter_mut().zip(b) {
                        *d = *s;
                    }
                    u64::from_le_bytes(w)
                });
            arg_addr = arg_addr.wrapping_add(n.max(slot));
            v
        };
        // The argument (WPRINTF_DATA).
        let (mut ch, mut ptr, mut int) = (0u16, 0u32, 0i64);
        match ty {
            Ty::WChar | Ty::Char => ch = next(4) as u16,
            Ty::Str | Ty::WStr => ptr = next(slot) as u32,
            Ty::Hexa | Ty::Signed | Ty::Unsigned => {
                int = if flags & INTPTR != 0 {
                    if slot == 8 {
                        next(8) as i64
                    } else {
                        next(4) as u32 as i32 as i64
                    }
                } else if flags & I64 != 0 {
                    next(8) as i64
                } else {
                    next(4) as u32 as i32 as i64
                };
            }
            Ty::Unknown => {}
        }
        // WPRINTF_GetLen: the units to print (precision) and their source.
        let limit = maxlen.saturating_sub(1);
        if flags & LEFTALIGN != 0 {
            flags &= !ZEROPAD;
        }
        width = width.min(limit);
        let mut body: Vec<u16> = Vec::new(); // the units, sign and digits included
        let mut len: u32;
        match ty {
            Ty::Char => {
                body.push(if wide {
                    unicode_of(ch as u8)
                } else {
                    ch as u8 as u16
                });
                len = 1;
                precision = 1;
            }
            Ty::WChar => {
                body.push(if wide { ch } else { acp_of(ch) });
                len = 1;
                precision = 1;
            }
            Ty::Str | Ty::WStr => {
                let null: Vec<u16> = "(null)".encode_utf16().collect();
                // (An unreadable string: Windows faults in its strlen; empty here, issue 1022.)
                let read = if ty == Ty::WStr {
                    super::guestmem::wstr(&ctx.memory, ptr)
                } else {
                    super::guestmem::cstr(&ctx.memory, ptr)
                        .map(|s| s.iter().map(|&b| b as u16).collect::<Vec<u16>>())
                };
                let src: Vec<u16> = if ptr == 0 {
                    null
                } else if let Some(src) = read {
                    src
                } else {
                    crate::guest::bad_pointer("wsprintf(%s)", ptr);
                    Vec::new()
                };
                let n = if precision == 0 {
                    src.len()
                } else {
                    src.len().min(precision as usize)
                };
                len = (n as u32).min(limit);
                body = src
                    .iter()
                    .take(len as usize)
                    .map(|&u| match (ty, wide) {
                        (Ty::Str, true) => unicode_of(u as u8),
                        (Ty::WStr, false) => acp_of(u),
                        _ => u,
                    })
                    .collect();
                precision = len;
            }
            Ty::Signed | Ty::Unsigned | Ty::Hexa => {
                let mut num = int as u64;
                let mut neg = false;
                if ty == Ty::Signed && int < 0 {
                    neg = true;
                    num = int.unsigned_abs();
                }
                if flags & INTPTR != 0 {
                    if slot == 4 {
                        num &= 0xffff_ffff;
                    }
                } else if flags & I64 == 0 {
                    num &= 0xffff_ffff;
                }
                let digits = match (ty, flags & UPPER_HEX != 0) {
                    (Ty::Hexa, true) => format!("{num:X}"),
                    (Ty::Hexa, false) => format!("{num:x}"),
                    _ => format!("{num}"),
                };
                if neg {
                    body.push(b'-' as u16);
                }
                body.extend(digits.bytes().map(|b| b as u16));
                len = (body.len() as u32).min(limit);
                body.truncate(len as usize);
                precision = precision.max(len).min(limit);
                if flags & ZEROPAD != 0 && width > precision {
                    precision = width;
                }
                // (Wine adds the "0x" to every number's length but prints it, and takes it back,
                // for %x only: for %d it would copy two bytes past the digits. Here only %x has
                // it.)
                if flags & PREFIX_HEX != 0 && ty == Ty::Hexa {
                    len = len.wrapping_add(2);
                }
            }
            Ty::Unknown => {
                // (wvsnprintf: `continue`, the specification gone, its character printed next)
                continue;
            }
        }
        // wvsnprintfA/W: padding, then the units.
        if flags & LEFTALIGN == 0 {
            for _ in precision..width {
                out.push(b' ' as u16);
                maxlen = maxlen.saturating_sub(1);
            }
        }
        match ty {
            Ty::Hexa | Ty::Signed | Ty::Unsigned => {
                if ty == Ty::Hexa && flags & PREFIX_HEX != 0 {
                    if maxlen > 3 {
                        out.push(b'0' as u16);
                        out.push(if flags & UPPER_HEX != 0 { b'X' } else { b'x' } as u16);
                        maxlen = maxlen.saturating_sub(2);
                    }
                    // (Without room for the "0x", Wine leaves its 2 in len and copies two bytes
                    // past the digits. Here they come off either way: only the digits are
                    // copied, and maxlen isn't charged for units never written; issue 1020.)
                    len = len.saturating_sub(2);
                }
                let sign = usize::from(ty != Ty::Unsigned && body.first() == Some(&(b'-' as u16)));
                if sign == 1 {
                    out.push(b'-' as u16);
                }
                for _ in len..precision {
                    out.push(b'0' as u16);
                    maxlen = maxlen.saturating_sub(1);
                }
                out.extend_from_slice(body.get(sign..len as usize).unwrap_or(&[]));
            }
            _ => out.extend_from_slice(&body),
        }
        if flags & LEFTALIGN != 0 {
            for _ in precision..width {
                out.push(b' ' as u16);
                maxlen = maxlen.saturating_sub(1);
            }
        }
        maxlen = maxlen.saturating_sub(len);
    }
    // (maxlen only goes down, saturating at 0 (issue 1020: it wrapped below zero, and the next
    // width was then bounded by ~4e9 instead of 1023). The result never counts more units than
    // are stored.)
    out.truncate(WSPRINTF_MAX_LEN - 1);
    let ret = if maxlen > 1 {
        out.len() as i32
    } else {
        WSPRINTF_MAX_LEN as i32
    };
    (out, ret)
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

/// wsprintf's format at `fmt`, as UTF-16 units (bytes for the A versions); None when it isn't
/// readable (issue 1022: Windows faults reading it).
fn wsprintf_format(ctx: &Context, fmt: u32, wide: bool) -> Option<Vec<u16>> {
    if wide {
        super::guestmem::wstr(&ctx.memory, fmt)
    } else {
        super::guestmem::cstr(&ctx.memory, fmt)
            .map(|s| s.iter().map(|&b| b as u16).collect::<Vec<u16>>())
    }
}

/// wsprintf's output and its NUL to `dst` (units of 2 bytes if `wide`); false, nothing written,
/// when they don't fit in guest memory (issue 1022).
fn wsprintf_store(ctx: &mut Context, dst: u32, out: &[u16], wide: bool) -> bool {
    let bytes: Vec<u8> = if wide {
        out.iter()
            .chain([&0])
            .flat_map(|u| u.to_le_bytes())
            .collect()
    } else {
        out.iter().map(|&u| u as u8).chain([0]).collect()
    };
    crate::guest::write_user(&mut ctx.memory, dst, &bytes)
}

/// wsprintfA/W and wvsprintfA: format `fmt` with the arguments at `args` into `dst`. An
/// unreadable format or an output buffer that isn't guest memory fails (0, ERROR_NOACCESS).
fn wsprintf_to(ctx: &mut Context, name: &str, dst: u32, fmt: u32, args: u32, wide: bool) -> i32 {
    let Some(format) = wsprintf_format(ctx, fmt, wide) else {
        crate::guest::bad_pointer(name, fmt);
        return 0;
    };
    let (out, ret) = wsprintf_core(ctx, &format, args, wide);
    if !wsprintf_store(ctx, dst, &out, wide) {
        crate::guest::bad_pointer(name, dst);
        return 0;
    }
    ret
}

#[win32_derive::dllexport(nolock)]
pub fn wsprintfW(ctx: &mut Context) -> i32 {
    // Wine: dlls/user32/wsprintf.c wsprintfW (wvsnprintfW, ported as wsprintf_core).
    // Cdecl varargs: declared with no args so the wrapper leaves the caller's stack alone.
    // [sp] = return addr, [sp+slot] = dst, [sp+2*slot] = fmt, [sp+3*slot...] = args.
    let (sp, slot) = (varargs_sp(ctx), varargs_slot(ctx));
    let dst = ctx.memory.read::<u32>(sp.wrapping_add(slot));
    let fmt = ctx
        .memory
        .read::<u32>(sp.wrapping_add(slot.wrapping_mul(2)));
    wsprintf_to(
        ctx,
        "wsprintfW",
        dst,
        fmt,
        sp.wrapping_add(slot.wrapping_mul(3)),
        true,
    )
}

#[win32_derive::dllexport(nolock)]
pub fn wsprintfA(ctx: &mut Context) -> i32 {
    // Wine: dlls/user32/wsprintf.c wsprintfA (wvsnprintfA, ported as wsprintf_core).
    let (sp, slot) = (varargs_sp(ctx), varargs_slot(ctx));
    let dst = ctx.memory.read::<u32>(sp.wrapping_add(slot));
    let fmt = ctx
        .memory
        .read::<u32>(sp.wrapping_add(slot.wrapping_mul(2)));
    wsprintf_to(
        ctx,
        "wsprintfA",
        dst,
        fmt,
        sp.wrapping_add(slot.wrapping_mul(3)),
        false,
    )
}

/// wvsprintfA: wsprintfA with its arguments in a va_list.
#[win32_derive::dllexport(nolock)]
pub fn wvsprintfA(ctx: &mut Context, lpOutput: u32, lpFmt: u32, arglist: u32) -> i32 {
    // Wine: dlls/user32/wsprintf.c wvsprintfA.
    wsprintf_to(ctx, "wvsprintfA", lpOutput, lpFmt, arglist, false)
}

/// Wine: dlls/win32u/input.c NtUserGetForegroundWindow: the foreground thread's active window
/// (activate.rs; 0 once the desktop was made the foreground window).
#[win32_derive::dllexport(nolock)]
pub fn GetForegroundWindow(_ctx: &mut Context) -> HWND {
    HWND::from_raw(super::activate::foreground_window())
}

/// The system colors, COLOR_SCROLLBAR (0) to COLOR_MENUBAR (30): SetSysColors changes them.
static SYS_COLORS: std::sync::Mutex<[u32; 31]> = std::sync::Mutex::new([
    // 0-24: the Windows 98 "Windows Standard" scheme (faked: Wine's defaults are its own,
    // win32u/sysparams.c system_colors; the games were made on this one).
    0xc0c0c0, 0x808000, 0x800000, 0x808080, 0xc0c0c0, 0xffffff, 0x000000, 0x000000, 0x000000,
    0xffffff, 0xc0c0c0, 0xc0c0c0, 0x808080, 0x800000, 0xffffff, 0xc0c0c0, 0x808080, 0x808080,
    0x000000, 0xc0c0c0, 0xffffff, 0x000000, 0xdfdfdf, 0x000000, 0xe1ffff,
    // provenance: wine-data dlls/win32u/sysparams.c system_colors (LGPL-2.1-or-later)
    // 25-30 (Windows 2000's, which 98 lacks): COLOR_ALTERNATEBTNFACE, COLOR_HOTLIGHT,
    // COLOR_GRADIENTACTIVECAPTION, COLOR_GRADIENTINACTIVECAPTION, COLOR_MENUHILIGHT,
    // COLOR_MENUBAR, Wine's.
    0xb5b5b5, 0xc80000, 0xf0caa6, 0xc0c0c0, 0x6a240a, 0xc8d0d4,
]);

// provenance: wine-informed dlls/win32u/sysparams.c get_sys_color (LGPL-2.1-or-later)
/// Wine: dlls/win32u/sysparams.c get_sys_color: the color of an index 0-30 (COLOR_MENUBAR),
/// else 0.
#[win32_derive::dllexport(nolock)]
pub fn GetSysColor(_ctx: &mut Context, nIndex: i32) -> u32 {
    if (0..25).contains(&nIndex) {
        crate::faked::faked!(
            "user32",
            "GetSysColor: the Windows 98 standard scheme, not Wine's default colors"
        );
    }
    let colors = SYS_COLORS.lock().unwrap_or_else(|e| e.into_inner());
    usize::try_from(nIndex)
        .ok()
        .and_then(|i| colors.get(i))
        .copied()
        .unwrap_or(0)
}

// provenance: wine-informed dlls/win32u/sysparams.c NtUserSetSysColors (LGPL-2.1-or-later)
/// Wine: dlls/win32u/sysparams.c NtUserSetSysColors: an IS_INTRESOURCE array is FALSE; each
/// index in range takes its color (the others are skipped); WM_SYSCOLORCHANGE goes to every
/// top-level window, and every window is redrawn. TRUE.
#[win32_derive::dllexport(nolock)]
pub fn SetSysColors(
    ctx: &mut Context,
    cElements: i32,
    lpaElements: u32,
    lpaRgbValues: u32,
) -> bool {
    const WM_SYSCOLORCHANGE: u32 = 0x0015;
    if lpaElements < 0x1_0000 {
        return false;
    }
    for i in 0..u32::try_from(cElements).unwrap_or(0) {
        let off = i.wrapping_mul(4);
        let word = |at: u32| {
            crate::guest::bytes(&ctx.memory, at, 4)
                .and_then(|b| <[u8; 4]>::try_from(b).ok())
                .map(u32::from_le_bytes)
        };
        let (Some(ix), Some(rgb)) = (
            word(lpaElements.wrapping_add(off)),
            word(lpaRgbValues.wrapping_add(off)),
        ) else {
            crate::guest::bad_pointer("SetSysColors", lpaElements);
            return false;
        };
        let ix = ix as i32;
        let mut colors = SYS_COLORS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(c) = usize::try_from(ix).ok().and_then(|i| colors.get_mut(i)) {
            *c = rgb;
        }
    }
    let tops: Vec<u32> = super::lock()
        .windows
        .windows
        .iter()
        .filter(|(_, w)| w.style & 0x4000_0000 == 0)
        .map(|(&h, _)| h)
        .collect();
    for h in tops {
        super::wnd::send_message(ctx, h, WM_SYSCOLORCHANGE, 0, 0);
        super::paint::invalidate_all(h);
    }
    true
}

/// Window chrome isn't drawn here.
#[win32_derive::dllexport(nolock)]
pub fn DrawFocusRect(_ctx: &mut Context, _hDC: u32, _lprc: u32) -> bool {
    crate::faked::faked!("user32", "DrawFocusRect: nothing drawn"); // (issue 1031)
    true
}

/// Wine: dlls/user32/menu.c TrackPopupMenu (NtUserTrackPopupMenuEx with no TPMPARAMS). See
/// menu::track_popup_menu: the menu isn't shown, as if the user dismissed it.
#[win32_derive::dllexport(nolock)]
pub fn TrackPopupMenu(
    ctx: &mut Context,
    hMenu: u32,
    uFlags: u32,
    _x: i32,
    _y: i32,
    _nReserved: i32,
    hWnd: HWND,
    _prcRect: u32,
) -> u32 {
    super::menu::track_popup_menu(ctx, hMenu, uFlags, hWnd.to_raw())
}

/// Wine: dlls/win32u/menu.c NtUserTrackPopupMenuEx (TrackPopupMenuEx is exported as it): as
/// TrackPopupMenu; the TPMPARAMS exclusion rectangle only places the popup, which isn't shown
/// here (menu::track_popup_menu's fake).
#[win32_derive::dllexport(nolock)]
pub fn TrackPopupMenuEx(
    ctx: &mut Context,
    hMenu: u32,
    uFlags: u32,
    _x: i32,
    _y: i32,
    hWnd: HWND,
    _lptpm: u32,
) -> u32 {
    super::menu::track_popup_menu(ctx, hMenu, uFlags, hWnd.to_raw())
}

/// Wine: dlls/user32/tests/wsprintf.c wsprintfATest and wsprintfWTest (their single-byte code
/// page checks: the multi-byte ones are skipped for Windows-1252 there too).
#[cfg(test)]
mod wsprintf_tests {
    use super::*;

    const BUF: u32 = 0x3000;
    const FMT: u32 = 0x3800;

    /// wsprintfA(BUF, fmt, args...) through the varargs entry, with a 32-bit stack.
    fn sprintf(ctx: &mut Context, wide: bool, fmt: &str, args: &[u32]) -> (i32, String) {
        if wide {
            for (i, c) in fmt.encode_utf16().chain([0]).enumerate() {
                ctx.memory.write::<u16>(FMT + 2 * i as u32, c);
            }
        } else {
            crate::guest::write_bytes(&mut ctx.memory, FMT, fmt.as_bytes());
            ctx.memory.write::<u8>(FMT + fmt.len() as u32, 0);
        }
        ctx.cpu.regs.esp = crate::test_util::STACK;
        let mut all = vec![BUF, FMT];
        all.extend_from_slice(args);
        crate::test_util::push_call(ctx, &all);
        let rc = if wide { wsprintfW(ctx) } else { wsprintfA(ctx) };
        let s = if wide {
            ctx.memory.read_wstr(BUF).to_string_lossy()
        } else {
            ctx.memory
                .read_cstr(BUF)
                .iter()
                .map(|&b| b as char)
                .collect()
        };
        (rc, s)
    }

    fn lo_hi(v: u64) -> [u32; 2] {
        [v as u32, (v >> 32) as u32]
    }

    /// wsprintf.c i64_formats (32-bit): the value is a ULONGLONG argument, two stack slots.
    const I64: &[(&str, u64, &str)] = &[
        ("%I64X", (0x12345u64 << 32) | 0x67890a, "123450067890A"),
        ("%I32X", (0x12345u64 << 32) | 0x67890a, "67890A"),
        ("%I64d", 543210u64 * 1000000, "543210000000"),
        ("%I64X", -0x12345i64 as u64, "FFFFFFFFFFFEDCBB"),
        ("%I32x", -0x12345i64 as u64, "fffedcbb"),
        ("%I64u", -123i64 as u64, "18446744073709551493"),
        ("%Id", -12345i64 as u64, "-12345"),
        ("%Ix", (0x12345u64 << 32) | 0x67890a, "67890a"),
        ("%Ix", -0x12345i64 as u64, "fffedcbb"),
        ("%p", -0x12345i64 as u64, "FFFEDCBB"),
    ];

    #[test]
    fn wsprintf_as_wine() {
        let mut ctx = crate::test_util::context();
        let ctx = &mut ctx;
        for wide in [false, true] {
            assert_eq!(
                sprintf(ctx, wide, "%010ld", &[-1i32 as u32]),
                (10, "-000000001".into())
            );
            for &(fmt, v, res) in I64 {
                assert_eq!(
                    sprintf(ctx, wide, fmt, &lo_hi(v)),
                    (res.len() as i32, res.into()),
                    "{fmt}"
                );
            }
        }
        // wsprintfWTest: %2c pads; %c is a WCHAR; %C a CHAR (its low byte), 0xA1 is U+00A1.
        assert_eq!(sprintf(ctx, true, "%2c", &[b'*' as u32]), (2, " *".into()));
        assert_eq!(sprintf(ctx, true, "%c", &[0x2605]), (1, "\u{2605}".into()));
        assert_eq!(sprintf(ctx, true, "%C", &[0xa1]), (1, "\u{a1}".into()));
        assert_eq!(sprintf(ctx, true, "%C", &[0x81a1]), (1, "\u{a1}".into()));
        // wsprintfATest's testcase table, single-byte: %2c of 0xe199 is " \x99".
        let (rc, _) = sprintf(ctx, false, "%2c", &[0xe199]);
        assert_eq!(rc, 2);
        assert_eq!(ctx.memory.read::<[u8; 3]>(BUF), [b' ', 0x99, 0]);
        // A wide character Windows-1252 lacks: its default char.
        assert_eq!(sprintf(ctx, false, "%C", &[0xfffd]), (1, "?".into()));
    }
}

// Microsoft: "NotifyWinEvent function"
#[win32_derive::dllexport]
pub fn NotifyWinEvent(_ctx: &mut Context, event: u32, hwnd: HWND, idObject: i32, idChild: i32) {
    // We have no SetWinEventHook, so nobody can listen and there is nothing to deliver.
    log::trace!("NotifyWinEvent({event:#x}, {hwnd:?}, {idObject}, {idChild})");
    // (Recorded: kernel32/testdata/kept_x86.wine.txt; an invalid handle leaves the last error.)
    if hwnd.is_null() {
        crate::kernel32::set_last_error(1400); // ERROR_INVALID_WINDOW_HANDLE
    }
    crate::faked::faked!(
        kind: "differs",
        "user32",
        "NotifyWinEvent: there is no SetWinEventHook, so nobody can listen and there is nothing to deliver"
    );
}

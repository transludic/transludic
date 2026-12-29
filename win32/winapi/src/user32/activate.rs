//! Window activation: each thread's active window, the foreground window, and the messages that
//! go with a change of either (WM_NCACTIVATE, WM_ACTIVATE, WM_ACTIVATEAPP, the focus).
//!
//! Each thread that makes windows has its own input state (no AttachThreadInput), as on Windows:
//! its active window (GetActiveWindow), and the foreground is one thread's active window
//! (GetForegroundWindow). The legacy host window (window.rs, no table window) has no thread
//! state of its own: until something is activated, the host window is the active and
//! foreground window, as before.
// provenance: wine-informed dlls/win32u/input.c set_active_window, NtUserSetActiveWindow, set_foreground_window (LGPL-2.1-or-later)
// provenance: wine-informed dlls/win32u/window.c activate_other_window, can_activate_window (LGPL-2.1-or-later)
// provenance: wine-informed server/queue.c set_foreground_window, set_active_window handlers (LGPL-2.1-or-later)
// provenance: wine-informed dlls/win32u/message.c handle_internal_message WM_WINE_SETACTIVEWINDOW (LGPL-2.1-or-later)

use runtime::Context;

use super::{
    DESKTOP_HWND, HWND, lock,
    wnd::{focus_window, is_window, send_to_window, set_focus_window_ex},
};

const ERROR_INVALID_WINDOW_HANDLE: u32 = 1400;
const ERROR_ACCESS_DENIED: u32 = 5;
const WS_CHILD: u32 = 0x4000_0000;
const WS_POPUP: u32 = 0x8000_0000;
const WS_MINIMIZE: u32 = 0x2000_0000;
const WS_DISABLED: u32 = 0x0800_0000;
const WM_ACTIVATE: u32 = 0x0006;
const WM_ACTIVATEAPP: u32 = 0x001c;
const WM_QUERYNEWPALETTE: u32 = 0x030f;
const WM_NCACTIVATE: u32 = 0x0086;
const WA_INACTIVE: u32 = 0;
const WA_ACTIVE: u32 = 1;
const WA_CLICKACTIVE: u32 = 2;

/// A table window's style and visibility (None: not a table window).
pub(crate) fn style_vis(hwnd: u32) -> Option<(u32, bool)> {
    lock()
        .windows
        .windows
        .get(&hwnd)
        .map(|w| (w.style, w.visible))
}

/// One of the program's table windows (not the legacy host window, which has no thread state).
fn is_table_window(hwnd: u32) -> bool {
    lock().windows.windows.contains_key(&hwnd)
}

/// The thread that made the window (Wine: get_window_thread); the main thread's for one made
/// before threads were recorded, and for the legacy host window.
pub(crate) fn window_thread(hwnd: u32) -> u32 {
    lock()
        .windows
        .threads
        .get(&hwnd)
        .copied()
        .unwrap_or(super::message::MAIN_THREAD_ID)
}

/// The thread's active window as recorded: None before anything was activated on it.
fn recorded_active(thread: u32) -> Option<u32> {
    lock().windows.active.get(&thread).copied()
}

fn host_window() -> u32 {
    lock().window.as_ref().map_or(0, |w| w.hwnd.to_raw())
}

/// GetActiveWindow for `thread`: its active window; before any activation, the host window.
pub(crate) fn active_window(thread: u32) -> u32 {
    recorded_active(thread).unwrap_or_else(host_window)
}

/// Whether `hwnd`'s caption is drawn active (Wine's WIN_NCACTIVATED) on `thread`: its recorded
/// active window; before any activation, the host window only once visible (a window never
/// shown was never activated: an inactive hidden popup is FALSE on Windows in Wine's win.c
/// test_FlashWindowEx, where the host-window fallback would say active). The legacy host
/// window (no table record: set_active never records it) is always shown, so it counts as
/// active, as GetActiveWindow says (issue 2276).
pub(crate) fn caption_active(thread: u32, hwnd: u32) -> bool {
    match recorded_active(thread) {
        Some(active) => active == hwnd,
        None => host_window() == hwnd && style_vis(hwnd).map_or(true, |(_, visible)| visible),
    }
}

/// GetForegroundWindow: the active window of the foreground thread; 0 when the desktop (no
/// thread) has the foreground; before any activation, the main thread's active window.
pub(crate) fn foreground_window() -> u32 {
    let st = lock();
    match st.windows.foreground {
        None => st
            .windows
            .active
            .get(&super::message::MAIN_THREAD_ID)
            .copied()
            .unwrap_or_else(|| st.window.as_ref().map_or(0, |w| w.hwnd.to_raw())),
        Some(0) => 0,
        Some(t) => st.windows.active.get(&t).copied().unwrap_or(0),
    }
}

/// Wine: dlls/win32u/window.c can_activate_window: visible, not a child, not minimized, not
/// disabled.
fn can_activate_window(hwnd: u32) -> bool {
    match style_vis(hwnd) {
        Some((style, visible)) => {
            visible
                && style & (WS_POPUP | WS_CHILD) != WS_CHILD
                && style & (WS_MINIMIZE | WS_DISABLED) == 0
        }
        None => false,
    }
}

/// GA_ROOT: the window's top-level ancestor (itself for a top-level window).
fn root_of(hwnd: u32) -> u32 {
    let st = lock();
    let ws = &st.windows;
    let mut h = hwnd;
    for _ in 0..64 {
        match ws.windows.get(&h) {
            // (A tree child's parent; a top-level window has none: its owner is `owner`.)
            Some(w) if w.parent != 0 && w.parent != DESKTOP_HWND => h = w.parent,
            _ => break,
        }
    }
    h
}

/// The top-level table windows, newest first (z-order isn't kept: a window made or shown later
/// is taken to be above an older one).
fn top_level_windows() -> Vec<u32> {
    lock()
        .windows
        .windows
        .iter()
        .rev()
        .filter(|(_, w)| w.parent == 0)
        .map(|(&h, _)| h)
        .collect()
}

/// The window was activated: it is its own and each of its owners' last active popup
/// (server/window.c make_window_active; GetLastActivePopup).
fn note_activated(hwnd: u32) {
    let mut st = lock();
    let ws = &mut st.windows;
    let mut owner = hwnd;
    for _ in 0..64 {
        ws.last_active.insert(owner, hwnd);
        match ws.windows.get(&owner) {
            Some(w) if w.parent == 0 && w.owner != 0 => owner = w.owner,
            _ => break,
        }
    }
}

/// Another thread's active window changes (Wine posts that thread WM_WINE_SETACTIVEWINDOW, and
/// it activates the window itself): its state is set here, but the activation messages for its
/// windows aren't sent (they'd run on this thread).
fn set_other_thread_active(thread: u32, hwnd: u32) {
    crate::faked::faked!(
        "user32",
        "activation: another thread's active window changes without its WM_ACTIVATE/WM_ACTIVATEAPP messages"
    );
    lock().windows.active.insert(thread, hwnd);
    if hwnd != 0 {
        note_activated(hwnd);
    }
}

/// The WH_CBT hooks' HCBT_ACTIVATE for `hwnd`: wParam the window, lParam a CBTACTIVATESTRUCT
/// {fMouse, hWndActive} (on the guest stack; 16 bytes with hWndActive at 8 for a 64-bit program,
/// recorded: testdata/rev_msg64.w64.wine.txt); true when a hook refused the activation. Wine:
/// dlls/win32u/input.c set_active_window (after the same-window check, before the old window's
/// WM_NCACTIVATE; a refusal returns FALSE).
fn cbt_refuses(ctx: &mut Context, hwnd: u32, mouse: bool, previous: u32) -> bool {
    const WH_CBT: i32 = 5;
    const HCBT_ACTIVATE: i32 = 5;
    if !super::hooks::has_hooks(ctx, WH_CBT) {
        return false;
    }
    let saved_esp = ctx.cpu.regs.esp;
    let at = saved_esp.wrapping_sub(0x10) & !0xf;
    ctx.memory.write::<u32>(at, mouse as u32);
    if ctx.cpu.long_mode() {
        ctx.memory.write::<u32>(at.wrapping_add(4), 0);
        ctx.memory
            .write::<u64>(at.wrapping_add(8), crate::guest::handle64(previous));
    } else {
        ctx.memory.write::<u32>(at.wrapping_add(4), previous);
    }
    ctx.cpu.regs.esp = at;
    let r = super::hooks::call_hooks(ctx, WH_CBT, HCBT_ACTIVATE, hwnd, at);
    ctx.cpu.regs.esp = saved_esp;
    r != 0
}

/// Wine: dlls/win32u/input.c set_active_window: make `hwnd` (0: none) the calling thread's
/// active window. The old one gets WM_NCACTIVATE(FALSE) and WM_ACTIVATE(WA_INACTIVE); when the
/// thread owning the active window changes, each top-level window of the old thread gets
/// WM_ACTIVATEAPP(FALSE, the new thread) and each of the new one's WM_ACTIVATEAPP(TRUE, the old
/// thread); the new one gets WM_QUERYNEWPALETTE, WM_NCACTIVATE and WM_ACTIVATE, then (`focus`)
/// the focus unless it already holds it. `quiet`: the new window's own messages (its
/// WM_QUERYNEWPALETTE, WM_ACTIVATEAPP, WM_NCACTIVATE, WM_ACTIVATE and WM_SETFOCUS) aren't sent:
/// the host window's show, for which ShowWindow posts its own activation messages; the old
/// window's still are. None: the window can't be activated by this thread (Wine's server
/// refuses another thread's window, STATUS_ACCESS_DENIED).
pub(crate) fn set_active_window(
    ctx: &mut Context,
    hwnd: u32,
    mouse: bool,
    focus: bool,
    new_active_thread_id: u32,
    quiet: bool,
) -> Option<u32> {
    let thread = ctx.thread_id;
    let previous = recorded_active(thread).unwrap_or(0);
    if previous == hwnd {
        return Some(hwnd);
    }
    if cbt_refuses(ctx, hwnd, mouse, previous) {
        return None;
    }
    if is_window(previous) {
        send_to_window(ctx, previous, WM_NCACTIVATE, 0, hwnd);
        let iconic = style_vis(previous).is_some_and(|(s, _)| s & WS_MINIMIZE != 0);
        let wparam = WA_INACTIVE | if iconic { 0x20 << 16 } else { 0 };
        send_to_window(ctx, previous, WM_ACTIVATE, wparam, hwnd);
    }
    // server/queue.c set_active_window: 0 or a window of this thread's input.
    if hwnd != 0 && !is_table_window(hwnd) {
        crate::kernel32::set_last_error(ERROR_INVALID_WINDOW_HANDLE);
        return None;
    }
    if hwnd != 0 && window_thread(hwnd) != thread {
        crate::kernel32::set_last_error(ERROR_ACCESS_DENIED);
        return None;
    }
    let previous = lock().windows.active.insert(thread, hwnd).unwrap_or(0);
    if hwnd != 0 {
        note_activated(hwnd);
    }
    if previous == hwnd {
        return Some(previous);
    }
    if hwnd != 0 && !quiet {
        // (A nonzero answer would broadcast WM_PALETTEISCHANGING: there are no palettes to
        // realize here, and no other program's windows to tell.)
        send_to_window(ctx, hwnd, WM_QUERYNEWPALETTE, 0, 0);
        if !is_window(hwnd) {
            return None;
        }
    }
    let old_thread = if previous != 0 {
        window_thread(previous)
    } else {
        0
    };
    let new_thread = if hwnd != 0 { window_thread(hwnd) } else { 0 };
    if old_thread != new_thread {
        let list = top_level_windows();
        if old_thread != 0 {
            let to = if new_active_thread_id == 0 {
                new_thread
            } else {
                new_active_thread_id
            };
            for &w in &list {
                if is_table_window(w) && window_thread(w) == old_thread {
                    send_to_window(ctx, w, WM_ACTIVATEAPP, 0, to);
                }
            }
        }
        if new_thread != 0 {
            for &w in &list {
                if is_table_window(w) && window_thread(w) == new_thread && !(quiet && w == hwnd) {
                    send_to_window(ctx, w, WM_ACTIVATEAPP, 1, old_thread);
                }
            }
        }
    }
    if !quiet && is_window(hwnd) {
        let fg = (hwnd == foreground_window()) as u32;
        send_to_window(ctx, hwnd, WM_NCACTIVATE, fg, previous);
        let iconic = style_vis(hwnd).is_some_and(|(s, _)| s & WS_MINIMIZE != 0);
        let wa = if mouse { WA_CLICKACTIVE } else { WA_ACTIVE };
        send_to_window(
            ctx,
            hwnd,
            WM_ACTIVATE,
            wa | if iconic { 0x20 << 16 } else { 0 },
            previous,
        );
        // (WM_PARENTNOTIFY posted to the desktop window: it has no procedure here.)
    }
    // Now the focus, if the window is still the active one.
    if focus && recorded_active(thread) == Some(hwnd) {
        let had_focus = {
            let mut st = lock();
            if st.windows.focus.is_none() {
                st.windows.focus = Some(hwnd);
                false
            } else {
                true
            }
        };
        if !had_focus {
            // Nothing has had the focus yet (GetFocus reports the host window meanwhile, but
            // it was never told): no WM_KILLFOCUS.
            if !quiet && hwnd != 0 && is_window(hwnd) {
                send_to_window(ctx, hwnd, super::wnd::WM_SETFOCUS, 0, 0);
            }
        } else {
            let f = focus_window();
            if f == 0 || hwnd == 0 || root_of(f) != hwnd {
                set_focus_window_ex(ctx, hwnd, !quiet);
            }
        }
    }
    Some(previous)
}

/// Wine: dlls/win32u/input.c set_foreground_window (server/queue.c set_foreground_window):
/// make `hwnd`'s thread the foreground one with `hwnd` its active window; the desktop window
/// leaves no thread in the foreground. The calling thread's own active window changes through
/// set_active_window (with its messages); another thread's is set directly. FALSE with
/// ERROR_INVALID_WINDOW_HANDLE for a handle that isn't a window. The foreground lock applies
/// only while another application has the foreground (the host's focus loss, issue 1799): then
/// no window of the program can take it (FALSE, ERROR_ACCESS_DENIED). The user switching back
/// (regain_foreground) is the shell's call, made after the loss is cleared, so it isn't locked.
pub(crate) fn set_foreground_window(
    ctx: &mut Context,
    hwnd: u32,
    mouse: bool,
    quiet: bool,
) -> bool {
    let desktop = hwnd == DESKTOP_HWND;
    if !desktop && !is_table_window(hwnd) {
        if hwnd != 0 && is_window(hwnd) {
            return true; // the legacy host window: always the foreground one
        }
        crate::kernel32::set_last_error(ERROR_INVALID_WINDOW_HANDLE);
        return false;
    }
    // server/window.c make_window_foreground: a child window can't be (is_child).
    if !desktop && style_vis(hwnd).is_some_and(|(s, _)| s & (WS_POPUP | WS_CHILD) == WS_CHILD) {
        crate::kernel32::set_last_error(ERROR_INVALID_WINDOW_HANDLE);
        return false;
    }
    // Microsoft (SetForegroundWindow's documented rules, per process): a process that isn't
    // the foreground one and received no newer input can't take the foreground. Wine:
    // server/queue.c DECL_HANDLER(set_foreground_window) refuses it (STATUS_ACCESS_DENIED) too,
    // but lets each window through once (make_window_foreground's set_foreground), which would
    // unlock the program for the rest of the blur: not followed (a window first shown in the
    // background, a launcher's game window or a MessageBox, would re-activate the program).
    // Every caller here is a non-internal one in Wine (SetForegroundWindow, ShowWindow,
    // SetFocus, activate_other_window).
    if !desktop && foreground_thread() == Some(OTHER_APP_THREAD) && host_lost().is_some() {
        crate::kernel32::set_last_error(ERROR_ACCESS_DENIED);
        return false;
    }
    let thread = ctx.thread_id;
    let new_thread = if desktop { 0 } else { window_thread(hwnd) };
    let fg_thread = lock()
        .windows
        .foreground
        .unwrap_or(super::message::MAIN_THREAD_ID);
    let previous = if fg_thread == 0 {
        0
    } else {
        recorded_active(fg_thread).unwrap_or(0)
    };
    let send_msg_old = previous != 0 && fg_thread != thread;
    lock().windows.foreground = Some(new_thread);
    let send_msg_new = new_thread != thread;
    let mut ret = true;
    if previous != hwnd {
        if send_msg_old {
            set_other_thread_active(fg_thread, 0);
        } else if send_msg_new {
            ret = set_active_window(ctx, 0, mouse, true, new_thread, quiet).is_some();
        }
        if send_msg_new {
            if !desktop {
                set_other_thread_active(new_thread, hwnd);
            }
        } else {
            ret = set_active_window(ctx, hwnd, mouse, true, 0, quiet).is_some();
        }
    }
    ret
}

/// Wine: dlls/win32u/window.c activate_other_window: `hwnd` (the active window) is hidden or
/// destroyed; activate its owner, else the next window that can be, else none.
pub(crate) fn activate_other_window(ctx: &mut Context, hwnd: u32) {
    let mut to = 0;
    if let Some((style, _)) = style_vis(hwnd) {
        let owner = lock().windows.windows.get(&hwnd).map_or(0, |w| w.owner);
        if style & WS_POPUP != 0 && owner != 0 && owner != DESKTOP_HWND {
            let root = root_of(owner);
            if can_activate_window(root) {
                to = root;
            }
        }
    }
    if to == 0 {
        // Any other window that can be activated, the ones it owns included: hidden
        // (SW_HIDE), its shown owned popups are left; destroyed, its owned windows are already
        // gone (destroy_window_tree destroys them first). Issue 1801.
        to = top_level_windows()
            .into_iter()
            .find(|&w| w != hwnd && can_activate_window(w))
            .unwrap_or(0);
    }
    let fg = foreground_window();
    if (fg == 0 || hwnd == fg) && set_foreground_window(ctx, to, false, false) {
        return;
    }
    if set_active(ctx, to) != 0 {
        set_active(ctx, 0);
    }
}

/// Wine: dlls/win32u/input.c NtUserSetActiveWindow: an invalid window is 0 with
/// ERROR_INVALID_WINDOW_HANDLE; a child leaves the active window as it is (Windows doesn't fail
/// it); else set_active_window, the previous active window (0 on failure).
pub(crate) fn set_active(ctx: &mut Context, hwnd: u32) -> u32 {
    if hwnd != 0 {
        if hwnd == DESKTOP_HWND {
            // win.c test_SetActiveWindow: NULL, the last error unchanged (Wine's todo).
            return 0;
        }
        if !is_window(hwnd) {
            crate::kernel32::set_last_error(ERROR_INVALID_WINDOW_HANDLE);
            return 0;
        }
        if !is_table_window(hwnd) {
            return active_window(ctx.thread_id); // the legacy host window: always active
        }
        let (style, _) = style_vis(hwnd).unwrap_or((0, false));
        if style & (WS_POPUP | WS_CHILD) == WS_CHILD {
            return active_window(ctx.thread_id);
        }
    }
    set_active_window(ctx, hwnd, false, true, 0, false).unwrap_or(0)
}

/// A shown top-level window is activated (Wine: set_window_pos without SWP_NOACTIVATE calls
/// set_foreground_window for a window that isn't a child or minimized). `from_show`
/// (ShowWindow): the host window's activation is quiet, its own messages left to ShowWindow,
/// which posts it WM_ACTIVATEAPP, WM_ACTIVATE and WM_SETFOCUS (programs wait for them). True when
/// that quiet activation happened (this call made the host window the active one).
pub(crate) fn activate_shown(ctx: &mut Context, hwnd: u32, from_show: bool) -> bool {
    let Some((style, _)) = style_vis(hwnd) else {
        return false;
    };
    if style & (WS_CHILD | WS_POPUP) == WS_CHILD || style & WS_MINIMIZE != 0 {
        return false;
    }
    let quiet = from_show && host_window() == hwnd;
    let before = recorded_active(ctx.thread_id);
    set_foreground_window(ctx, hwnd, false, quiet);
    quiet && before != Some(hwnd) && recorded_active(ctx.thread_id) == Some(hwnd)
}

/// The window is going (DestroyWindow, before WM_DESTROY) or hidden (ShowWindow(SW_HIDE)):
/// if it's the calling thread's active window, another is activated (Wine: send_destroy_message
/// and show_window).
pub(crate) fn leaving(ctx: &mut Context, hwnd: u32) {
    if recorded_active(ctx.thread_id) == Some(hwnd) {
        activate_other_window(ctx, hwnd);
    }
}

/// A destroyed window's activation state: no thread's active window any more.
pub(crate) fn forget(hwnd: u32) {
    let mut st = lock();
    let ws = &mut st.windows;
    ws.threads.remove(&hwnd);
    for a in ws.active.values_mut() {
        if *a == hwnd {
            *a = 0;
        }
    }
}

/// GetActiveWindow's HWND for the calling thread.
pub(crate) fn get_active(ctx: &Context) -> HWND {
    HWND::from_raw(active_window(ctx.thread_id))
}

/// The thread of the application the host's focus loss gives the foreground to (another
/// process's: no window or thread of the program has it). WM_ACTIVATEAPP(FALSE)'s lParam.
pub(crate) const OTHER_APP_THREAD: u32 = 0x7fff_0626;

fn foreground_thread() -> Option<u32> {
    lock().windows.foreground
}

/// The internal message a host focus change waits as in the main thread's queue (a value no
/// program posts: Wine's internal messages are 0x80000000 and up too). message.rs's
/// deliver_host_focus takes it before any posted message; wParam: 1 activate, 0 deactivate.
pub(crate) const WM_HOST_FOCUS: u32 = 0x8000_1626;
/// The same for the host window's size or state: wParam is what changed (vulkan.rs host_size).
pub(crate) const WM_HOST_SIZE: u32 = 0x8000_3490;

/// Whether `message` is one of these two.
pub(crate) fn is_host_change(message: u32) -> bool {
    matches!(message, WM_HOST_FOCUS | WM_HOST_SIZE)
}

/// The host change that waited as `msg`, told to the program now.
pub(crate) fn host_change(ctx: &mut Context, msg: &super::MSG) {
    match msg.message {
        WM_HOST_SIZE => super::vulkan::host_size(ctx, msg.wParam),
        _ => host_focus(ctx, msg.wParam != 0),
    }
}

/// After the host's focus loss: the window that was active then, to activate on its return
/// (0: none was). None: the program has the foreground.
static HOST_LOST: std::sync::Mutex<Option<u32>> = std::sync::Mutex::new(None);

fn host_lost() -> std::sync::MutexGuard<'static, Option<u32>> {
    HOST_LOST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

thread_local! {
    /// Counts the host focus changes applied: a change whose sends a newer one came inside (a
    /// handler pumping messages) sees it moved, and skips its own remaining steps.
    static HOST_FOCUS_GEN: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// The number of host focus changes applied so far (see HOST_FOCUS_GEN).
fn host_focus_generation() -> u64 {
    HOST_FOCUS_GEN.with(std::cell::Cell::get)
}

fn next_host_focus_generation() -> u64 {
    HOST_FOCUS_GEN.with(|g| {
        let n = g.get().wrapping_add(1);
        g.set(n);
        n
    })
}

/// The host's focus changed (host::Message::Deactivate / Activate, issue 1626), delivered on the
/// main thread inside PeekMessage/GetMessage, as Windows delivers the other thread's sent
/// messages there. A loss is another application taking the foreground; a return, the user
/// switching back. A second loss, or a return without a loss before it, changes nothing.
///
/// Re-entrant, as Windows delivers sent messages inside a window procedure's own
/// PeekMessage/GetMessage: the change is recorded before its messages are sent, so a change
/// heard inside them (a WM_ACTIVATEAPP(FALSE) handler's pause loop waiting for the return; a
/// surface restore pumping messages) is delivered there, nested (issue 1637). The outer change
/// then goes on as Wine's set_active_window does (it leaves the focus alone once its window is
/// no longer the active one, and sends the rest); only this file's own steps after it (the
/// legacy host window's sends, the minimized window's restore) are skipped once superseded.
pub(crate) fn host_focus(ctx: &mut Context, active: bool) {
    let lost = *host_lost();
    match (active, lost) {
        (false, None) => {
            let was = active_window(ctx.thread_id);
            *host_lost() = Some(was);
            let generation = next_host_focus_generation();
            lose_foreground(ctx, was, generation);
        }
        (true, Some(was)) => {
            *host_lost() = None;
            let generation = next_host_focus_generation();
            regain_foreground(ctx, was, generation);
        }
        (false, Some(_)) => log::debug!("host focus lost again: already inactive"),
        (true, None) => log::debug!("host focus gained without a loss before it: already active"),
    }
}

/// Whether a host focus change came after the one numbered `generation` (it superseded it).
fn superseded(generation: u64) -> bool {
    host_focus_generation() != generation
}

/// Another application takes the foreground. Wine: its SetForegroundWindow (win32u input.c
/// set_foreground_window) sends this thread WM_WINE_SETACTIVEWINDOW(0, its thread), whose
/// handler (win32u message.c) runs set_active_window(0, focus, that thread): the active window
/// gets WM_NCACTIVATE(FALSE) and WM_ACTIVATE(WA_INACTIVE), each top-level window
/// WM_ACTIVATEAPP(FALSE, that thread), the focus window WM_KILLFOCUS (msg.c
/// SetForegroundWindowSeq, which passes on Windows). The legacy host window (no table window,
/// no recorded activation) gets the same from its class procedure. `was`: the window that was
/// active. A return heard inside these sends supersedes the loss: nothing more of it is sent.
fn lose_foreground(ctx: &mut Context, was: u32, generation: u64) {
    crate::faked::faked!(
        kind: "differs",
        "user32",
        "host focus loss: GetForegroundWindow is NULL while another application has the foreground (Windows: that application's window)"
    );
    let thread = ctx.thread_id;
    lock().windows.foreground = Some(OTHER_APP_THREAD);
    // The clip ends with the foreground (recorded: testdata/user32_clip_release.wine.txt).
    super::cursor_clip::reset_clip_cursor();
    if recorded_active(thread).is_some_and(|w| w != 0) {
        set_active_window(ctx, 0, false, true, OTHER_APP_THREAD, false);
        return;
    }
    // Nothing recorded active: the legacy host window (active and focused since it was shown).
    lock().windows.active.insert(thread, 0);
    if was != 0 && is_window(was) {
        let sends = [
            (WM_NCACTIVATE, 0, 0),
            (WM_ACTIVATE, WA_INACTIVE, 0),
            (WM_ACTIVATEAPP, 0, OTHER_APP_THREAD),
        ];
        for (msg, wparam, lparam) in sends {
            if superseded(generation) {
                return;
            }
            send_to_window(ctx, was, msg, wparam, lparam);
        }
    }
    if !superseded(generation) && focus_window() != 0 {
        set_focus_window_ex(ctx, 0, true);
    }
}

/// The user switches back to the program (Windows: the shell's SetForegroundWindow of its
/// window, which this thread hears as WM_WINE_SETACTIVEWINDOW(window): set_active_window with
/// the focus): WM_QUERYNEWPALETTE, WM_ACTIVATEAPP(TRUE) to each top-level window,
/// WM_NCACTIVATE(TRUE), WM_ACTIVATE(WA_ACTIVE), WM_SETFOCUS (msg.c WmSWP_ShowOverlappedSeq).
/// `was`: the window active at the loss; if it is gone, the host window. A minimized window is
/// restored afterwards, as the taskbar click that brings it back does. A loss heard inside these
/// sends supersedes the return: nothing more of it is sent.
fn regain_foreground(ctx: &mut Context, was: u32, generation: u64) {
    let to = if was != 0 && is_window(was) {
        was
    } else {
        host_window()
    };
    if to == 0 || !is_window(to) {
        lock().windows.foreground = None;
        return;
    }
    if is_table_window(to) {
        set_foreground_window(ctx, to, false, false);
    } else {
        // The legacy host window: back to having no recorded activation (it is the active and
        // foreground window then).
        let thread = ctx.thread_id;
        {
            let mut st = lock();
            st.windows.active.remove(&thread);
            st.windows.foreground = None;
        }
        let sends = [
            (WM_QUERYNEWPALETTE, 0, 0),
            (WM_ACTIVATEAPP, 1, 0),
            (WM_NCACTIVATE, 1, 0),
            (WM_ACTIVATE, WA_ACTIVE, 0),
        ];
        for (msg, wparam, lparam) in sends {
            if superseded(generation) {
                return;
            }
            send_to_window(ctx, to, msg, wparam, lparam);
        }
        if !superseded(generation) && focus_window() == 0 {
            set_focus_window_ex(ctx, to, true);
        }
    }
    if superseded(generation) {
        return;
    }
    if style_vis(to).is_some_and(|(s, _)| s & WS_MINIMIZE != 0) {
        crate::faked::faked!(
            "user32",
            "host focus return: a minimized window is restored (Windows: the user's taskbar click restores it)"
        );
        super::ShowWindow(ctx, HWND::from_raw(to), 9); // SW_RESTORE
    }
}

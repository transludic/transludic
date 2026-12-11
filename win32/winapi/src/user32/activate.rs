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

use runtime::Context;

use super::{
    DESKTOP_HWND, HWND, state,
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
fn style_vis(hwnd: u32) -> Option<(u32, bool)> {
    state()
        .windows
        .borrow()
        .windows
        .get(&hwnd)
        .map(|w| (w.style, w.visible))
}

/// One of the program's table windows (not the legacy host window, which has no thread state).
fn is_table_window(hwnd: u32) -> bool {
    state().windows.borrow().windows.contains_key(&hwnd)
}

/// The thread that made the window (Wine: get_window_thread); the main thread's for one made
/// before threads were recorded, and for the legacy host window.
pub(crate) fn window_thread(hwnd: u32) -> u32 {
    state()
        .windows
        .borrow()
        .threads
        .get(&hwnd)
        .copied()
        .unwrap_or(super::message::MAIN_THREAD_ID)
}

/// The thread's active window as recorded: None before anything was activated on it.
fn recorded_active(thread: u32) -> Option<u32> {
    state().windows.borrow().active.get(&thread).copied()
}

fn host_window() -> u32 {
    state()
        .window
        .borrow()
        .as_ref()
        .map_or(0, |w| w.borrow().hwnd.to_raw())
}

/// GetActiveWindow for `thread`: its active window; before any activation, the host window.
pub(crate) fn active_window(thread: u32) -> u32 {
    recorded_active(thread).unwrap_or_else(host_window)
}

/// GetForegroundWindow: the active window of the foreground thread; 0 when the desktop (no
/// thread) has the foreground; before any activation, the main thread's active window.
pub(crate) fn foreground_window() -> u32 {
    let foreground = state().windows.borrow().foreground;
    match foreground {
        None => active_window(super::message::MAIN_THREAD_ID),
        Some(0) => 0,
        Some(t) => recorded_active(t).unwrap_or(0),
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
    let mut h = hwnd;
    for _ in 0..64 {
        let ws = state().windows.borrow();
        match ws.windows.get(&h) {
            Some(w) if w.style & WS_CHILD != 0 && w.parent != 0 && w.parent != DESKTOP_HWND => {
                h = w.parent
            }
            _ => break,
        }
    }
    h
}

/// The top-level table windows, newest first (z-order isn't kept: a window made or shown later
/// is taken to be above an older one).
fn top_level_windows() -> Vec<u32> {
    state()
        .windows
        .borrow()
        .windows
        .iter()
        .rev()
        .filter(|(_, w)| w.style & WS_CHILD == 0)
        .map(|(&h, _)| h)
        .collect()
}

/// The window was activated: it is its own and each of its owners' last active popup
/// (server/window.c make_window_active; GetLastActivePopup).
fn note_activated(hwnd: u32) {
    let mut ws = state().windows.borrow_mut();
    let mut owner = hwnd;
    for _ in 0..64 {
        ws.last_active.insert(owner, hwnd);
        match ws.windows.get(&owner) {
            Some(w) if w.style & WS_CHILD == 0 && w.parent != 0 => owner = w.parent,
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
    state().windows.borrow_mut().active.insert(thread, hwnd);
    if hwnd != 0 {
        note_activated(hwnd);
    }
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
    // (The WH_CBT HCBT_ACTIVATE hook isn't called: SetWindowsHookEx(WH_CBT) isn't kept.)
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
    let previous = state()
        .windows
        .borrow_mut()
        .active
        .insert(thread, hwnd)
        .unwrap_or(0);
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
        if state().windows.borrow().focus.is_none() {
            // Nothing has had the focus yet (GetFocus reports the host window meanwhile, but
            // it was never told): no WM_KILLFOCUS.
            state().windows.borrow_mut().focus = Some(hwnd);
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
/// ERROR_INVALID_WINDOW_HANDLE for a handle that isn't a window. (Windows' foreground lock,
/// which refuses a program that isn't in the foreground, doesn't apply: there's no other
/// program.)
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
    let thread = ctx.thread_id;
    let new_thread = if desktop { 0 } else { window_thread(hwnd) };
    let fg_thread = state()
        .windows
        .borrow()
        .foreground
        .unwrap_or(super::message::MAIN_THREAD_ID);
    let previous = if fg_thread == 0 {
        0
    } else {
        recorded_active(fg_thread).unwrap_or(0)
    };
    let send_msg_old = previous != 0 && fg_thread != thread;
    state().windows.borrow_mut().foreground = Some(new_thread);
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

/// Whether top-level window `w` is owned, directly or through its owners, by `owner`.
fn owned_by(w: u32, owner: u32) -> bool {
    let ws = state().windows.borrow();
    let mut h = w;
    for _ in 0..64 {
        match ws.windows.get(&h) {
            Some(i) if i.style & WS_CHILD == 0 && i.parent != 0 && i.parent != DESKTOP_HWND => {
                if i.parent == owner {
                    return true;
                }
                h = i.parent;
            }
            _ => return false,
        }
    }
    false
}

/// Wine: dlls/win32u/window.c activate_other_window: `hwnd` (the active window) is hidden or
/// destroyed; activate its owner, else the next window that can be, else none.
pub(crate) fn activate_other_window(ctx: &mut Context, hwnd: u32) {
    let mut to = 0;
    if let Some((style, _)) = style_vis(hwnd) {
        let owner = state()
            .windows
            .borrow()
            .windows
            .get(&hwnd)
            .map_or(0, |w| w.parent);
        if style & WS_POPUP != 0 && owner != 0 && owner != DESKTOP_HWND {
            let root = root_of(owner);
            if can_activate_window(root) {
                to = root;
            }
        }
    }
    if to == 0 {
        // (Wine destroys a window's owned windows before activate_other_window runs: never
        // candidates.)
        to = top_level_windows()
            .into_iter()
            .find(|&w| w != hwnd && !owned_by(w, hwnd) && can_activate_window(w))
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
    let mut ws = state().windows.borrow_mut();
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

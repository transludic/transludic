//! DirectDraw's exclusive-mode window procedure (issue 1227): SetCooperativeLevel(DDSCL_EXCLUSIVE)
//! subclasses the window with ddraw's own procedure, which handles the messages ddraw cares about
//! and passes every message on to the program's procedure; leaving exclusive mode, or the last
//! Release of the DirectDraw object, puts the program's procedure back. Shared by ddraw and d3d6
//! (each exports its own `DDrawWindowProc`, so the procedure is an address of the DLL in use).
//!
//! Wine: dlls/wined3d/wined3d_main.c wined3d_register_window, restore_wndproc,
//! wined3d_unregister_window and wined3d_wndproc (the table is keyed by window, one per process),
//! called from dlls/wined3d/device.c wined3d_device_acquire_focus_window and
//! wined3d_device_release_focus_window, which dlls/ddraw/ddraw.c ddraw_set_cooperative_level
//! calls (and ddraw_destroy, through SetCooperativeLevel(NULL, DDSCL_NORMAL)).
// provenance: wine-informed (behaviour from Wine's wined3d_main.c and tests/ddraw*.c test_wndproc; own structure)

use std::sync::{Mutex, MutexGuard, PoisonError};

use runtime::Context;

/// One subclassed window (Wine: struct wined3d_wndproc).
#[derive(Clone, Copy)]
struct Entry {
    window: u32,
    /// The procedure the window had before ddraw's (Wine: entry->proc).
    proc_: u32,
    /// ddraw's procedure, as installed (Wine: wined3d_wndproc).
    hook: u32,
    /// The DLL whose DirectDraw object owns the window (Wine: entry->device): "ddraw" or "d3d6",
    /// whose activation handling WM_ACTIVATEAPP runs.
    dll: &'static str,
    /// The device still owns the window (Wine: entry->device != NULL). An entry whose window got
    /// another procedure after ddraw's stays, inactive, when the device lets the window go: the
    /// hook (if the program still calls it) then only passes messages on.
    active: bool,
    /// The host page's focus loss was heard and kept the device (window_proc): the next
    /// activation is its return, and leaves the device alone too.
    host_kept: bool,
}

/// The process's subclassed windows (Wine: wndproc_table, under wined3d_wndproc_cs).
static TABLE: Mutex<Vec<Entry>> = Mutex::new(Vec::new());

fn table() -> MutexGuard<'static, Vec<Entry>> {
    TABLE.lock().unwrap_or_else(PoisonError::into_inner)
}

const WM_DESTROY: u32 = 0x0002;
const WM_ACTIVATEAPP: u32 = 0x001c;
const WM_DISPLAYCHANGE: u32 = 0x007e;

/// The name of the hook's export in ddraw and d3d6.
pub const EXPORT: &str = "DDrawWindowProc";

fn find(window: u32) -> Option<Entry> {
    table().iter().find(|e| e.window == window).copied()
}

/// wined3d_device_acquire_focus_window: subclass `window` with `dll`'s DDrawWindowProc. A window
/// already in the table keeps its procedure (Wine's wined3d_register_window returns early for an
/// entry it has, even an inactive one: ddraw1.c test_wndproc, SetWindowLongPtr after the second
/// DDSCL_EXCLUSIVE returns DefWindowProcA, not ddraw's procedure). Then, whether or not the
/// window was subclassed here, Wine's SetWindowPos(window, 0, 0, 0, 0, 0, SWP_NOSIZE |
/// SWP_NOMOVE): without SWP_NOACTIVATE it activates the window and makes it the foreground one
/// (tests/ddrawmodes.c:708 and :914, issue 1385). The screensaver switch-off isn't done (faked).
pub fn acquire(ctx: &mut Context, window: u32, dll: &'static str) {
    subclass(window, dll);
    use crate::user32::fullscreen::{SWP_NOMOVE, SWP_NOSIZE};
    super::with_user32(|| {
        crate::user32::SetWindowPos(
            ctx,
            crate::user32::HWND::from_raw(window),
            0, // HWND_TOP
            0,
            0,
            0,
            0,
            SWP_NOSIZE | SWP_NOMOVE,
        );
    });
}

/// acquire's wined3d_register_window part.
fn subclass(window: u32, dll: &'static str) {
    // Entries whose window is gone (Wine keeps them; handles aren't reused there, ours could be).
    let existing: Vec<u32> = table().iter().map(|e| e.window).collect();
    if !existing.is_empty() {
        let gone: Vec<u32> = super::with_user32(|| {
            existing
                .into_iter()
                .filter(|&w| crate::user32::window_proc(w).is_none())
                .collect()
        });
        if !gone.is_empty() {
            table().retain(|e| !gone.contains(&e.window));
        }
    }
    if find(window).is_some() {
        return;
    }
    let Some(hook) = crate::kernel32::lookup_export(dll, EXPORT) else {
        crate::faked::faked!(
            kind: "differs",
            "ddraw",
            "SetCooperativeLevel(DDSCL_EXCLUSIVE): the program has no DDrawWindowProc builtin (layout without it), so the window isn't subclassed"
        );
        return;
    };
    let Some(old) = super::with_user32(|| crate::user32::replace_window_proc(window, hook)) else {
        crate::faked::faked!(
            kind: "differs",
            "ddraw",
            "SetCooperativeLevel(DDSCL_EXCLUSIVE): the legacy single host window (no THESEUS_CLASS_WINDOWS) keeps its procedure"
        );
        return;
    };
    crate::faked::faked!(
        "ddraw",
        "SetCooperativeLevel(DDSCL_EXCLUSIVE): no screensaver switch-off on taking the focus window"
    );
    table().push(Entry {
        window,
        proc_: old,
        hook,
        dll,
        active: true,
        host_kept: false,
    });
}

/// wined3d_device_release_focus_window -> wined3d_unregister_window: the program's procedure goes
/// back if the window's procedure is still ddraw's (restore_wndproc); otherwise the entry stays,
/// inactive, and the window keeps the procedure the program gave it.
pub fn release(window: u32) {
    let Some(e) = find(window) else { return };
    let restored = super::with_user32(|| {
        let restored = crate::user32::window_proc(window) == Some(e.hook);
        if restored {
            crate::user32::replace_window_proc(window, e.proc_);
        }
        restored
    });
    let mut t = table();
    if restored {
        t.retain(|x| x.window != window);
    } else if let Some(x) = t.iter_mut().find(|x| x.window == window) {
        x.active = false;
    }
}

/// Whether this WM_ACTIVATEAPP is the host page's focus loss or its return, which leave the
/// exclusive device alone (deusex-web issue 1858). The loss is user32's host_focus: another
/// application's thread (OTHER_APP_THREAD) in lParam, which no deactivation inside the program
/// names. Windows hands that application the screen: ddraw restores the desktop's mode,
/// minimizes the window and loses the device, and Restore is DDERR_WRONGMODE until the return.
/// In a browser the page's game stays on the screen and nothing else draws there (a blur: the
/// player clicked another window; a hidden page: the program is paused anyway), and games that
/// Lock every frame and treat a failed Restore as fatal (the Curse of Monkey Island demo) quit.
/// The program still hears the activation messages (games that pause or mute on them do). The
/// return is the next activation after a kept loss.
fn host_focus_change(hwnd: u32, wparam: u32, lparam: u32) -> bool {
    let mut t = table();
    let Some(e) = t.iter_mut().find(|e| e.window == hwnd) else {
        return false;
    };
    if wparam == 0 {
        e.host_kept = lparam == crate::user32::OTHER_APP_THREAD;
        e.host_kept
    } else {
        std::mem::take(&mut e.host_kept)
    }
}

/// DDrawWindowProc's body (Wine: wined3d_wndproc and device_process_message): a window not in the
/// table gets DefWindowProc; an active entry's WM_DESTROY lets the window go; every message then
/// goes to the program's procedure. No RefMut of user32 or ddraw state is held across the call.
pub fn window_proc(ctx: &mut Context, hwnd: u32, msg: u32, wparam: u32, lparam: u32) -> u32 {
    let Some(e) = find(hwnd) else {
        log::warn!("DDrawWindowProc({hwnd:#x}, {msg:#x}): window not subclassed by ddraw");
        return super::with_user32(|| {
            crate::user32::call_wndproc(ctx, 0, hwnd, msg, wparam, lparam)
        });
    };
    if e.active {
        match msg {
            WM_DESTROY => release(hwnd),
            // Wine: dlls/wined3d/device.c device_process_message -> dlls/wined3d/swapchain.c
            // wined3d_swapchain_activate (and dlls/ddraw/ddraw.c device_parent_activate): on activation the
            // window is refitted and ddraw's mode reapplied; on deactivation the registry's mode
            // comes back, the device is lost and the window minimized (issue 1239).
            WM_ACTIVATEAPP if host_focus_change(hwnd, wparam, lparam) => {
                crate::faked::faked!(
                    kind: "differs",
                    "ddraw",
                    "the host page's focus loss and return keep an exclusive window's device: no display mode restore, minimize or lost surfaces (Windows: the application taking the foreground takes the screen; the page's game stays on it, issue 1858)"
                );
            }
            WM_ACTIVATEAPP => match e.dll {
                "d3d6" => super::with_user32(|| crate::d3d6::activate_app(ctx, hwnd, wparam != 0)),
                _ => super::methods::activate_app(ctx, hwnd, wparam != 0),
            },
            // Wine: device_process_message's WM_DISPLAYCHANGE -> device_parent_mode_changed
            // (ddraw's own mode sets do it inline: methods::display_changed skips those).
            WM_DISPLAYCHANGE if e.dll == "ddraw" => super::methods::display_changed(ctx, hwnd),
            WM_DISPLAYCHANGE => crate::d3d6::display_changed(hwnd),
            _ => {}
        }
    }
    // (Recorded for the exit report once, by the call that reached this procedure.)
    super::with_user32(|| {
        crate::user32::call_subclassed_wndproc(ctx, e.proc_, hwnd, msg, wparam, lparam)
    })
}

// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// min_max_info follows Wine's get_min_max_info (issue 1447); the rest is this project's. See
// NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/win32u/window.c:
//   Copyright 1993, 1994 Alexandre Julliard
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
//! Window classes and windows as Unreal's WWindow framework uses them: several classes and
//! windows, per-window procedures and longs (subclassing through GWL_WNDPROC and
//! CallWindowProc), and the messages CreateWindowEx sends synchronously.
//!
//! Only one window is shown on the host: the first top-level window created gets the host
//! window (see window.rs; GetDC, painting and input all go to it). The others exist for the
//! application's bookkeeping.
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

use std::collections::BTreeMap;

use runtime::{Cont, Context};

use crate::{
    Ptr, RECT,
    user32::{HWND, State, WndClass, lock},
};

pub struct ClassInfo {
    /// The class's own id (WndInfo::class): two local classes of one name, registered for
    /// different instances, share the name's atom.
    pub id: u32,
    pub name: String,
    pub atom: u16,
    /// Registered without CS_GLOBALCLASS (and not a system class): found only from its own
    /// instance's module. Fixed at registration (Wine: server/class.c create_class `local`).
    pub local: bool,
    pub style: u32,
    pub wndproc: u32,
    pub cls_extra: i32,
    pub wnd_extra: i32,
    pub hinstance: u32,
    pub hicon: u32,
    pub hcursor: u32,
    pub hbr_background: u32,
    pub menu_name: u32,
    pub hicon_sm: u32,
    /// cbClsExtra bytes of class data (GetClassLong/SetClassLong at offsets >= 0), zeroed.
    pub extra: Vec<u8>,
    /// Registered with the W function: its windows' procedure takes Unicode messages.
    pub unicode: bool,
}

pub struct WndInfo {
    /// The window's class: its ClassInfo::id.
    pub class: u32,
    pub wndproc: u32,
    /// IsWindowUnicode: the procedure is a W one (its class's; SetWindowLongA/W(GWL_WNDPROC)
    /// changes it).
    pub unicode: bool,
    pub style: u32,
    pub ex_style: u32,
    /// The parent window (a WS_CHILD window's); 0 for a top-level window, whose parent is the
    /// desktop (Wine: WND.parent, the desktop for top-level windows).
    pub parent: u32,
    /// The owner window (a top-level window's: always a top-level window itself); 0 for none
    /// (Wine: WND.owner).
    pub owner: u32,
    pub id: u32,
    pub hinstance: u32,
    /// GWLP_USERDATA: 8 bytes for a 64-bit program; a 32-bit one has the low half.
    pub userdata: u64,
    pub extra: Vec<u8>,
    pub rect: RECT,
    pub visible: bool,
    /// Hidden only by SetWindowLong(GWL_STYLE) clearing WS_VISIBLE (a fullscreen program's
    /// WS_POPUP restyle), not by ShowWindow or SetWindowPos: it keeps the host window
    /// (take_host_window), as a style change is no hand-over of the screen.
    pub style_hidden: bool,
    /// The thread that created it: its windows go when it ends (Wine: the window's thread,
    /// destroy_thread_windows).
    pub tid: u32,
}

#[derive(Default)]
pub struct Windows {
    /// The windows that have been minimized (iconic.rs).
    pub(crate) iconic: BTreeMap<u32, super::iconic::Iconic>,
    /// The registered classes in lookup order: local classes first, newest first, then global
    /// and system classes (Wine: dlls/win32u/class.c NtUserRegisterClassExWOW's list_add_head
    /// for a local class, list_add_tail otherwise).
    pub classes: Vec<ClassInfo>,
    /// The last ClassInfo::id given out.
    pub last_class_id: u32,
    /// The system classes registered so far (on first use): one that is unregistered stays
    /// gone, as Wine registers them once, at the desktop's creation.
    pub system_classes_made: std::collections::BTreeSet<String>,
    pub windows: BTreeMap<u32, WndInfo>,
    pub next_hwnd: u32,
    /// The focus window SetFocus set (Some(0): none); None until it is first set, when the host
    /// window, which ShowWindow brings up focused, has it.
    pub focus: Option<u32>,
    /// The mouse capture window (SetCapture), 0 for none.
    pub capture: u32,
    /// Sibling z-order keys SetWindowPos set (z_key: lower is higher up); a window without one
    /// keeps its creation place. Handles aren't reused, so a destroyed window's key is inert.
    pub zorder: BTreeMap<u32, i64>,
    /// A class was registered on the single-window path (window.rs's RegisterClass, without
    /// THESEUS_CLASS_WINDOWS), which keeps no name.
    pub legacy_class: bool,
    /// Each window's last active popup (GetLastActivePopup), where one was activated.
    pub last_active: BTreeMap<u32, u32>,
    /// The user atom table's string atoms (user_atom), from 0xc000.
    pub atoms: Vec<String>,
    /// Window properties (SetProp): (hwnd, the name's global atom) -> value.
    pub props: BTreeMap<(u32, u16), u32>,
    /// The upper halves of 64-bit programs' property data above 32 bits.
    props_high: BTreeMap<(u32, u16), u32>,
    /// Each window's update region and paint flags (paint.rs).
    pub updates: super::paint::Updates,
    /// Each window's text (Wine's WND text, UTF-16): set by DefWindowProc's WM_NCCREATE and
    /// WM_SETTEXT, read by its WM_GETTEXT/WM_GETTEXTLENGTH.
    pub texts: BTreeMap<u32, Vec<u16>>,
    /// The window CreateWindowEx is creating and its name, decoded as the call gave it (A or
    /// W): DefWindowProc's WM_NCCREATE takes it, whichever of A/W the procedure is.
    pub creating_title: Option<(u32, Vec<u16>)>,
    /// Each window's client rect, relative to its window rect's top-left corner (recalc_client;
    /// none: the whole window).
    pub client: BTreeMap<u32, RECT>,
    /// The host windows whose canvas was logged as kept at the window's size (not the client
    /// area) under a display mode, once each.
    pub canvas_differs: std::collections::BTreeSet<u32>,
    /// Each window's creating thread (activate.rs window_thread; absent: the main thread).
    pub threads: BTreeMap<u32, u32>,
    /// Each thread's active window (0: none), once one was activated (activate.rs).
    pub active: BTreeMap<u32, u32>,
    /// The foreground thread (Some(0): none, the desktop has it); None until a window is first
    /// activated, when the main thread's active window is the foreground one.
    pub foreground: Option<u32>,
    /// Windows being created that aren't in their parent's z-order yet (cbt_create: during the
    /// HCBT_CREATEWND hooks); children() leaves them out.
    pub unlinked: std::collections::BTreeSet<u32>,
    /// Windows currently executing WM_NCDESTROY (Wine: WIN_DESTROYING).
    pub destroying: std::collections::BTreeSet<u32>,
    /// Leading cbWndExtra bytes reserved by a builtin control once its wndproc runs (Wine:
    /// NtUserSetWindowFNID / get_window_long_ptr).
    pub private_extra: BTreeMap<u32, usize>,
    /// The upper half of each window's GWLP_ID (a LONG_PTR; WndInfo::id is its lower half),
    /// where it isn't 0.
    pub id_high: BTreeMap<u32, u32>,
}

/// Dedicated hidden `"Message"` parent window for `HWND_MESSAGE` message-only windows.
pub const MESSAGE_HWND: u32 = 0x1_000c;

/// Ensure `MESSAGE_HWND` exists in `user32::lock().windows` (hidden, class `"Message"`).
pub(crate) fn ensure_message_parent() -> u32 {
    let mut st = lock();
    st.windows
        .windows
        .entry(MESSAGE_HWND)
        .or_insert_with(|| WndInfo {
            class: 0,
            wndproc: 0,
            unicode: true,
            style: 0,
            ex_style: 0,
            parent: 0,
            owner: 0,
            id: 0,
            hinstance: 0,
            userdata: 0,
            extra: Vec::new(),
            rect: RECT::default(),
            visible: false,
            style_hidden: false,
            tid: 0,
        });
    MESSAGE_HWND
}

/// Reserve `bytes` leading extra bytes of `hwnd` against guest GetWindowLong/SetWindowLong.
pub(crate) fn reserve_private_extra(hwnd: u32, bytes: usize) {
    let mut st = lock();
    let slot = st.windows.private_extra.entry(hwnd).or_insert(0);
    if *slot < bytes {
        *slot = bytes;
    }
}

/// Whether `hwnd` is currently in WM_NCDESTROY (Wine: WIN_DESTROYING).
pub(crate) fn is_destroying(hwnd: u32) -> bool {
    lock().windows.destroying.contains(&hwnd)
}

const WS_CHILD: u32 = 0x4000_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const GWL_WNDPROC: i32 = -4;
const GWL_HINSTANCE: i32 = -6;
const GWL_HWNDPARENT: i32 = -8;
const GWL_ID: i32 = -12;
const GWL_STYLE: i32 = -16;
const GWL_EXSTYLE: i32 = -20;
const GWL_USERDATA: i32 = -21;
const WM_CREATE: u32 = 0x0001;
const WM_DESTROY: u32 = 0x0002;
const WM_MOVE: u32 = 0x0003;
const WM_SIZE: u32 = 0x0005;
const WM_NCCREATE: u32 = 0x0081;
const WM_NCDESTROY: u32 = 0x0082;

/// A class name argument: an atom (below 0x10000) or a string.
fn class_key(ctx: &Context, p: u32, wide: bool) -> Result<u16, String> {
    if p < 0x1_0000 {
        Ok(p as u16)
    } else {
        // (Unreadable: an empty name, which no class has; issue 1022.)
        Err(name_text(ctx, p, wide).to_ascii_lowercase())
    }
}

/// The string at a guest name pointer (UTF-16 if `wide`, else ANSI), or empty when it isn't
/// readable guest memory (issue 1022: Memory::read_str/read_wstr panicked).
fn name_text(ctx: &Context, p: u32, wide: bool) -> String {
    if wide {
        super::guestmem::str_w(&ctx.memory, p)
    } else {
        super::guestmem::str_a(&ctx.memory, p)
    }
    .unwrap_or_default()
}

/// Windows' predefined control classes, which Unreal subclasses: registered on first use,
/// handled by DefWindowProc.
const SYSTEM_CLASSES: &[&str] = &[
    "button",
    "combobox",
    "combolbox",
    "edit",
    "listbox",
    "mdiclient",
    "scrollbar",
    "static",
    "#32770",
    "richedit",
    "richedit20a",
    "richedit20w",
    "msctls_progress32",
    "msctls_trackbar32",
    "systreeview32",
    "syslistview32",
    "systabcontrol32",
    "tooltips_class32",
];

/// Builtin classes user32 doesn't model yet, registered as DefWindowProc stand-ins (issue 1549):
/// user32's own (Wine: dlls/win32u/class.c builtin_classes) and comctl32's other controls. Their
/// controls' messages do nothing, so registering one is logged (faked!).
const STAND_IN_CLASSES: &[&str] = &[
    "message",
    "ime",
    "msctls_statusbar32",
    "toolbarwindow32",
    "msctls_updown32",
    "sysheader32",
    "rebarwindow32",
    "msctls_hotkey32",
    "sysanimate32",
    "sysdatetimepick32",
    "sysmonthcal32",
    "sysipaddress32",
    "comboboxex32",
    "syspager",
    "nativefontctl",
];

fn ensure_system_class(ctx: &mut Context, key: &Result<u16, String>) {
    let Err(name) = key else { return };
    let stand_in = STAND_IN_CLASSES.contains(&name.as_str());
    if !(stand_in || SYSTEM_CLASSES.contains(&name.as_str()))
        || lock().windows.system_classes_made.contains(name)
    {
        return;
    }
    // DefWindowProc, as the program has it: W, else A (a program importing only one has only
    // that one; Prey's engine imports DefWindowProcA); 0 (call_wndproc's DefWindowProc) with
    // neither.
    let wndproc = ctx
        .try_proc_addr(super::DefWindowProcW_stdcall)
        .or_else(|| ctx.try_proc_addr(super::DefWindowProcA_stdcall))
        .unwrap_or(0);
    // The dialog class: DefDlgProcA (the program's import, else its reserved address) and
    // DLGWINDOWEXTRA bytes (Wine: dlls/win32u/class.c builtin_classes, the "#32770" entry:
    // DefDlgProcA/W, DLGWINDOWEXTRA). (One procedure per class here: the A one; a W dialog
    // gets DefDlgProcW from create_dialog.)
    let dialog = name == "#32770";
    // Builtin class cbWndExtra sizes (Wine: dlls/win32u/class.c builtin_classes, 32-bit guest).
    let (wndproc, wnd_extra) = if dialog {
        (super::dialog::def_dlg_proc_addr(ctx, false), DLGWINDOWEXTRA)
    } else {
        let extra = match name.as_str() {
            "edit" => 6,
            "static" | "button" | "scrollbar" | "listbox" | "combolbox" | "combobox" | "#32768" => {
                4
            }
            "mdiclient" | "ime" => 8,
            _ => 0,
        };
        (super::controls::class_proc(name).unwrap_or(wndproc), extra)
    };
    let Some(atom) = user_atom(name) else { return };
    // (A system class's module is user32's: Wine's builtin classes are registered for it.)
    let hinstance = user32_module().unwrap_or(0);
    let unicode = !dialog && ctx.try_proc_addr(super::DefWindowProcW_stdcall).is_some();
    // H87: check `system_classes_made` and insert the `ClassInfo` atomically under one `user32`
    // lock so a concurrent thread can never observe the class marked made before it exists in
    // `ws.classes`.
    let inserted = {
        let mut st = lock();
        let ws = &mut st.windows;
        if !ws.system_classes_made.insert(name.clone()) {
            false
        } else {
            let id = next_class_id(ws);
            ws.classes.push(ClassInfo {
                id,
                name: name.clone(),
                atom,
                local: false,
                style: 0,
                wndproc,
                cls_extra: 0,
                wnd_extra,
                hinstance,
                hicon: 0,
                hcursor: 0,
                hbr_background: 0,
                menu_name: 0,
                hicon_sm: 0,
                extra: Vec::new(),
                unicode,
            });
            true
        }
    };
    if inserted && stand_in {
        crate::faked::faked!(
            "user32",
            "a builtin class user32 doesn't model (Message, IME, comctl32's statusbar, toolbar, updown, ...): a DefWindowProc stand-in, the control's messages do nothing"
        );
        log::warn!("CreateWindowEx: class {name:?} is a DefWindowProc stand-in");
    }
}

/// DLGWINDOWEXTRA: a dialog's extra window bytes (DWLP_MSGRESULT, DWLP_DLGPROC, DWLP_USER...).
const DLGWINDOWEXTRA: i32 = 30;

fn next_class_id(ws: &mut Windows) -> u32 {
    ws.last_class_id = ws.last_class_id.wrapping_add(1);
    ws.last_class_id
}

/// user32's module handle, if the loader knows it.
fn user32_module() -> Option<u32> {
    crate::kernel32::image_base()?;
    crate::kernel32::lock().dlls.module_handle("user32.dll")
}

/// The id of the class `key` for module `instance` (None: any), registering a system class on
/// first use. Wine: dlls/win32u/class.c find_class (server/class.c find_class): the first class
/// of the name, in list order (local classes first), that is global, or local to the instance:
/// the same handle or, for a Win32 class instance (above 0xffff), the same 64 KB. (Builtin
/// DLLs' synthetic handles share one 64 KB here, so for them only the same handle counts:
/// otherwise kernel32's local class would be found for user32, unlike Windows.)
fn find_class(ctx: &mut Context, key: &Result<u16, String>, instance: Option<u32>) -> Option<u32> {
    ensure_system_class(ctx, key);
    find_class_registered(key, instance)
}

fn find_class_registered_in(
    w: &Windows,
    key: &Result<u16, String>,
    instance: Option<u32>,
) -> Option<u32> {
    w.classes
        .iter()
        .find(|c| {
            let named = match key {
                Ok(atom) => c.atom == *atom,
                Err(name) => c.name == *name,
            };
            named
                && instance.is_none_or(|i| {
                    !c.local
                        || c.hinstance == i
                        || (c.hinstance >> 16 != 0
                            && !crate::kernel32::is_builtin_module_handle(c.hinstance)
                            && c.hinstance & !0xffff == i & !0xffff)
                })
        })
        .map(|c| c.id)
}

fn find_class_registered(key: &Result<u16, String>, instance: Option<u32>) -> Option<u32> {
    find_class_registered_in(&lock().windows, key, instance)
}

/// The class with id `id`.
fn class_by_id(ws: &Windows, id: u32) -> Option<&ClassInfo> {
    ws.classes.iter().find(|c| c.id == id)
}

thread_local! {
    /// The A/W kind of the message being sent or dispatched (send_kind), for call_wndproc.
    static MSG_KIND: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// The kind of the message being sent, taken (an inter-thread send carries it to the
/// receiving thread, sent.rs).
pub(crate) fn take_msg_kind() -> Option<bool> {
    MSG_KIND.with(|k| k.take())
}

/// Run `f` (a send or dispatch to a window procedure) as a message of kind `wide`: the API the
/// program called, SendMessageA/W, SendMessageTimeoutW or DispatchMessageA/W. call_wndproc
/// takes the kind; whatever wasn't taken is cleared afterwards (an outer value is always stale
/// by then: its call_wndproc has run).
pub(crate) fn send_kind<R>(wide: bool, f: impl FnOnce() -> R) -> R {
    MSG_KIND.with(|k| k.set(Some(wide)));
    let r = f();
    MSG_KIND.with(|k| k.set(None));
    r
}

/// The last window-procedure calls (window, message, wParam, lParam), for the exit report
/// (crash::report_exit, deusex-web issue 1858): what the program was handling when it quit.
/// At most RECENT_MESSAGES, oldest first. The calling thread's (no lock on every message): the
/// exiting thread's ring is the report's, and PostQuitMessage snapshots its caller's.
const RECENT_MESSAGES: usize = 8;
thread_local! {
    static RECENT: std::cell::RefCell<std::collections::VecDeque<[u32; 4]>> =
        const { std::cell::RefCell::new(std::collections::VecDeque::new()) };
}

fn note_message(hwnd: u32, msg: u32, w: u32, l: u32) {
    RECENT.with(|r| {
        let Ok(mut r) = r.try_borrow_mut() else {
            return;
        };
        if r.len() >= RECENT_MESSAGES {
            r.pop_front();
        }
        r.push_back([hwnd, msg, w, l]);
    });
}

/// This thread's last window-procedure calls, oldest first, as a JSON array of
/// "hwnd msg wParam lParam" strings (hex).
pub(crate) fn recent_messages_json() -> String {
    let items: Vec<String> = RECENT.with(|r| {
        r.try_borrow()
            .map(|r| {
                r.iter()
                    .map(|[h, m, w, l]| format!("\"{h:#x} {m:#x} {w:#x} {l:#x}\""))
                    .collect()
            })
            .unwrap_or_default()
    });
    format!("[{}]", items.join(","))
}

/// A subclassing builtin (ddraw's focus-window procedure) passes the message on to the
/// program's procedure: the same message, recorded once already by the call that reached the
/// builtin (call_wndproc), so not again.
pub(crate) fn call_subclassed_wndproc(
    ctx: &mut Context,
    wndproc: u32,
    hwnd: u32,
    msg: u32,
    w: u32,
    l: u32,
) -> u32 {
    call_wndproc_unrecorded(ctx, wndproc, hwnd, msg, w.into(), l.into()) as u32
}

/// Call a window procedure (guest code or a builtin such as DefWindowProc), returning its
/// result. 0 is DefWindowProc: a system class registered for a program that imports neither
/// DefWindowProcA nor W has no guest address for it.
pub fn call_wndproc(ctx: &mut Context, wndproc: u32, hwnd: u32, msg: u32, w: u32, l: u32) -> u32 {
    call_wndproc_wide(ctx, wndproc, hwnd, msg, w.into(), l.into()) as u32
}

/// call_wndproc with a 64-bit program's whole values and result.
pub(crate) fn call_wndproc_wide(
    ctx: &mut Context,
    wndproc: u32,
    hwnd: u32,
    msg: u32,
    w: u64,
    l: u64,
) -> u64 {
    if wndproc != 0 {
        // (The exit report keeps the low halves.)
        note_message(hwnd, msg, w as u32, l as u32);
    }
    call_wndproc_unrecorded(ctx, wndproc, hwnd, msg, w, l)
}

/// The edit, list box and combo box procedures (hidden code) read a CREATESTRUCT in the 32-bit
/// layout: for a 64-bit program's WM_NCCREATE and WM_CREATE they get a copy in that layout,
/// below esp, which is left under it. Otherwise `l`.
fn createstruct_for_control(ctx: &mut Context, wndproc: u32, msg: u32, l: u32) -> u32 {
    use super::controls::{COMBO_PROC, EDIT_PROC, LISTBOX_PROC};
    if !ctx.cpu.long_mode()
        || !matches!(msg, WM_NCCREATE | WM_CREATE)
        || !matches!(wndproc, LISTBOX_PROC | EDIT_PROC | COMBO_PROC)
    {
        return l;
    }
    let Some(cs) = super::layout::read_createstruct(ctx, l) else {
        return l;
    };
    let at = ctx.cpu.regs.esp.wrapping_sub(0x30) & !0xf;
    ctx.memory.write::<[u32; 12]>(at, cs.map(|v| v as u32));
    ctx.cpu.regs.esp = at;
    at
}

fn call_wndproc_unrecorded(
    ctx: &mut Context,
    wndproc: u32,
    hwnd: u32,
    msg: u32,
    w: u64,
    l: u64,
) -> u64 {
    // (The kind of the message that brought us here, if SendMessageA/W or DispatchMessageA/W
    // said: taken, so a send this procedure makes doesn't inherit it.)
    let kind = MSG_KIND.with(|k| k.take());
    // (The builtin controls' procedures, some of them hidden code, take and return 32 bits.)
    let saved_esp = ctx.cpu.regs.esp;
    let narrow_l = createstruct_for_control(ctx, wndproc, msg, l as u32);
    let outer = (narrow_l != l as u32).then(|| super::layout::set_narrow_createstruct(narrow_l));
    let control = super::controls::dispatch(ctx, wndproc, hwnd, msg, w as u32, narrow_l, kind);
    if let Some(outer) = outer {
        super::layout::set_narrow_createstruct(outer);
    }
    ctx.cpu.regs.esp = saved_esp;
    if let Some(r) = control {
        // LB_ADDSTRING, LB_INSERTSTRING, LB_SETITEMDATA and the CB_ ones, whose lParam may be
        // the item's data.
        if l > u64::from(u32::MAX) && matches!(msg, 0x180 | 0x181 | 0x19a | 0x143 | 0x14a | 0x151) {
            crate::faked::faked!(
                "user32",
                "list and combo box item data is the low 32 bits of a 64-bit program's value"
            );
        }
        return super::wide::builtin_result(r);
    }
    if wndproc == 0 {
        // (DefWindowProc of the message's kind; W from inside winapi, as before.)
        let wide = kind != Some(false);
        return super::wide::def_window_proc(ctx, HWND::from_raw(hwnd), msg.try_into(), w, l, wide);
    }
    // The builtin DefDlgProc at any address (reserved, or the program's import) as a
    // window's procedure: run as the message's kind, A or W (Wine: init_window_call_params /
    // get_winproc_params: a builtin winproc has both procedures and the message's kind picks
    // one). A message from inside winapi (no SendMessageA/W or DispatchMessageA/W) is the
    // window's kind.
    if super::dialog::builtin_dlg_proc(ctx, wndproc).is_some() {
        let wide = kind
            .unwrap_or_else(|| with_window(HWND::from_raw(hwnd), |w| w.unicode).unwrap_or(false));
        return super::message::in_window_proc(|| {
            super::dialog::def_dlg_proc_wide(ctx, hwnd, msg, w, l, wide)
        });
    }
    // The builtin DefWindowProcA/W at the program's import address as a window's procedure (a
    // predefined class's, ensure_system_class): likewise run as the message's kind, else as
    // the procedure's own (Wine: dlls/user32/winproc.c client_procs registers DefWindowProcA/W
    // as a builtin pair, and a message reaches the procedure of its kind instead of being
    // passed raw: SendMessageA's ANSI text to DefWindowProcW was read as UTF-16, and its
    // WM_GETTEXT wrote UTF-16 past an ANSI buffer: issue 1422, Wine's edit.c test).
    let def_w = ctx.try_proc_addr(super::DefWindowProcW_stdcall) == Some(wndproc);
    if def_w || ctx.try_proc_addr(super::DefWindowProcA_stdcall) == Some(wndproc) {
        let h = HWND::from_raw(hwnd);
        return super::message::in_window_proc(|| {
            let wide = kind.unwrap_or(def_w);
            super::wide::def_window_proc(ctx, h, msg.try_into(), w, l, wide)
        });
    }
    // (A procedure address that isn't code, set by the program: Windows faults calling it;
    // here 0, logged, not a host panic.)
    let Some(f) = ctx.try_indirect32(wndproc) else {
        crate::guest::bad_pointer("window procedure", wndproc);
        return 0;
    };
    let f: Cont = f;
    // A character message of the other kind than the window's procedure is mapped to the
    // procedure's: a W message (SendMessageW, DispatchMessageW) to an ANSI procedure through the
    // ANSI code page, an A one to a Unicode procedure from it (Wine: dlls/user32/winproc.c
    // WINPROC_CallProcWtoA: map_wparam_char_WtoA, not GetMessageA's map_wparam_WtoA; and
    // WINPROC_CallProcAtoW: map_wparam_AtoW; issue 1634). Only for the window's own procedure:
    // a CallWindowProc of another isn't marked.
    let proc_unicode = with_window(HWND::from_raw(hwnd), |x| {
        (x.wndproc == wndproc).then_some(x.unicode)
    })
    .flatten();
    let w = match (kind, proc_unicode) {
        (Some(true), Some(false)) => {
            super::message::char_wide(msg, w, super::message::char_wparam_w_to_a_proc)
        }
        (Some(false), Some(true)) => {
            super::message::char_wide(msg, w, super::message::char_wparam_a_to_w)
        }
        _ => w,
    };
    super::message::in_window_proc(|| super::wide::call_window(ctx, f, hwnd, msg, w, l))
}

/// SendMessage: run the window's procedure on this message now (this thread's window), or
/// have its thread run it and wait for the result (sent.rs, issue 2213). 0 when it failed.
pub fn send_message(ctx: &mut Context, hwnd: u32, msg: u32, w: u32, l: u32) -> u32 {
    send_message_wide(ctx, hwnd, msg, w.into(), l.into()) as u32
}

/// send_message with a 64-bit program's whole values and result.
pub(crate) fn send_message_wide(ctx: &mut Context, hwnd: u32, msg: u32, w: u64, l: u64) -> u64 {
    send_message_timeout_wide(ctx, hwnd, msg, w, l, 0, None).unwrap_or(0)
}

/// SendMessageTimeout: `send_message` with SMTO_* `flags` and a timeout (ms, None: none) for a
/// window of another thread. None when the send failed (the window's thread ended, the send
/// timed out or the thread is hung: sent.rs set the last error). Wine: dlls/win32u/message.c
/// process_message (dest_tid the caller's: call_window_proc; else send_inter_thread_message).
pub(crate) fn send_message_timeout(
    ctx: &mut Context,
    hwnd: u32,
    msg: u32,
    w: u32,
    l: u32,
    flags: u32,
    timeout: Option<u32>,
) -> Option<u32> {
    let (w, l) = (w.into(), l.into());
    send_message_timeout_wide(ctx, hwnd, msg, w, l, flags, timeout).map(|r| r as u32)
}

/// send_message_timeout with a 64-bit program's whole values and result.
pub(crate) fn send_message_timeout_wide(
    ctx: &mut Context,
    hwnd: u32,
    msg: u32,
    w: u64,
    l: u64,
    flags: u32,
    timeout: Option<u32>,
) -> Option<u64> {
    crate::trace::note_message(msg, w as u32);
    let target = lock()
        .windows
        .windows
        .get(&hwnd)
        .map(|w| (w.wndproc, w.tid));
    match target {
        Some((p, tid)) => match super::sent::route(ctx, tid) {
            super::sent::Route::Direct => Some(call_wndproc_wide(ctx, p, hwnd, msg, w, l)),
            super::sent::Route::Queue => {
                let wide = take_msg_kind();
                super::sent::send(ctx, tid, hwnd, msg, w, l, wide, flags, timeout)
            }
            super::sent::Route::Gone => None,
        },
        _ => {
            // Another process's window (issue 1463): run there, its result (the messages
            // other processes and this one's other threads send to this one run meanwhile).
            let mut run = || super::message::run_sends_while_waiting(ctx, flags);
            let (w, l) = super::message::foreign_values(w, l);
            if let Some(r) = crate::kernel32::xproc::send_foreign(hwnd, msg, w, l, &mut run) {
                return Some(super::wide::builtin_result(r));
            }
            log::warn!("SendMessage({hwnd:#x}, {msg:#x}): no such window");
            Some(0)
        }
    }
}

/// THESEUS_CLASS_WINDOWS=1: RegisterClassA/W register their class here too (as RegisterClassEx
/// does), so CreateWindowEx makes a full window: the window procedure gets WM_NCCREATE and
/// WM_CREATE with the CREATESTRUCT. The Dark Engine ignores CreateWindowEx's result and takes
/// its window handle from WM_CREATE. Off by default: the programs that register with
/// RegisterClass (Red Alert, StarCraft...) were brought up on window.rs's single host window.
pub fn class_windows() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    // (THESEUS_WNDCLASS=ex: the same, as id Tech 4's (Prey's) scripts first named it.)
    *ON.get_or_init(|| {
        host::env_var("THESEUS_CLASS_WINDOWS").as_deref() == Some("1")
            || host::env_var("THESEUS_WNDCLASS").as_deref() == Some("ex")
    })
}

/// RegisterClassA/W's WNDCLASS (10 dwords at `p`) as a WNDCLASSEX (register_class_ex).
/// The class's menu name kept as RegisterClass found it: an ordinal as is, a string copied (in
/// the class's character set) to memory of its own, so a program freeing or reusing its buffer
/// doesn't change it. Wine: dlls/user32/class.c CLASS_SetMenuNameA/W (a heap copy). An
/// unreadable name is kept as no menu.
fn copy_menu_name(ctx: &mut Context, name: u32, wide: bool) -> u32 {
    if name < 0x1_0000 {
        return name;
    }
    let Some(text) = super::guest_text(ctx, name, !wide) else {
        return 0;
    };
    let mut bytes: Vec<u8> = if wide {
        text.iter().flat_map(|c| c.to_le_bytes()).collect()
    } else {
        text.iter()
            .map(|&c| crate::kernel32::unicode_to_cp1252(c).unwrap_or(b'?'))
            .collect()
    };
    bytes.extend_from_slice(if wide { &[0, 0] } else { &[0] });
    let Ok(len) = u32::try_from(bytes.len()) else {
        return 0;
    };
    // (A full heap: no menu name, as an unreadable one.)
    let Some(copy) = crate::kernel32::lock()
        .process_heap
        .try_alloc(&mut ctx.memory, len)
    else {
        return 0;
    };
    if !crate::guest::write_bytes(&mut ctx.memory, copy, &bytes) {
        return 0;
    }
    copy
}

pub fn register_class(ctx: &mut Context, p: u32, wide: bool) -> u16 {
    if ctx.cpu.long_mode() {
        let Some(f) = super::layout::read_wndclass64(ctx, p, false) else {
            crate::kernel32::set_last_error(87); // ERROR_INVALID_PARAMETER
            return 0;
        };
        return register_fields(ctx, &f, wide);
    }
    let fields: [u32; 10] = ctx.memory.read(p);
    let ex = crate::kernel32::lock()
        .process_heap
        .alloc(&mut ctx.memory, 48);
    ctx.memory.write::<u32>(ex, 48);
    ctx.memory.write::<[u32; 10]>(ex + 4, fields);
    ctx.memory.write::<u32>(ex + 44, 0);
    let atom = register_class_ex(ctx, ex, wide);
    crate::kernel32::lock()
        .process_heap
        .free(&mut ctx.memory, ex);
    atom
}

/// cbClsExtra's bytes, at most 4 KB here (Wine takes any size; a larger one is faked).
fn class_extra_len(n: u32) -> usize {
    if n > 0x1000 {
        crate::faked::faked!(
            "user32",
            "RegisterClassEx: cbClsExtra above 4 KB is cut to 4 KB"
        );
    }
    n.min(0x1000) as usize
}

/// cbWndExtra's bytes for a new window, at most 4 KB as cbClsExtra's (issue 1027: a huge
/// cbWndExtra, from RegisterClass or SetClassLong(GCL_CBWNDEXTRA), asked for a Vec that size
/// at each CreateWindowEx; Wine allocates any size, so a larger one is faked).
fn window_extra_len(n: i32) -> usize {
    if n > 0x1000 {
        crate::faked::faked!(
            "user32",
            "CreateWindowEx: cbWndExtra above 4 KB is cut to 4 KB"
        );
    }
    n.clamp(0, 0x1000) as usize
}

fn register_class_ex(ctx: &mut Context, p: u32, wide: bool) -> u16 {
    // WNDCLASSEX: cbSize style lpfnWndProc cbClsExtra cbWndExtra hInstance hIcon hCursor
    // hbrBackground lpszMenuName lpszClassName hIconSm
    let f: [u32; 12] = if ctx.cpu.long_mode() {
        let Some(f) = super::layout::read_wndclass64(ctx, p, true) else {
            crate::kernel32::set_last_error(87); // ERROR_INVALID_PARAMETER
            return 0;
        };
        f
    } else {
        ctx.memory.read(p)
    };
    register_fields(ctx, &f, wide)
}

/// RegisterClassEx's work, with the WNDCLASSEX as a 32-bit program's fields.
fn register_fields(ctx: &mut Context, f: &[u32; 12], wide: bool) -> u16 {
    let r = |o: u32| f.get((o >> 2) as usize).copied().unwrap_or(0);
    let name_ptr = r(40);
    let name = match class_key(ctx, name_ptr, wide) {
        Err(name) => name,
        Ok(atom) => format!("#{atom}"),
    };
    // (The atom keeps the name as registered, for GetClassName; `name` is the lookup key.)
    let spelled = if name_ptr < 0x1_0000 {
        name.clone()
    } else {
        name_text(ctx, name_ptr, wide)
    };
    // Wine: dlls/win32u/class.c NtUserRegisterClassExWOW: a WNDCLASSEX of another size or a
    // negative cbClsExtra/cbWndExtra is ERROR_INVALID_PARAMETER.
    // No class may be registered for user32 itself.
    let user32 = user32_module();
    if r(0) != 48 || (r(12) as i32) < 0 || (r(16) as i32) < 0 || user32 == Some(r(20)) {
        crate::kernel32::set_last_error(87); // ERROR_INVALID_PARAMETER
        return 0;
    }
    // A null instance is the main module's (Wine: NtUserRegisterClassExWOW, the PEB's
    // ImageBaseAddress). The name is taken when the class found for the instance is as local as
    // the new one (server/class.c create_class): a local class may shadow a global or system
    // class, and another module's local class of the name is no conflict.
    let instance = match r(20) {
        0 => crate::kernel32::image_base().unwrap_or(0),
        i => i,
    };
    const CS_GLOBALCLASS: u32 = 0x4000;
    let local = r(4) & CS_GLOBALCLASS == 0;
    let lookup_key = Err(name.clone());
    ensure_system_class(ctx, &lookup_key);
    {
        let st = lock();
        if let Some(id) = find_class_registered_in(&st.windows, &lookup_key, Some(instance)) {
            if class_by_id(&st.windows, id).is_some_and(|c| c.local == local) {
                crate::kernel32::set_last_error(1410); // ERROR_CLASS_ALREADY_EXISTS
                return 0;
            }
        }
    }
    // The class's atom: its name's in the user atom table (Wine: dlls/win32u/class.c
    // NtUserRegisterClassExWOW, server/class.c create_class: add_global_atom).
    let Some(atom) = user_atom(&spelled) else {
        return 0;
    };
    let menu_name = copy_menu_name(ctx, r(36), wide);
    // Builtin control procs (e.g. superclassed Static/Button via GetClassInfo -> RegisterClass)
    // aren't guest code addresses, so resolve fallibly.
    let wndproc = ctx.try_indirect32(r(8));
    // H87: re-check for a conflicting class and insert atomically under one `user32` lock so two
    // concurrent `RegisterClassEx` calls for the same name cannot both succeed.
    let mut st = lock();
    if let Some(id) = find_class_registered_in(&st.windows, &lookup_key, Some(instance)) {
        if class_by_id(&st.windows, id).is_some_and(|c| c.local == local) {
            drop(st);
            if menu_name >= 0x1_0000 {
                crate::kernel32::lock()
                    .process_heap
                    .free(&mut ctx.memory, menu_name);
            }
            crate::kernel32::set_last_error(1410); // ERROR_CLASS_ALREADY_EXISTS
            return 0;
        }
    }
    let class = ClassInfo {
        id: next_class_id(&mut st.windows),
        name,
        atom,
        local,
        style: r(4),
        wndproc: r(8),
        cls_extra: r(12) as i32,
        wnd_extra: r(16) as i32,
        hinstance: instance,
        hicon: r(24),
        hcursor: r(28),
        hbr_background: r(32),
        menu_name,
        hicon_sm: r(44),
        // (Wine only warns past 40 bytes, dlls/win32u/class.c; bounded here all the same.)
        extra: vec![0; class_extra_len(r(12))],
        unicode: wide,
    };
    log::info!("RegisterClassEx({:?}) = {atom:#x}", class.name);
    // window.rs keeps one class for painting (its background); that is never needed for
    // these windows' content, so keep it to the procedure.
    if class.local {
        st.windows.classes.insert(0, class);
    } else {
        st.windows.classes.push(class);
    }
    if let Some(wndproc) = wndproc {
        st.wndclass = Some(WndClass {
            wndproc,
            background: None,
        });
    }
    atom
}

// Wine: dlls/user32/class.c RegisterClassExW
#[win32_derive::dllexport(nolock)]
pub fn RegisterClassExW(ctx: &mut Context, lpwcx: u32) -> u16 {
    register_class_ex(ctx, lpwcx, true)
}

// Wine: dlls/user32/class.c RegisterClassExA
#[win32_derive::dllexport(nolock)]
pub fn RegisterClassExA(ctx: &mut Context, lpwcx: u32) -> u16 {
    register_class_ex(ctx, lpwcx, false)
}

/// A class's WNDCLASSEX fields (cbSize .. hIconSm, lpszClassName as `name`) and its atom;
/// None, with ERROR_CLASS_DOES_NOT_EXIST, for a class that doesn't exist. The system classes
/// are found too (registered on first use). Wine: dlls/user32/class.c GetClassInfoExA/W
/// (NtUserGetClassInfoEx): the class for `instance`, a null one standing for user32 (so only a
/// global or system class is found); hInstance is the instance asked for (0 for user32's), not
/// the class's.
fn class_info(ctx: &mut Context, instance: u32, name: u32, wide: bool) -> Option<(u16, [u32; 12])> {
    let key = class_key(ctx, name, wide);
    let user32 = user32_module().unwrap_or(0);
    let instance = if instance == 0 { user32 } else { instance };
    let id = find_class(ctx, &key, Some(instance));
    let info = {
        let st = lock();
        id.and_then(|id| class_by_id(&st.windows, id)).map(|c| {
            (
                c.atom,
                c.style,
                c.wndproc,
                c.cls_extra as u32,
                c.wnd_extra as u32,
                c.hicon,
                c.hcursor,
                c.hbr_background,
                c.menu_name,
                c.hicon_sm,
            )
        })
    };
    let Some((
        atom,
        style,
        c_wndproc,
        cls_extra,
        wnd_extra,
        hicon,
        hcursor,
        hbr_background,
        menu_name,
        hicon_sm,
    )) = info
    else {
        crate::kernel32::set_last_error(1411); // ERROR_CLASS_DOES_NOT_EXIST
        return None;
    };
    // (A builtin DefDlgProc as the caller's kind: Wine's get_winproc(proc, ansi).)
    let wndproc = wndproc_out(ctx, true, c_wndproc, wide);
    Some((
        atom,
        [
            48,
            style,
            wndproc,
            cls_extra,
            wnd_extra,
            if instance == user32 { 0 } else { instance },
            hicon,
            hcursor,
            hbr_background,
            menu_name,
            name,
            hicon_sm,
        ],
    ))
}

/// Wine: dlls/user32/class.c GetClassInfoExA/W: a NULL WNDCLASSEX is FALSE with ERROR_NOACCESS,
/// before the class is looked for.
fn get_class_info_ex(ctx: &mut Context, instance: u32, name: u32, out: u32, wide: bool) -> u32 {
    if out == 0 {
        crate::kernel32::set_last_error(998); // ERROR_NOACCESS
        return 0;
    }
    let Some((atom, vals)) = class_info(ctx, instance, name, wide) else {
        return 0;
    };
    // Every field but cbSize, which stays as the caller set it (Wine's NtUserGetClassInfoEx
    // doesn't write it; class.c 461, 1162-1178).
    if ctx.cpu.long_mode() {
        if !super::layout::write_wndclass64(ctx, out, &vals, true) {
            crate::guest::bad_pointer("GetClassInfoEx", out);
            return 0;
        }
        return atom as u32;
    }
    for (i, v) in vals.iter().enumerate().skip(1) {
        ctx.memory
            .write::<u32>(out.wrapping_add((i as u32).wrapping_mul(4)), *v);
    }
    atom as u32
}

/// Wine: dlls/user32/class.c GetClassInfoA/W: GetClassInfoEx into a WNDCLASSEX of its own, then
/// its fields as a WNDCLASS (style .. lpszClassName), the class's atom as the result. The class
/// is looked for first (none: ERROR_CLASS_DOES_NOT_EXIST); a NULL WNDCLASS for a class that
/// exists is written through, a fault (guest::bad_pointer).
fn get_class_info(ctx: &mut Context, instance: u32, name: u32, out: u32, wide: bool) -> u32 {
    let Some((atom, vals)) = class_info(ctx, instance, name, wide) else {
        return 0;
    };
    if out < 0x1000 {
        crate::guest::bad_pointer("GetClassInfo", out);
        return 0;
    }
    if ctx.cpu.long_mode() {
        if !super::layout::write_wndclass64(ctx, out, &vals, false) {
            crate::guest::bad_pointer("GetClassInfo", out);
            return 0;
        }
        return atom as u32;
    }
    for (i, v) in vals.iter().skip(1).take(10).enumerate() {
        ctx.memory
            .write::<u32>(out.wrapping_add((i as u32).wrapping_mul(4)), *v);
    }
    atom as u32
}

// Wine: dlls/user32/class.c GetClassInfoA
#[win32_derive::dllexport(nolock)]
pub fn GetClassInfoA(ctx: &mut Context, hInstance: u32, lpClassName: u32, lpWndClass: u32) -> u32 {
    get_class_info(ctx, hInstance, lpClassName, lpWndClass, false)
}

// Wine: dlls/user32/class.c GetClassInfoW
#[win32_derive::dllexport(nolock)]
pub fn GetClassInfoW(ctx: &mut Context, hInstance: u32, lpClassName: u32, lpWndClass: u32) -> u32 {
    get_class_info(ctx, hInstance, lpClassName, lpWndClass, true)
}

// Wine: dlls/user32/class.c GetClassInfoExW (NtUserGetClassInfoEx)
#[win32_derive::dllexport(nolock)]
pub fn GetClassInfoExW(ctx: &mut Context, hInstance: u32, lpszClass: u32, lpwcx: u32) -> u32 {
    get_class_info_ex(ctx, hInstance, lpszClass, lpwcx, true)
}

// Wine: dlls/user32/class.c GetClassInfoExA (NtUserGetClassInfoEx)
#[win32_derive::dllexport(nolock)]
pub fn GetClassInfoExA(ctx: &mut Context, hInstance: u32, lpszClass: u32, lpwcx: u32) -> u32 {
    get_class_info_ex(ctx, hInstance, lpszClass, lpwcx, false)
}

const HWND_MESSAGE: u32 = 0xffff_fffd;
const ERROR_TLW_WITH_WSCHILD: u32 = 1406;
const ERROR_CANNOT_FIND_WND_CLASS: u32 = 1407;

/// The top-level window a would-be owner stands for: itself, or for a child window its first
/// ancestor that isn't a child (Wine: server/window.c create_window "owner must be a top-level
/// window"); the desktop owns nothing (0).
fn top_level_owner(owner: u32) -> u32 {
    if owner == super::DESKTOP_HWND {
        return 0;
    }
    let mut h = owner;
    for _ in 0..64 {
        match with_window(HWND::from_raw(h), |w| (w.style, w.parent)) {
            // (server/window.c is_child: WS_CHILD without WS_POPUP)
            Some((style, parent)) if style & (WS_CHILD | WS_POPUP) == WS_CHILD && parent != 0 => {
                h = parent
            }
            _ => break,
        }
    }
    h
}

/// CreateWindowEx's hWndParent as the new window's (parent, owner). Wine: dlls/win32u/window.c
/// NtUserCreateWindowEx and server/window.c create_window: a WS_CHILD window's hWndParent is
/// its parent (WS_CHILD without WS_POPUP), and it has none it fails with
/// ERROR_TLW_WITH_WSCHILD; any other window is
/// top-level and hWndParent is its owner, made top-level. A handle that names no window fails
/// with ERROR_INVALID_WINDOW_HANDLE (the legacy host window is one). None: creation fails.
fn parent_and_owner(hwnd_parent: u32, style: u32) -> Option<(u32, u32)> {
    if hwnd_parent == 0 {
        // Wine: window.c:5984 "WS_CHILD needs a parent, but WS_POPUP doesn't"
        if style & (WS_CHILD | WS_POPUP) == WS_CHILD {
            crate::kernel32::set_last_error(ERROR_TLW_WITH_WSCHILD);
            return None;
        }
        return Some((0, 0));
    }
    if hwnd_parent == HWND_MESSAGE {
        return Some((ensure_message_parent(), 0));
    }
    if hwnd_parent != super::DESKTOP_HWND && (!is_window(hwnd_parent) || is_destroying(hwnd_parent))
    {
        crate::kernel32::set_last_error(ERROR_INVALID_WINDOW_HANDLE);
        return None;
    }
    // Wine: window.c:5970: a window that isn't WS_CHILD alone (WS_CHILD|WS_POPUP included) is
    // top-level, owned by hWndParent.
    if style & (WS_CHILD | WS_POPUP) == WS_CHILD {
        let parent = if hwnd_parent == super::DESKTOP_HWND {
            0
        } else {
            hwnd_parent
        };
        return Some((parent, 0));
    }
    Some((0, top_level_owner(hwnd_parent)))
}

/// The WH_CBT hooks' HCBT_CREATEWND for a window just made: wParam the window, lParam a
/// CBT_CREATEWND {lpcs, hwndInsertAfter = HWND_TOP} (on the guest stack) whose CREATESTRUCT
/// holds `cs` (CREATESTRUCT order), both in the program's layout. The CREATESTRUCT as the hooks
/// left it, which creation goes on from; None: a hook refused it. Wine: dlls/win32u/window.c NtUserCreateWindowEx (before
/// WM_NCCREATE; a nonzero result frees the window and returns 0, with no last error set).
fn cbt_create(
    ctx: &mut Context,
    hwnd: u32,
    wide: bool,
    cs: super::layout::CreateStruct,
) -> Option<super::layout::CreateStruct> {
    const WH_CBT: i32 = 5;
    const HCBT_CREATEWND: i32 = 3;
    if super::hooks::first_is_unicode(ctx, WH_CBT).is_some_and(|u| u != wide) {
        // (Wine converts the CREATESTRUCT's strings for a hook of the other character set.)
        crate::faked::faked!(
            "user32",
            "HCBT_CREATEWND: the CREATESTRUCT's strings aren't converted for a hook of the other character set"
        );
    }
    let saved_esp = ctx.cpu.regs.esp;
    // The CREATESTRUCT and the CBT_CREATEWND after it: 48 + 8 bytes, or 80 + 16.
    let long_mode = ctx.cpu.long_mode();
    let room = if long_mode { 0x70 } else { 0x40 };
    let at = saved_esp.wrapping_sub(room) & !0xf;
    super::layout::write_createstruct(ctx, at, &cs);
    let cbtc = at.wrapping_add(super::layout::createstruct_size(ctx));
    if long_mode {
        ctx.memory.write::<u64>(cbtc, at.into());
        ctx.memory.write::<u64>(cbtc.wrapping_add(8), 0); // HWND_TOP
    } else {
        ctx.memory.write::<u32>(cbtc, at);
        ctx.memory.write::<u32>(cbtc.wrapping_add(4), 0); // HWND_TOP
    }
    ctx.cpu.regs.esp = at;
    // The hooks see the window not yet shown and not yet in its parent's z-order: Wine's
    // dlls/win32u/window.c NtUserCreateWindowEx creates it with cs.style & ~WS_VISIBLE and
    // server/window.c create_window puts it on the parent's unlinked list, linked (HWND_BOTTOM
    // for a child, HWND_TOP otherwise) only after WM_NCCREATE, and shown after WM_CREATE (win.c
    // cbt_hook_proc: GWL_STYLE is the CREATESTRUCT's style without WS_VISIBLE; GW_HWNDPREV and
    // GW_HWNDNEXT are 0). Here both hold during the hooks only: from WM_NCCREATE on the window
    // has its z-order place and WS_VISIBLE.
    let shown = {
        let mut st = lock();
        st.windows.unlinked.insert(hwnd);
        st.windows
            .windows
            .get_mut(&hwnd)
            .is_some_and(|w| std::mem::replace(&mut w.visible, false))
    };
    let r = super::hooks::call_hooks(ctx, WH_CBT, HCBT_CREATEWND, hwnd, cbtc);
    {
        let mut st = lock();
        st.windows.unlinked.remove(&hwnd);
        if let Some(w) = st.windows.windows.get_mut(&hwnd).filter(|_| shown) {
            w.visible = true;
        }
    }
    ctx.cpu.regs.esp = saved_esp;
    if r != 0 {
        return None;
    }
    Some(super::layout::read_createstruct(ctx, at).unwrap_or(cs))
}

thread_local! {
    /// The next create_window_ex makes a dialog (dialog_create): it never becomes the host
    /// canvas (dialogs are drawn on the canvas, not in its place; as create_dialog's).
    static MAKING_DIALOG: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// create_window_ex for a dialog window (dialog_create): never the host canvas.
#[allow(clippy::too_many_arguments)]
pub(crate) fn create_dialog_window(
    ctx: &mut Context,
    ex_style: u32,
    class: u32,
    name: u32,
    style: u32,
    xywh: [i32; 4],
    parent: u32,
    hinstance: u32,
    param: u64,
    wide: bool,
) -> Option<HWND> {
    MAKING_DIALOG.with(|d| d.set(true));
    let h = create_window_ex_wide(
        ctx, ex_style, class, name, style, xywh, parent, 0, hinstance, param, wide,
    );
    MAKING_DIALOG.with(|d| d.set(false));
    h
}

/// CreateWindowEx for a class registered with RegisterClassEx. Returns None for classes
/// only window.rs knows (RegisterClass), which keep the old single-window path.
pub fn create_window_ex(
    ctx: &mut Context,
    ex_style: u32,
    class: u32,
    name: u32,
    style: u32,
    xywh: [i32; 4],
    parent: u32,
    menu: u32,
    hinstance: u32,
    param: u32,
    wide: bool,
) -> Option<HWND> {
    let (menu, param) = (menu.into(), param.into());
    create_window_ex_wide(
        ctx, ex_style, class, name, style, xywh, parent, menu, hinstance, param, wide,
    )
}

/// create_window_ex with a 64-bit program's whole hMenu (a child's id) and lpParam.
#[allow(clippy::too_many_arguments)]
pub(crate) fn create_window_ex_wide(
    ctx: &mut Context,
    ex_style: u32,
    class: u32,
    name: u32,
    style: u32,
    xywh: [i32; 4],
    parent: u32,
    menu: u64,
    hinstance: u32,
    param: u64,
    wide: bool,
) -> Option<HWND> {
    // An MDI child: its parent checked and its style, position, id and creation parameters
    // fixed first (Wine: dlls/user32/win.c WIN_CreateWindowEx; mdi.rs).
    if ex_style & super::mdi::WS_EX_MDICHILD != 0 {
        if ctx.cpu.long_mode() {
            crate::faked::faked!(
                "user32",
                "CreateWindowEx: a 64-bit program's MDI child is made with 32-bit MDI structures and creation parameters"
            );
        }
        let param = param as u32;
        return super::mdi::create_child(
            ctx, ex_style, class, name, style, xywh, parent, hinstance, param, wide,
        );
    }
    create_window_ex_plain_wide(
        ctx, ex_style, class, name, style, xywh, parent, menu, hinstance, param, wide,
    )
}

/// CreateWindowEx once an MDI child's arguments are fixed (create_window_ex).
#[allow(clippy::too_many_arguments)]
pub(crate) fn create_window_ex_plain(
    ctx: &mut Context,
    ex_style: u32,
    class: u32,
    name: u32,
    style: u32,
    xywh: [i32; 4],
    parent: u32,
    menu: u32,
    hinstance: u32,
    param: u32,
    wide: bool,
) -> Option<HWND> {
    let (menu, param) = (menu.into(), param.into());
    create_window_ex_plain_wide(
        ctx, ex_style, class, name, style, xywh, parent, menu, hinstance, param, wide,
    )
}

#[allow(clippy::too_many_arguments)]
fn create_window_ex_plain_wide(
    ctx: &mut Context,
    ex_style: u32,
    class: u32,
    name: u32,
    style: u32,
    xywh: [i32; 4],
    parent: u32,
    menu: u64,
    hinstance: u32,
    param: u64,
    wide: bool,
) -> Option<HWND> {
    // (Taken at once: windows its WM_CREATE makes aren't the dialog.)
    let dialog = MAKING_DIALOG.with(|d| d.replace(false));
    let key = class_key(ctx, class, wide);
    // The class for the instance; a null one takes the first found (Wine: dlls/user32/win.c
    // WIN_CreateWindowEx's NtUserGetClassInfoEx(module), server/window.c create_window's
    // grab_class).
    let Some(class_id) = find_class(ctx, &key, (hinstance != 0).then_some(hinstance)) else {
        // A program on the single-window path (RegisterClass without THESEUS_CLASS_WINDOWS) has
        // its one class kept by window.rs, which keeps no name: its CreateWindowEx goes there.
        if lock().windows.legacy_class {
            return None;
        }
        // Windows: NULL with ERROR_CANNOT_FIND_WND_CLASS (Wine's win.c test_CreateWindow
        // "invalid class" takes it or ERROR_CLASS_DOES_NOT_EXIST).
        log::warn!("CreateWindowEx: class {key:?} isn't registered");
        crate::kernel32::set_last_error(ERROR_CANNOT_FIND_WND_CLASS);
        return Some(HWND::null());
    };
    let (wndproc, wnd_extra, unicode, class_menu) = {
        let st = lock();
        let Some(c) = class_by_id(&st.windows, class_id) else {
            return Some(HWND::null());
        };
        (
            c.wndproc,
            window_extra_len(c.wnd_extra),
            c.unicode,
            c.menu_name,
        )
    };
    // (A class whose procedure is the builtin DefDlgProc: the window takes the CreateWindowEx
    // call's kind, as Wine's builtin winproc gives a window of either kind.)
    let (wndproc, unicode) = match super::dialog::builtin_dlg_proc(ctx, wndproc) {
        Some(kind) if kind == wide => (wndproc, wide),
        Some(_) => (super::dialog::def_dlg_proc_addr(ctx, wide), wide),
        // (A modelled builtin control likewise: Wine's builtin winprocs have both kinds.)
        None if super::controls::is_control_proc(wndproc) => (wndproc, wide),
        None => (wndproc, unicode),
    };
    // The window's menu: a window that isn't a child (WS_POPUP | WS_CHILD counts as not one)
    // without hMenu gets its class's menu; a child's hMenu is its id. Wine: dlls/user32/win.c
    // WIN_CreateWindowEx (LoadMenuW of lpszMenuName) and dlls/win32u/window.c
    // NtUserCreateWindowEx (set_window_menu, which fails the creation for a handle that isn't a
    // menu; GWLP_ID for a child).
    let has_menu = style & (WS_CHILD | WS_POPUP) != WS_CHILD;
    let menu = if has_menu && menu == 0 && class_menu != 0 {
        u64::from(if unicode {
            super::LoadMenuW(ctx, hinstance, class_menu)
        } else {
            super::LoadMenuA(ctx, hinstance, class_menu)
        })
    } else {
        menu
    };
    if has_menu && menu != 0 && !u32::try_from(menu).is_ok_and(super::menu::is_menu) {
        crate::kernel32::set_last_error(1401); // ERROR_INVALID_MENU_HANDLE
        return Some(HWND::null());
    }
    let title = if name == 0 {
        String::new()
    } else {
        name_text(ctx, name, wide)
    };
    let [mut x, mut y, mut w, mut h] = xywh;
    // CW_USEDEFAULT, and the 16-bit one a Win16-era program passes.
    let default = |v: i32| v == 0x8000_0000u32 as i32 || v == 0x8000;
    // Wine: dlls/win32u/window.c NtUserCreateWindowEx: CW_USEDEFAULT maps to 0 for WS_CHILD
    // and WS_POPUP windows; only overlapped windows receive default position and size.
    // Recorded: user32_64_windows "createwindow 32768", "createwindow at 32768".
    if style & (WS_CHILD | WS_POPUP) != 0 {
        for v in [&mut x, &mut y, &mut w, &mut h] {
            if default(*v) {
                *v = 0;
            }
        }
    } else {
        if default(x) {
            x = 0;
            y = 0;
        }
        if default(w) {
            w = 640;
            h = 480;
        }
    }
    // (WS_CHILD|WS_POPUP is top-level: Wine's (style & (WS_CHILD|WS_POPUP)) == WS_CHILD test.)
    let top_level = style & (WS_CHILD | WS_POPUP) != WS_CHILD;
    // The CBT hook and the CREATESTRUCT see the ex style with its WS_EX_WINDOWEDGE fixed
    // (Wine: NtUserCreateWindowEx's fix_exstyle before create_window_handle).
    let mut ex_style = fix_exstyle(style, ex_style);
    let Some((tree_parent, owner)) = parent_and_owner(parent, style) else {
        return Some(HWND::null());
    };
    // Wine: dlls/win32u/window.c NtUserCreateWindowEx: WS_CHILD inherits WS_EX_LAYOUTRTL from
    // its parent unless the parent has WS_EX_NOINHERITLAYOUT.
    const WS_EX_NOINHERITLAYOUT: u32 = 0x0010_0000;
    const WS_EX_LAYOUTRTL: u32 = 0x0040_0000;
    if !top_level && tree_parent != 0 {
        let parent_ex = with_window(HWND::from_raw(tree_parent), |w| w.ex_style).unwrap_or(0);
        if parent_ex & WS_EX_LAYOUTRTL != 0 && parent_ex & WS_EX_NOINHERITLAYOUT == 0 {
            ex_style |= WS_EX_LAYOUTRTL;
        }
    }
    let hwnd = {
        let mut st = lock();
        let ws = &mut st.windows;
        ws.next_hwnd = ws
            .next_hwnd
            .max(crate::kernel32::xproc::hwnd_floor())
            .wrapping_add(4);
        let hwnd = ws.next_hwnd;
        // (Other processes' messages may reach it: kernel32 xproc.rs.)
        crate::kernel32::xproc::window_created(hwnd);
        super::sent::queue_created(ctx.thread_id);
        ws.windows.insert(
            hwnd,
            WndInfo {
                class: class_id,
                wndproc,
                unicode,
                style,
                ex_style,
                parent: tree_parent,
                owner,
                id: menu as u32,
                hinstance,
                userdata: 0,
                extra: vec![0; wnd_extra],
                // Wine: dlls/win32u/window.c create_window: the window rect starts at
                // (0,0,0,0) during HCBT_CREATEWND and WM_GETMINMAXINFO, and is set after
                // WM_GETMINMAXINFO clamps the size.
                rect: RECT::default(),
                visible: style & WS_VISIBLE != 0,
                style_hidden: false,
                tid: ctx.thread_id,
            },
        );
        // (A child's id above 32 bits: GetWindowLongPtr(GWLP_ID) gives it all.)
        set_id_high(&mut ws.id_high, HWND::from_raw(hwnd), (menu >> 32) as u32);
        hwnd
    };
    let hwnd_parent = crate::guest::handle64(parent);
    let Some(cs) = cbt_create(
        ctx,
        hwnd,
        wide,
        [
            param,
            hinstance.into(),
            menu,
            hwnd_parent,
            (h as u32).into(),
            (w as u32).into(),
            (y as u32).into(),
            (x as u32).into(),
            style.into(),
            name.into(),
            class.into(),
            ex_style.into(),
        ],
    ) else {
        // (Wine: free_window_handle only; the caller's hMenu is untouched.)
        log::warn!("CreateWindowEx: creation refused by a WH_CBT hook");
        drop_unmade_window(hwnd);
        return Some(HWND::null());
    };
    // A hook that destroyed the window: Wine's get_win_ptr after the hook fails, NULL.
    if !is_window(hwnd) {
        log::warn!("CreateWindowEx: the window was destroyed by a WH_CBT hook");
        return Some(HWND::null());
    }
    // Creation goes on from the hooks' CREATESTRUCT (Wine: create_window's cs after
    // call_hooks): the rect from cs.x/y/cx/cy, the menu (set_window_menu, or a child's id)
    // and ex style from it, and WM_NCCREATE/WM_CREATE get it. Its class, parent and style
    // aren't applied, as in Wine (the window already has them).
    let [
        param,
        hinstance,
        cs_menu,
        _,
        h,
        w,
        y,
        x,
        cs_style,
        cs_name,
        _,
        ex_style,
    ] = cs;
    let [h, w, y, x] = [h as i32, w as i32, y as i32, x as i32];
    let (cs_style, ex_style) = (cs_style as u32, ex_style as u32);
    // (A name the hooks put above 4 GB isn't the program's memory: none.)
    let cs_name = u32::try_from(cs_name).unwrap_or(0);
    if cs_menu != menu
        && has_menu
        && cs_menu != 0
        && !u32::try_from(cs_menu).is_ok_and(super::menu::is_menu)
    {
        drop_unmade_window(hwnd);
        crate::kernel32::set_last_error(1401); // ERROR_INVALID_MENU_HANDLE
        return Some(HWND::null());
    }
    let menu = cs_menu;
    let title = if cs_name == name {
        title
    } else if cs_name == 0 {
        String::new()
    } else {
        name_text(ctx, cs_name, wide)
    };
    let name = cs_name;
    set_id_high(
        &mut lock().windows.id_high,
        HWND::from_raw(hwnd),
        (menu >> 32) as u32,
    );
    let _ = with_window(HWND::from_raw(hwnd), |wi| {
        wi.id = menu as u32;
        // The window's own styles, corrected after the hook (Wine: NtUserCreateWindowEx
        // "Correct the window styles"): a top-level window gets WS_CLIPSIBLINGS, and WS_CAPTION
        // unless it's WS_POPUP; a framed window that's neither child nor popup WS_EX_WINDOWEDGE.
        // The CREATESTRUCT keeps the style as passed.
        if wi.style & (WS_CHILD | WS_POPUP) != WS_CHILD {
            wi.style |= WS_CLIPSIBLINGS;
            if wi.style & WS_POPUP == 0 {
                wi.style |= WS_CAPTION;
            }
        }
        wi.ex_style = ex_style;
        if wi.style & (WS_DLGFRAME | WS_THICKFRAME) != 0 && wi.style & (WS_CHILD | WS_POPUP) == 0 {
            wi.ex_style |= WS_EX_WINDOWEDGE;
        }
    });
    // WM_GETMINMAXINFO for a resizable or overlapped window (from the CBT hook's cs.style), and
    // the size kept within its track sizes (issue 1447). Wine: dlls/win32u/window.c
    // NtUserCreateWindowEx ("send the WM_GETMINMAXINFO message and fix the size if needed",
    // after HCBT_CREATEWND, before WM_NCCREATE; cs, which WM_NCCREATE and WM_CREATE get, keeps
    // the hook's size).
    let (rw, rh) = if cs_style & WS_THICKFRAME != 0 || cs_style & (WS_POPUP | WS_CHILD) == 0 {
        let [.., min_x, min_y, max_x, max_y] = min_max_info(ctx, hwnd);
        (w.min(max_x).max(min_x), h.min(max_y).max(min_y))
    } else {
        (w, h)
    };
    let _ = with_window(HWND::from_raw(hwnd), |wi| {
        // The size as the CBT hook left it, clamped as at the first rect above (Wine:
        // create_window clamps cx/cy after HCBT_CREATEWND, then checks for wraparound).
        wi.rect = RECT {
            left: x,
            top: y,
            right: x.saturating_add(rw.max(0)),
            bottom: y.saturating_add(rh.max(0)),
        };
    });
    // Its client area: the window less the style's frame (Wine: dlls/win32u/window.c
    // create_window sends WM_NCCALCSIZE before WM_CREATE).
    recalc_client(hwnd);
    let (cw, ch) = client_size(hwnd).unwrap_or((rw, rh));
    log::info!(
        "CreateWindowEx({key:?}, {title:?}, {rw}x{rh} (client {cw}x{ch}), style {style:#x}) = {hwnd:#x}"
    );
    let mut take_host = false;
    {
        let mut st = lock();
        st.windows.threads.insert(hwnd, ctx.thread_id);
        if dialog {
            // (A dialog is never the host canvas: MAKING_DIALOG.)
        } else if top_level && st.window.is_none() {
            // The host canvas is the client area.
            st.create_host_window(HWND::from_raw(hwnd), &title, x, y, cw as u32, ch as u32);
        } else if top_level && style & WS_VISIBLE != 0 {
            take_host = true;
        }
    }
    if take_host {
        take_host_window(ctx, hwnd);
    }

    // CREATESTRUCT on the guest stack, for WM_NCCREATE and WM_CREATE.
    // (Decoded as WM_SETTEXT does: cp1252 for A, Wine's towstr. An IS_INTRESOURCE name, a
    // static control's icon id, sets no text: defwnd.c set_window_text.)
    if name >= 0x1_0000 {
        if let Some(t) = super::guest_text(ctx, name, !wide) {
            lock().windows.creating_title = Some((hwnd, t));
        }
    }
    let saved_esp = ctx.cpu.regs.esp;
    let room = if ctx.cpu.long_mode() { 0x60 } else { 0x40 };
    let at = saved_esp.wrapping_sub(room) & !0xf;
    ctx.cpu.regs.esp = at;
    super::layout::write_createstruct(
        ctx,
        at,
        &[
            param,
            hinstance.into(),
            menu,
            hwnd_parent,
            (h as u32).into(),
            (w as u32).into(),
            (y as u32).into(),
            (x as u32).into(),
            cs_style.into(),
            name.into(),
            class.into(),
            ex_style.into(),
        ],
    );
    let ok = send_message_wide(ctx, hwnd, WM_NCCREATE, 0, at.into()) != 0;
    lock().windows.creating_title = None;
    // (The whole result: a 64-bit procedure refuses with -1 in all 64 bits.)
    let ok = ok && send_message_wide(ctx, hwnd, WM_CREATE, 0, at.into()) != u64::MAX;
    ctx.cpu.regs.esp = saved_esp;
    if !ok {
        log::warn!("CreateWindowEx: creation refused by the window procedure");
        // Wine destroys it (NtUserDestroyWindow): the windows it owns first (one WM_CREATE made,
        // say), so none of them is activated with its owner gone (issue 1801); then, as
        // WM_CREATE may have activated it, another is activated.
        for owned in windows_with(hwnd, |w| if w.parent == 0 { w.owner } else { 0 }) {
            if owned != hwnd && cbt_destroy_allowed(ctx, owned) {
                destroy_window_tree(ctx, owned, 1);
            }
        }
        super::activate::leaving(ctx, hwnd);
        {
            let mut st = lock();
            st.windows.windows.remove(&hwnd);
            crate::kernel32::xproc::window_destroyed(hwnd);
            st.windows.client.remove(&hwnd);
            st.windows.iconic.remove(&hwnd);
        }
        run_destroy_hooks(hwnd);
        super::activate::forget(hwnd);
        // The window's menu goes with it (Wine: the failed creation's NtUserDestroyWindow,
        // destroy_window's NtUserDestroyMenu).
        if has_menu && menu != 0 {
            super::DestroyMenu(ctx, menu as u32);
        }
        super::dialog::forget(hwnd);
        host_window_gone(ctx, hwnd);
        return Some(HWND::null());
    }
    // A window created minimized gets neither of these here: the move to its iconic place
    // (maximize_created) sends them. Recorded: "top created minimized".
    if style & 0x2000_0000 == 0 {
        // WM_SIZE: the client area's size (Wine: dlls/win32u/window.c create_window).
        let (cw, ch) = client_size(hwnd).unwrap_or((rw, rh));
        send_message(
            ctx,
            hwnd,
            WM_SIZE,
            0,
            (ch as u32) << 16 | (cw as u32 & 0xffff),
        );
        // WM_MOVE: the client area's origin in the parent's coordinates (create_window's
        // get_client_rect_rel(COORDS_PARENT); issue 1664: the window's origin was sent).
        let (mx, my) = client_rect_in_parent(hwnd).map_or((x, y), |c| (c.left, c.top));
        send_message(
            ctx,
            hwnd,
            WM_MOVE,
            0,
            (my as u32 & 0xffff) << 16 | (mx as u32 & 0xffff),
        );
    }
    maximize_created(ctx, hwnd, style);
    // The parent's WM_PARENTNOTIFY(WM_CREATE) (Wine: create_window's send_parent_notify): an MDI
    // client's only, which tracks its children by it.
    super::mdi::created(ctx, hwnd);
    // Created visible: shown, so painted (Wine: dlls/user32/win.c WIN_CreateWindowEx shows a
    // WS_VISIBLE window, which exposes it), and a top-level one activated (its show is a
    // set_window_pos without SWP_NOACTIVATE).
    if style & WS_VISIBLE != 0 {
        super::paint::invalidate_all(hwnd);
        if top_level && is_window(hwnd) {
            super::activate::activate_shown(ctx, hwnd, false);
        }
    }
    Some(HWND::from_raw(hwnd))
}

/// Wine: dlls/win32u/window.c create_window ("Show the window, maximizing or minimizing if
/// needed"): a window created WS_MAXIMIZE is moved to its maximized rect, window_min_maximize's
/// (get_min_max_info's ptMaxPosition and ptMaxSize, WM_GETMINMAXINFO asked), with
/// SWP_FRAMECHANGED | SWP_STATECHANGED, and SWP_NOACTIVATE unless it is a visible top-level
/// window with no active window yet. It keeps WS_MAXIMIZE. (The HCBT_MINMAX hook isn't called,
/// and a WS_MINIMIZE window isn't moved to an icon position: both faked.)
fn maximize_created(ctx: &mut Context, hwnd: u32, style: u32) {
    const WS_MINIMIZE: u32 = 0x2000_0000;
    const WS_MAXIMIZE: u32 = 0x0100_0000;
    const SWP_NOACTIVATE: u32 = 0x10;
    const SWP_FRAMECHANGED: u32 = 0x20;
    const SWP_STATECHANGED: u32 = 0x8000;
    if style & (WS_MINIMIZE | WS_MAXIMIZE) == 0 || !is_window(hwnd) {
        return;
    }
    crate::faked::faked!(
        "user32",
        "CreateWindowEx(WS_MINIMIZE/WS_MAXIMIZE): no HCBT_MINMAX hook call"
    );
    if style & WS_MINIMIZE != 0 {
        if let Some(rect) = super::iconic::minimized_rect(hwnd) {
            const SWP_NOCOPYBITS: u32 = 0x100;
            super::fullscreen::set_window_pos_messages(
                ctx,
                hwnd,
                0,
                rect,
                SWP_FRAMECHANGED | SWP_STATECHANGED | SWP_NOCOPYBITS | SWP_NOACTIVATE,
                false,
            );
        }
        return;
    }
    let [.., max_w, max_h, max_x, max_y, _, _, _, _] = min_max_info(ctx, hwnd);
    let mut flags = SWP_FRAMECHANGED | SWP_STATECHANGED;
    if style & WS_VISIBLE == 0
        || style & WS_CHILD != 0
        || super::activate::active_window(ctx.thread_id) != 0
    {
        flags |= SWP_NOACTIVATE;
    }
    // (Its messages: WM_WINDOWPOSCHANGING, the move, WM_WINDOWPOSCHANGED.)
    super::fullscreen::set_window_pos_messages(
        ctx,
        hwnd,
        0,
        [max_x, max_y, max_w, max_h],
        flags,
        false,
    );
    let _ = with_window(HWND::from_raw(hwnd), |w| {
        w.style = (w.style & !WS_MINIMIZE) | WS_MAXIMIZE;
    });
}

#[win32_derive::dllexport(nolock)]
pub fn DestroyWindow(ctx: &mut Context, hWnd: HWND) -> bool {
    // Wine: dlls/win32u/window.c user_destroy_window 5576 (is_current_thread_window): a handle
    // that is no window of this thread (another thread's included), or the desktop, fails with
    // ERROR_ACCESS_DENIED.
    const ERROR_ACCESS_DENIED: u32 = 5;
    let h = hWnd.to_raw();
    let mine = lock()
        .windows
        .windows
        .get(&h)
        .is_some_and(|w| w.tid == ctx.thread_id);
    if h == super::DESKTOP_HWND || h == MESSAGE_HWND || !mine {
        crate::kernel32::set_last_error(ERROR_ACCESS_DENIED);
        return false;
    }
    if is_destroying(h) {
        crate::kernel32::set_last_error(ERROR_INVALID_WINDOW_HANDLE);
        return false;
    }
    if !cbt_destroy_allowed(ctx, h) {
        return false;
    }
    // A child's parent is told first (Wine: NtUserDestroyWindow's send_parent_notify): an MDI
    // client's only, which drops the child from its list.
    super::mdi::destroying(ctx, h);
    destroy_window_tree(ctx, h, 0)
}

/// The WH_CBT hooks' HCBT_DESTROYWND (wParam the window): false when one refused it. Wine:
/// dlls/win32u/window.c user_destroy_window (DestroyWindow then returns FALSE, no last error).
fn cbt_destroy_allowed(ctx: &mut Context, hwnd: u32) -> bool {
    const WH_CBT: i32 = 5;
    const HCBT_DESTROYWND: i32 = 4;
    super::hooks::call_hooks(ctx, WH_CBT, HCBT_DESTROYWND, hwnd, 0) == 0
}

/// A thread ended: the windows it made are freed, with no messages (Wine: dlls/win32u/window.c
/// destroy_thread_windows), and the hooks it installed are removed (server/hook.c
/// remove_thread_hooks).
pub(crate) fn thread_ended(ctx: &mut Context, tid: u32) {
    super::hooks::thread_ended(tid);
    super::extra::close_clipboard_of(ctx, tid);
    for hwnd in windows_with(tid, |w| w.tid) {
        forget_window(ctx, hwnd);
    }
}

/// The windows whose `key` (parent or owner) is `hwnd`.
fn windows_with(hwnd: u32, key: fn(&WndInfo) -> u32) -> Vec<u32> {
    lock()
        .windows
        .windows
        .iter()
        .filter(|(_, w)| key(w) == hwnd)
        .map(|(&h, _)| h)
        .collect()
}

/// Wine: dlls/win32u/window.c NtUserDestroyWindow: the windows it owns are destroyed first,
/// then WM_DESTROY goes to it and to its descendants, parents first (send_destroy_message),
/// then each is freed, children first, with WM_NCDESTROY (destroy_window). Every window is the
/// one thread's here, so none is left to another thread. (`depth` bounds a window tree made
/// cyclic by SetParent.)
fn destroy_window_tree(ctx: &mut Context, hwnd: u32, depth: u32) -> bool {
    // (DestroyWindow checked the window itself.)
    if depth > 64 || !lock().windows.windows.contains_key(&hwnd) {
        return false;
    }
    let top_level = with_window(HWND::from_raw(hwnd), |w| w.parent == 0).unwrap_or(false);
    if top_level {
        for owned in windows_with(hwnd, |w| if w.parent == 0 { w.owner } else { 0 }) {
            // (Wine: user_destroy_window of each owned window, its HCBT_DESTROYWND included.)
            if owned != hwnd && cbt_destroy_allowed(ctx, owned) {
                destroy_window_tree(ctx, owned, depth.saturating_add(1));
            }
        }
    }
    if !lock().windows.windows.contains_key(&hwnd) {
        return true; // (an owned window's WM_DESTROY destroyed it)
    }
    send_destroy_message(ctx, hwnd, depth);
    free_window(ctx, hwnd, depth);
    true
}

/// WM_DESTROY to `hwnd`, then to each of its children's subtrees (Wine: send_destroy_message).
fn send_destroy_message(ctx: &mut Context, hwnd: u32, depth: u32) {
    if depth > 64 || !lock().windows.windows.contains_key(&hwnd) {
        return;
    }
    // The active window being destroyed: another is activated first (Wine: dlls/win32u/window.c
    // send_destroy_message, activate_other_window).
    super::activate::leaving(ctx, hwnd);
    // Delayed-render clipboard owner gets WM_RENDERALLFORMATS before WM_DESTROY (Wine:
    // dlls/win32u/clipboard.c release_clipboard_owner).
    super::extra::render_clipboard_on_destroy(ctx, hwnd);
    send_message(ctx, hwnd, WM_DESTROY, 0, 0);
    for child in windows_with(hwnd, |w| w.parent) {
        if child != hwnd {
            send_destroy_message(ctx, child, depth.saturating_add(1));
        }
    }
}

/// Free `hwnd`'s children (children first), then send it WM_NCDESTROY and forget it (Wine:
/// destroy_window).
fn free_window(ctx: &mut Context, hwnd: u32, depth: u32) {
    if depth > 64 || !lock().windows.windows.contains_key(&hwnd) {
        return;
    }
    for child in windows_with(hwnd, |w| w.parent) {
        if child != hwnd {
            free_window(ctx, child, depth.saturating_add(1));
        }
    }
    let parent_to_erase = with_window(HWND::from_raw(hwnd), |w| {
        (w.parent != 0 && w.visible).then_some(w.parent)
    })
    .flatten();
    lock().windows.destroying.insert(hwnd);
    send_message(ctx, hwnd, WM_NCDESTROY, 0, 0);
    forget_window(ctx, hwnd);
    if let Some(p) = parent_to_erase {
        super::InvalidateRect(ctx, HWND::from_raw(p), crate::Ptr::new(0), true);
    }
}

/// What `add_destroy_hook` registered.
static DESTROY_HOOKS: std::sync::Mutex<Vec<fn(u32)>> = std::sync::Mutex::new(Vec::new());

/// Registers a function to be called with the handle of every window that has been destroyed or
/// was refused while it was created, for what other DLLs keep per window. One registered twice is
/// called once. It gets no Context: it can't call the program.
pub fn add_destroy_hook(hook: fn(u32)) {
    let mut hooks = DESTROY_HOOKS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !hooks.iter().any(|h| *h as usize == hook as usize) {
        hooks.push(hook);
    }
}

fn run_destroy_hooks(hwnd: u32) {
    let hooks = DESTROY_HOOKS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    for hook in hooks {
        hook(hwnd);
    }
}

/// A window that didn't get as far as its first message (a WH_CBT hook refused it, or gave it a
/// menu that is none) goes again. The hook has had its handle, so other DLLs may keep something
/// for it.
fn drop_unmade_window(hwnd: u32) {
    lock().windows.windows.remove(&hwnd);
    crate::kernel32::xproc::window_destroyed(hwnd);
    run_destroy_hooks(hwnd);
}

/// Forget `hwnd`: its menu (for a window that isn't a child), properties, text, capture and
/// focus, and the window itself.
fn forget_window(ctx: &mut Context, hwnd: u32) {
    // A window that isn't a child destroys its menu (Wine: dlls/win32u/window.c destroy_window,
    // NtUserDestroyMenu of a top-level window's menu).
    let menu = with_window(HWND::from_raw(hwnd), |w| {
        (w.style & (WS_CHILD | WS_POPUP) != WS_CHILD).then_some(w.id)
    })
    .flatten()
    .filter(|&m| m != 0 && super::menu::is_menu(m));
    if let Some(m) = menu {
        super::DestroyMenu(ctx, m);
    }
    super::menu::window_destroyed(ctx, hwnd);
    {
        let mut st = lock();
        let ws = &mut st.windows;
        ws.destroying.remove(&hwnd);
        ws.private_extra.remove(&hwnd);
        ws.id_high.remove(&hwnd);
        ws.windows.remove(&hwnd);
        crate::kernel32::xproc::window_destroyed(hwnd);
        ws.client.remove(&hwnd);
        ws.iconic.remove(&hwnd);
        ws.canvas_differs.remove(&hwnd);
        ws.props.retain(|(h, _), _| *h != hwnd);
        ws.props_high.retain(|(h, _), _| *h != hwnd);
        // A destroyed window loses the capture and the focus (Wine: dlls/win32u/window.c
        // destroy_window: release_capture, and the focus leaves it). The focus goes back to the
        // host window, as when another window is activated on Windows.
        if ws.capture == hwnd {
            ws.capture = 0;
        }
        if ws.focus == Some(hwnd) {
            ws.focus = None;
        }
        ws.last_active.remove(&hwnd);
        ws.texts.remove(&hwnd);
    }
    super::activate::forget(hwnd);
    super::paint::forget(hwnd);
    super::window_rgn::forget(hwnd);
    super::dce::forget_window(hwnd);
    super::cursoricon::forget_window_icons(ctx, hwnd);
    super::extra::forget_clipboard_window(ctx, hwnd);
    // Its timers go too (Wine: server/queue.c queue_cleanup_window frees the window's timers;
    // issue 1017: they kept firing for the dead window).
    super::misc::kill_window_timers(hwnd);
    super::mfc::forget_scroll_bars(hwnd);
    super::dialog::forget(hwnd);
    super::message::drop_window_messages(hwnd);
    run_destroy_hooks(hwnd);
    host_window_gone(ctx, hwnd);
}

/// The root of `hwnd` (caller holds `user32::lock()`).
pub(crate) fn root_window_in(ws: &Windows, hwnd: u32) -> u32 {
    let mut h = hwnd;
    for _ in 0..64 {
        match ws.windows.get(&h).map(|w| (w.style, w.parent)) {
            Some((style, parent)) if style & WS_CHILD != 0 && parent != 0 => h = parent,
            _ => break,
        }
    }
    h
}

/// The root of `hwnd`: its ancestor that isn't a child window (Wine: dlls/win32u/window.c
/// NtUserGetAncestor GA_ROOT: parents followed while WS_CHILD); a window not in the table is
/// its own root. Bounded: a parent loop stops after 64 steps.
pub fn root_window(hwnd: u32) -> u32 {
    root_window_in(&lock().windows, hwnd)
}

pub(crate) fn with_window<R>(hwnd: HWND, f: impl FnOnce(&mut WndInfo) -> R) -> Option<R> {
    lock().windows.windows.get_mut(&hwnd.to_raw()).map(f)
}

/// The dword at `at` of a table window's extra bytes; None for a window without them there
/// (or not in the table: the legacy host window). No warning, unlike GetWindowLong.
pub(crate) fn extra_dword(hwnd: u32, at: usize) -> Option<u32> {
    with_window(HWND::from_raw(hwnd), |w| {
        w.extra
            .get(at..at.saturating_add(4))
            .and_then(|b| <[u8; 4]>::try_from(b).ok())
            .map(u32::from_le_bytes)
    })
    .flatten()
}

/// Set the dword at `at` of a table window's extra bytes, if it has them there.
pub(crate) fn set_extra_dword(hwnd: u32, at: usize, value: u32) {
    with_window(HWND::from_raw(hwnd), |w| {
        if let Some(b) = w.extra.get_mut(at..at.saturating_add(4)) {
            for (d, v) in b.iter_mut().zip(value.to_le_bytes()) {
                *d = v;
            }
        }
    });
}

/// The qword at `at` of a table window's extra bytes, if it has them there.
pub(crate) fn extra_qword(hwnd: u32, at: usize) -> Option<u64> {
    with_window(HWND::from_raw(hwnd), |w| {
        w.extra
            .get(at..at.saturating_add(8))
            .and_then(|b| <[u8; 8]>::try_from(b).ok())
            .map(u64::from_le_bytes)
    })
    .flatten()
}

/// Set the qword at `at` of a table window's extra bytes, if it has them there.
pub(crate) fn set_extra_qword(hwnd: u32, at: usize, value: u64) {
    with_window(HWND::from_raw(hwnd), |w| {
        if let Some(b) = w.extra.get_mut(at..at.saturating_add(8)) {
            for (d, v) in b.iter_mut().zip(value.to_le_bytes()) {
                *d = v;
            }
        }
    });
}

/// A window procedure handed to the program (GetWindowLong, SetWindowLong's old value, the
/// class longs, GetClassInfo): a builtin DefDlgProc as the caller's kind, A or W (Wine:
/// dlls/win32u/class.c get_winproc(proc, ansi): a builtin winproc has both procedures).
fn wndproc_out(ctx: &Context, is_proc: bool, value: u32, wide: bool) -> u32 {
    // (A builtin of the caller's kind already, a DLL's own import included, stays as it is.)
    match super::dialog::builtin_dlg_proc(ctx, value) {
        Some(kind) if is_proc && kind != wide => super::dialog::def_dlg_proc_addr(ctx, wide),
        _ => value,
    }
}

pub(super) fn get_window_long(hwnd: HWND, index: i32) -> u32 {
    let st = lock();
    let priv_extra = st
        .windows
        .private_extra
        .get(&hwnd.to_raw())
        .copied()
        .unwrap_or(0);
    st.windows
        .windows
        .get(&hwnd.to_raw())
        .map(|w| match index {
            GWL_WNDPROC => w.wndproc,
            GWL_HINSTANCE => w.hinstance,
            // Wine: dlls/win32u/window.c get_window_long_size: the parent, or a top-level
            // window's owner.
            GWL_HWNDPARENT if w.parent == 0 => w.owner,
            GWL_HWNDPARENT => w.parent,
            GWL_ID => w.id,
            // WS_VISIBLE is whether the window is shown (ShowWindow, SWP_SHOWWINDOW/HIDEWINDOW keep
            // `visible`), as Windows' style bit (Wine: dlls/win32u/window.c, show_window and
            // set_window_pos update WS_VISIBLE in the style).
            GWL_STYLE => (w.style & !WS_VISIBLE) | if w.visible { WS_VISIBLE } else { 0 },
            GWL_EXSTYLE => w.ex_style,
            GWL_USERDATA => w.userdata as u32,
            i if i >= 0
                && (i as usize) >= priv_extra
                && (i as usize).saturating_add(4) <= w.extra.len() =>
            {
                w.extra
                    .get(i as usize..(i as usize).saturating_add(4))
                    .and_then(|s| <[u8; 4]>::try_from(s).ok())
                    .map_or(0, u32::from_le_bytes)
            }
            // Wine: dlls/win32u/window.c get_window_long: an offset outside the extra bytes (or
            // an unknown index) is 0 with ERROR_INVALID_INDEX.
            i => {
                log::warn!("GetWindowLong({hwnd:?}, {i}): invalid index");
                crate::kernel32::set_last_error(ERROR_INVALID_INDEX);
                0
            }
        })
        .unwrap_or(0)
}

/// SetWindowLong(GWL_HWNDPARENT). Wine: dlls/win32u/window.c set_window_long: a top-level
/// window's owner goes through set_window_owner (server/window.c set_window_owner: an owner that
/// names no window, or that is the window itself or one it already owns, directly or not, is
/// refused: 0, nothing changes, and no last error, since the client makes the request with
/// wine_server_call, not wine_server_call_err; else the previous owner). A child's goes through NtUserSetParent, which here only relinks it:
/// as SetParent does, it takes the desktop as 0 and refuses the window itself or one under it
/// (ERROR_INVALID_PARAMETER).
fn set_hwnd_parent(hwnd: HWND, value: u32) -> u32 {
    const ERROR_INVALID_PARAMETER: u32 = 87;
    let hwnd = hwnd.to_raw();
    let mut st = lock();
    let Some(parent) = st.windows.windows.get(&hwnd).map(|w| w.parent) else {
        return 0;
    };
    if parent != 0 {
        let old = link_parent(&mut st, hwnd, value);
        drop(st);
        return old.unwrap_or_else(|| {
            crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
            0
        });
    }
    if value != 0 && value != super::DESKTOP_HWND && !is_window_in(&st, value) {
        return 0;
    }
    // "make sure owner is not a successor of window"
    let windows = &mut st.windows.windows;
    let mut ptr = value;
    for _ in 0..64 {
        if ptr == 0 {
            break;
        }
        if ptr == hwnd {
            return 0;
        }
        ptr = windows.get(&ptr).map_or(0, |w| w.owner);
    }
    windows
        .get_mut(&hwnd)
        .map_or(0, |w| std::mem::replace(&mut w.owner, value))
}

/// Run once under the lock, between link_parent's look at the new parent's ancestors and the link.
#[cfg(test)]
pub(super) static TEST_PARENT_CHECKED: std::sync::Mutex<Option<Box<dyn FnOnce() + Send>>> =
    std::sync::Mutex::new(None);

/// Makes `child` a child of `parent` (0 or the desktop: top-level) and returns the old parent,
/// the desktop for a top-level window; 0 for a child that isn't in the window table. None, and
/// nothing changes, when `parent` is the child itself or under it. The caller holds the lock from
/// here on: two threads that put two windows under each other can't both pass the check.
// (Wine: server/window.c set_parent_window: "make sure parent is not a child of window", every
// parent up to the desktop, whatever their styles.)
pub(super) fn link_parent(st: &mut State, child: u32, parent: u32) -> Option<u32> {
    let windows = &mut st.windows.windows;
    let mut up = parent;
    // (No more steps than windows: a table that has a loop already ends here.)
    for _ in 0..=windows.len() {
        if up == child {
            return None;
        }
        match windows.get(&up) {
            Some(w) if w.parent != 0 => up = w.parent,
            _ => break,
        }
    }
    #[cfg(test)]
    {
        let hook = TEST_PARENT_CHECKED
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(hook) = hook {
            hook();
        }
    }
    let new = if parent == super::DESKTOP_HWND {
        0
    } else {
        parent
    };
    Some(
        windows
            .get_mut(&child)
            .map_or(0, |w| match std::mem::replace(&mut w.parent, new) {
                0 => super::DESKTOP_HWND,
                p => p,
            }),
    )
}

fn set_window_long(hwnd: HWND, index: i32, value: u32, wide: bool) -> u32 {
    if index == GWL_HWNDPARENT {
        return set_hwnd_parent(hwnd, value);
    }
    let mut st = lock();
    let Windows {
        windows,
        classes,
        private_extra,
        id_high,
        ..
    } = &mut st.windows;
    let priv_extra = private_extra.get(&hwnd.to_raw()).copied().unwrap_or(0);
    let Some(w) = windows.get_mut(&hwnd.to_raw()) else {
        return 0;
    };
    let mut value = value;
    if index == GWL_ID {
        // As the userdata: sign-extended.
        set_id_high(id_high, hwnd, ((value as i32) >> 31) as u32);
    }
    if index == GWL_WNDPROC && value == 0 {
        // A NULL procedure gives the window its class's, the one the class has now (recorded:
        // testdata/null_proc.wine.txt). A class without one: it stays as it was.
        value = classes
            .iter()
            .find(|c| c.id == w.class)
            .map(|c| c.wndproc)
            .filter(|&p| p != 0)
            .unwrap_or(w.wndproc);
    }
    if index == GWL_WNDPROC {
        // Wine: dlls/win32u/window.c set_window_long (WINPROC_AllocProc(newval, ansi)):
        // the new procedure is A or W as the function that set it.
        w.unicode = wide;
    }
    if index == GWL_STYLE {
        // WS_VISIBLE is the window's shown state (see get_window_long): setting the style
        // sets it, and the old style returned has it (Wine: dlls/win32u/window.c
        // set_window_long, GWL_STYLE: the new style, WS_VISIBLE included, replaces the old).
        let old = (w.style & !WS_VISIBLE) | if w.visible { WS_VISIBLE } else { 0 };
        if w.visible && value & WS_VISIBLE == 0 {
            crate::faked::faked!(
                kind: "differs",
                "user32",
                "SetWindowLong(GWL_STYLE) hiding a window: no WM_STYLECHANGING/WM_STYLECHANGED, and the host window stays with it"
            );
        }
        w.style_hidden = (w.visible || w.style_hidden) && value & WS_VISIBLE == 0;
        w.visible = value & WS_VISIBLE != 0;
        // Wine: set_window_long GWL_STYLE: a top-level window keeps WS_CLIPSIBLINGS, and the
        // ex style's WS_EX_WINDOWEDGE follows the new style (fix_exstyle).
        w.style = if w.parent == 0 {
            value | WS_CLIPSIBLINGS
        } else {
            value
        };
        w.ex_style = fix_exstyle(w.style, w.ex_style);
        return old;
    }
    if index == GWL_EXSTYLE {
        // Wine: set_window_long GWL_EXSTYLE: WS_EX_TOPMOST only changes through SetWindowPos,
        // and WS_EX_WINDOWEDGE follows the style (fix_exstyle).
        const WS_EX_TOPMOST: u32 = 0x8;
        let value = (value & !WS_EX_TOPMOST) | (w.ex_style & WS_EX_TOPMOST);
        let ex_style = fix_exstyle(w.style, value);
        if ex_style & 0x0008_0000 == 0 {
            // WS_EX_LAYERED cleared: what SetLayeredWindowAttributes set is gone.
            super::layered_update::forget_layered_attributes(hwnd.to_raw());
        }
        return std::mem::replace(&mut w.ex_style, ex_style);
    }
    if index == GWL_USERDATA {
        // A LONG, sign-extended into the 8 bytes.
        return std::mem::replace(&mut w.userdata, value as i32 as u64) as u32;
    }
    let slot = match index {
        GWL_WNDPROC => &mut w.wndproc,
        GWL_HINSTANCE => &mut w.hinstance,
        GWL_ID => &mut w.id,
        GWL_STYLE => &mut w.style,
        GWL_EXSTYLE => &mut w.ex_style,
        i if i >= 0
            && (i as usize) >= priv_extra
            && (i as usize).saturating_add(4) <= w.extra.len() =>
        {
            let start = i as usize;
            let end = start.saturating_add(4);
            let Some(r) = w.extra.get_mut(start..end) else {
                crate::kernel32::set_last_error(ERROR_INVALID_INDEX);
                return 0;
            };
            let old = <[u8; 4]>::try_from(&*r).map_or(0, u32::from_le_bytes);
            for (dst, b) in r.iter_mut().zip(value.to_le_bytes()) {
                *dst = b;
            }
            return old;
        }
        // Wine: server/window.c set_window_info: an offset < 0 or past the extra bytes is
        // ERROR_INVALID_INDEX (0, nothing set).
        i => {
            log::warn!("SetWindowLong({hwnd:?}, {i}): invalid index");
            crate::kernel32::set_last_error(ERROR_INVALID_INDEX);
            return 0;
        }
    };
    std::mem::replace(slot, value)
}

/// 64-bit code's Get/SetWindowLong: the pointer-sized values are not theirs ("It's not allowed
/// to set or get 64-bit pointer values using 32-bit functions", Wine's user32 tests win.c
/// test_set_window_long_size): 0 with ERROR_INVALID_INDEX, nothing set.
fn refused_long(ctx: &Context, hwnd: HWND, index: i32) -> bool {
    let pointer = matches!(index, GWL_WNDPROC | GWL_HINSTANCE | GWL_HWNDPARENT);
    // (A window that is none gets its own error from the functions themselves.)
    let window = is_window(hwnd.to_raw()) || hwnd.to_raw() == super::DESKTOP_HWND;
    if !(ctx.cpu.long_mode() && pointer && window) {
        return false;
    }
    crate::kernel32::set_last_error(ERROR_INVALID_INDEX);
    true
}

// Wine: dlls/user32/win.c GetWindowLongW (win32u get_window_long, get_winproc)
#[win32_derive::dllexport(nolock)]
pub fn GetWindowLongW(ctx: &mut Context, hWnd: HWND, nIndex: i32) -> u32 {
    if refused_long(ctx, hWnd, nIndex) {
        return 0;
    }
    let v = get_window_long(hWnd, nIndex);
    wndproc_out(ctx, nIndex == GWL_WNDPROC, v, true)
}

// Wine: dlls/user32/win.c GetWindowLongA (win32u get_window_long, get_winproc)
#[win32_derive::dllexport(nolock)]
pub fn GetWindowLongA(ctx: &mut Context, hWnd: HWND, nIndex: i32) -> u32 {
    if refused_long(ctx, hWnd, nIndex) {
        return 0;
    }
    let v = get_window_long(hWnd, nIndex);
    wndproc_out(ctx, nIndex == GWL_WNDPROC, v, false)
}

// Wine: dlls/user32/win.c SetWindowLongW (dlls/win32u/window.c set_window_long)
#[win32_derive::dllexport(nolock)]
pub fn SetWindowLongW(ctx: &mut Context, hWnd: HWND, nIndex: i32, dwNewLong: u32) -> u32 {
    if refused_long(ctx, hWnd, nIndex) {
        return 0;
    }
    let old = set_window_long(hWnd, nIndex, dwNewLong, true);
    wndproc_out(ctx, nIndex == GWL_WNDPROC, old, true)
}

// Wine: dlls/user32/win.c SetWindowLongA (dlls/win32u/window.c set_window_long, ansi)
#[win32_derive::dllexport(nolock)]
pub fn SetWindowLongA(ctx: &mut Context, hWnd: HWND, nIndex: i32, dwNewLong: u32) -> u32 {
    if refused_long(ctx, hWnd, nIndex) {
        return 0;
    }
    let old = set_window_long(hWnd, nIndex, dwNewLong, false);
    wndproc_out(ctx, nIndex == GWL_WNDPROC, old, false)
}

// ---- Get/SetWindowLongPtr and Get/SetClassLongPtr: only 64-bit Windows exports them (in 32-bit
// Windows they are macros for Get/SetWindowLong). GWLP_USERDATA and the extra bytes hold 8
// bytes. Handles and addresses of the guest's are below 4 GB, so those are kept in 32 bits.

/// A new value for something kept in 32 bits.
fn narrow(value: u64) -> u32 {
    if value > u64::from(u32::MAX) {
        crate::faked::faked!(
            kind: "differs",
            "user32",
            "SetWindowLongPtr/SetClassLongPtr: a handle or address above 4 GB is kept as its low 32 bits (Windows keeps all 8 bytes)"
        );
    }
    value as u32
}

/// The 8 bytes at `at`, replaced by `new` if given: what they held.
fn swap_qword(at: &mut [u8], new: Option<u64>) -> u64 {
    let mut old = [0; 8];
    for (o, b) in old.iter_mut().zip(at.iter()) {
        *o = *b;
    }
    if let Some(new) = new {
        for (b, v) in at.iter_mut().zip(new.to_le_bytes()) {
            *b = v;
        }
    }
    u64::from_le_bytes(old)
}

/// The 8 extra bytes at offset `index`, if `extra` has all of them from `from` on.
fn qword_at(extra: &mut [u8], from: usize, index: i32) -> Option<&mut [u8]> {
    let i = usize::try_from(index).ok().filter(|&i| i >= from)?;
    extra.get_mut(i..i.checked_add(8)?)
}

/// Keep the upper half of the window's GWLP_ID.
fn set_id_high(all: &mut BTreeMap<u32, u32>, hwnd: HWND, high: u32) {
    if high == 0 {
        all.remove(&hwnd.to_raw());
    } else {
        all.insert(hwnd.to_raw(), high);
    }
}

/// The desktop window's Get/SetWindowLongPtr, as recorded of Wine 12.0-rc1: nothing of it can
/// be set, it has no extra bytes, and its values are 0 but for the style (WS_POPUP, WS_VISIBLE,
/// WS_CLIPSIBLINGS, WS_CLIPCHILDREN).
fn desktop_long_ptr(index: i32, set: bool) -> u64 {
    if set {
        crate::kernel32::set_last_error(5); // ERROR_ACCESS_DENIED
        return 0;
    }
    if index >= 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_INDEX);
        return 0;
    }
    if index == GWL_STYLE { 0x9600_0000 } else { 0 }
}

/// GetWindowLongPtr, or SetWindowLongPtr of `new`: the value before the call.
fn window_long_ptr(hwnd: HWND, index: i32, new: Option<u64>, wide: bool) -> u64 {
    if hwnd.to_raw() == super::DESKTOP_HWND {
        return desktop_long_ptr(index, new.is_some());
    }
    if !is_window(hwnd.to_raw()) {
        // (Recorded: testdata/kept_x64.w64.wine.txt, HWND_BROADCAST is a wrong parameter to the
        // setter only.)
        crate::kernel32::set_last_error(if new.is_some() && hwnd.to_raw() == 0xffff {
            ERROR_INVALID_PARAMETER
        } else {
            ERROR_INVALID_WINDOW_HANDLE
        });
        return 0;
    }
    if index == GWL_USERDATA {
        return with_window(hwnd, |w| match new {
            Some(v) => std::mem::replace(&mut w.userdata, v),
            None => w.userdata,
        })
        .unwrap_or(0);
    }
    if index == GWL_ID {
        let mut st = lock();
        let Windows {
            windows, id_high, ..
        } = &mut st.windows;
        let Some(w) = windows.get_mut(&hwnd.to_raw()) else {
            return 0;
        };
        let high = id_high.get(&hwnd.to_raw()).copied().unwrap_or(0);
        let old = u64::from(high) << 32 | u64::from(w.id);
        if let Some(v) = new {
            w.id = v as u32;
            set_id_high(id_high, hwnd, (v >> 32) as u32);
        }
        return old;
    }
    if index >= 0 {
        let mut st = lock();
        let ws = &mut st.windows;
        let from = ws.private_extra.get(&hwnd.to_raw()).copied().unwrap_or(0);
        let Some(w) = ws.windows.get_mut(&hwnd.to_raw()) else {
            return 0;
        };
        let Some(at) = qword_at(&mut w.extra, from, index) else {
            crate::kernel32::set_last_error(ERROR_INVALID_INDEX);
            return 0;
        };
        return swap_qword(at, new);
    }
    u64::from(match new {
        // An unknown negative index: 0, the last error as it was (GetWindowLong's is
        // ERROR_INVALID_INDEX).
        None if !matches!(
            index,
            GWL_WNDPROC | GWL_HINSTANCE | GWL_HWNDPARENT | GWL_STYLE | GWL_EXSTYLE
        ) =>
        {
            0
        }
        None => get_window_long(hwnd, index),
        // The styles are LONGs.
        Some(v) if matches!(index, GWL_STYLE | GWL_EXSTYLE) => {
            set_window_long(hwnd, index, v as u32, wide)
        }
        Some(v) => set_window_long(hwnd, index, narrow(v), wide),
    })
}

/// A window_long_ptr result on its way to the program: a window procedure as its kind has it.
fn long_ptr_out(ctx: &Context, is_proc: bool, value: u64, wide: bool) -> u64 {
    match u32::try_from(value) {
        Ok(v) if is_proc => u64::from(wndproc_out(ctx, true, v, wide)),
        _ => value,
    }
}

// Microsoft: "GetWindowLongPtrA function"; Wine: dlls/user32/user32.spec (-arch=win64)
#[win32_derive::dllexport(nolock)]
pub fn GetWindowLongPtrA(ctx: &mut Context, hWnd: HWND, nIndex: i32) -> u64 {
    let v = window_long_ptr(hWnd, nIndex, None, false);
    long_ptr_out(ctx, nIndex == GWL_WNDPROC, v, false)
}

// Microsoft: "GetWindowLongPtrW function"
// Wine: dlls/user32/tests/win.c test_SetWindowLong
#[win32_derive::dllexport(nolock)]
pub fn GetWindowLongPtrW(ctx: &mut Context, hWnd: HWND, nIndex: i32) -> u64 {
    let v = window_long_ptr(hWnd, nIndex, None, true);
    long_ptr_out(ctx, nIndex == GWL_WNDPROC, v, true)
}

// Microsoft: "SetWindowLongPtrA function"
// Wine: dlls/user32/tests/win.c test_SetWindowLong
#[win32_derive::dllexport(nolock)]
pub fn SetWindowLongPtrA(ctx: &mut Context, hWnd: HWND, nIndex: i32, dwNewLong: u64) -> u64 {
    let old = window_long_ptr(hWnd, nIndex, Some(dwNewLong), false);
    long_ptr_out(ctx, nIndex == GWL_WNDPROC, old, false)
}

// Microsoft: "SetWindowLongPtrW function"
// Wine: dlls/user32/tests/win.c test_SetWindowLong
#[win32_derive::dllexport(nolock)]
pub fn SetWindowLongPtrW(ctx: &mut Context, hWnd: HWND, nIndex: i32, dwNewLong: u64) -> u64 {
    let old = window_long_ptr(hWnd, nIndex, Some(dwNewLong), true);
    long_ptr_out(ctx, nIndex == GWL_WNDPROC, old, true)
}

/// CallWindowProcW for code inside winapi; a program's call enters in wide.rs.
pub fn CallWindowProcW(
    ctx: &mut Context,
    lpPrevWndFunc: u32,
    hWnd: HWND,
    Msg: u32,
    wParam: u32,
    lParam: u32,
) -> u32 {
    let (w, l) = (wParam.into(), lParam.into());
    call_window_proc(ctx, lpPrevWndFunc.into(), hWnd, Msg, w, l) as u32
}

/// CallWindowProcA for code inside winapi; a program's call enters in wide.rs.
#[allow(dead_code)]
pub fn CallWindowProcA(
    ctx: &mut Context,
    lpPrevWndFunc: u32,
    hWnd: HWND,
    Msg: u32,
    wParam: u32,
    lParam: u32,
) -> u32 {
    let (w, l) = (wParam.into(), lParam.into());
    call_window_proc(ctx, lpPrevWndFunc.into(), hWnd, Msg, w, l) as u32
}

/// CallWindowProcA and W: a NULL procedure is 0, not called; so is an address above 4 GB, which
/// no procedure of ours has.
// Wine: dlls/user32/winproc.c CallWindowProcA, CallWindowProcW (win32u message.c
// init_win_proc_params: a NULL procedure is 0)
pub(super) fn call_window_proc(
    ctx: &mut Context,
    proc_: u64,
    hwnd: HWND,
    msg: u32,
    w: u64,
    l: u64,
) -> u64 {
    let Ok(at) = u32::try_from(proc_) else {
        log::warn!("CallWindowProc: no procedure at {proc_:#x}");
        return 0;
    };
    if at == 0 {
        return 0;
    }
    // DefDlgProcA or W at any address: that address's own kind runs, whatever the window's
    // (Wine: get_winproc_params finds no winproc for a raw address and converts nothing;
    // call_wndproc would pick the window's kind instead).
    if let Some(wide) = super::dialog::builtin_dlg_proc(ctx, at) {
        return super::message::in_window_proc(|| {
            super::dialog::def_dlg_proc_wide(ctx, hwnd.to_raw(), msg, w, l, wide)
        });
    }
    call_wndproc_wide(ctx, at, hwnd.to_raw(), msg, w, l)
}

#[win32_derive::dllexport(nolock)]
pub fn IsWindow(_ctx: &mut Context, hWnd: HWND) -> bool {
    // Wine: dlls/win32u/window.c is_window: any window of the session, the desktop included
    // (and the legacy host window, a window of the program).
    let found = hWnd.to_raw() == super::DESKTOP_HWND || is_window(hWnd.to_raw());
    if !found && crate::kernel32::xproc::maybe_foreign(hWnd.to_raw()) {
        crate::faked::faked!(
            kind: "differs",
            "user32",
            "IsWindow: another process's window is FALSE (only PostMessage/SendMessage/SendNotifyMessage reach other processes' windows)"
        );
    }
    found
}

/// IsWindowUnicode: whether the window's procedure takes Unicode messages; FALSE for a handle
/// that isn't a window, as Wine's.
// Wine: dlls/win32u/window.c is_window_unicode (get_window_wndproc_handle's ansi flag)
#[win32_derive::dllexport(nolock)]
pub fn IsWindowUnicode(_ctx: &mut Context, hWnd: HWND) -> bool {
    if let Some(u) = with_window(hWnd, |w| w.unicode) {
        return u;
    }
    if lock().window.is_some() && !hWnd.is_null() {
        // window.rs's single host window (no class record): its A/W isn't kept.
        crate::faked::faked!(
            "user32",
            "IsWindowUnicode on window.rs's host window: FALSE (A/W not tracked)"
        );
    }
    false
}

// Wine: dlls/win32u/window.c NtUserIsWindowVisible (every ancestor up to the desktop must
// be visible; MESSAGE_HWND is not visible, so message-only windows return FALSE).
#[win32_derive::dllexport(nolock)]
pub fn IsWindowVisible(_ctx: &mut Context, hWnd: HWND) -> bool {
    let mut cur = hWnd.to_raw();
    if cur == super::DESKTOP_HWND {
        return true;
    }
    for _ in 0..64 {
        let Some((visible, parent)) = with_window(HWND::from_raw(cur), |w| (w.visible, w.parent))
        else {
            return false;
        };
        if !visible {
            return false;
        }
        if parent == 0 || parent == super::DESKTOP_HWND {
            return true;
        }
        cur = parent;
    }
    false
}

/// ShowWindow's bookkeeping (window.rs posts the activation messages).
pub fn set_visible(hwnd: HWND, cmd: u32) -> bool {
    // (Activation is the caller's: activate.rs activate_shown.)
    let r = with_window(hwnd, |w| {
        w.style_hidden = false;
        (std::mem::replace(&mut w.visible, cmd != 0), w.style)
    });
    // Shown: its whole area is exposed, so invalidated and erased (Wine: show_window,
    // set_window_pos with SWP_SHOWWINDOW; server/window.c expose_window).
    if r.is_some_and(|(was, _)| !was) && cmd != 0 {
        super::paint::invalidate_all(hwnd.to_raw());
    } else if r.is_some_and(|(was, _)| was) && cmd == 0 {
        super::paint::expose_in_parent(hwnd.to_raw());
    }
    r.is_some_and(|(was, _)| was)
}

/// Wine: dlls/win32u/window.c get_last_active_popup (server/window.c get_window_info: the last
/// active popup if it is still a window, else the window itself); for an invalid window, the
/// handle passed (with ERROR_INVALID_WINDOW_HANDLE).
#[win32_derive::dllexport(nolock)]
pub fn GetLastActivePopup(_ctx: &mut Context, hWnd: HWND) -> HWND {
    let hwnd = hWnd.to_raw();
    if !is_window(hwnd) {
        crate::kernel32::set_last_error(ERROR_INVALID_WINDOW_HANDLE);
        return hWnd;
    }
    let last = lock().windows.last_active.get(&hwnd).copied();
    HWND::from_raw(last.filter(|&h| is_window(h)).unwrap_or(hwnd))
}

/// The host window shows the program's first top-level window. When another top-level window
/// becomes visible while that one is hidden or gone (Unreal's launcher first creates its log
/// window, hidden, then the game's viewport), the host window moves over to it: it takes the
/// new window's handle (painting and input go there) and size.
pub fn take_host_window(ctx: &mut Context, hwnd: u32) {
    // (A dialog made from its template never is: MAKING_DIALOG.)
    if super::dialog::made(hwnd) {
        return;
    }
    let mut st = lock();
    let (top_level, rect) = match st.windows.windows.get(&hwnd) {
        Some(w) => (w.style & WS_CHILD == 0, w.rect),
        None => return,
    };
    let Some(old) = st.window.as_ref().map(|h| h.hwnd.to_raw()) else {
        return;
    };
    let old_shown = st
        .windows
        .windows
        .get(&old)
        .is_some_and(|w| w.visible || w.style_hidden);
    if !top_level || old == hwnd || old_shown {
        return;
    }
    log::info!("host window: {old:#x} -> {hwnd:#x}");
    let State {
        window, windows, ..
    } = &mut *st;
    let Some(host) = window.as_mut() else {
        return;
    };
    host.hwnd = HWND::from_raw(hwnd);
    super::vulkan::frame_in(host, windows);
    let (w, h) = (
        rect.right.wrapping_sub(rect.left).max(1) as u32,
        rect.bottom.wrapping_sub(rect.top).max(1) as u32,
    );
    // The canvas: the new host's client area (or under a display mode its window's size).
    let (w, h) = super::window::canvas_size_in(host, windows, w, h);
    let (w, h) = (w.max(1), h.max(1));
    if (w, h) != (host.width, host.height) {
        host.fit(ctx, w, h);
    }
    // The host window now shows it: all of it is exposed.
    super::paint::invalidate_all_in(&mut st, hwnd);
}

// provenance: wine-informed dlls/user32/win.c IsZoomed (LGPL-2.1-or-later)
/// Wine: dlls/user32/win.c IsZoomed: WS_MAXIMIZE in the window's style.
#[win32_derive::dllexport(nolock)]
pub fn IsZoomed(_ctx: &mut Context, hWnd: HWND) -> bool {
    const WS_MAXIMIZE: u32 = 0x0100_0000;
    get_window_long(hWnd, -16) & WS_MAXIMIZE != 0
}

#[win32_derive::dllexport(nolock)]
pub fn GetWindowRect(ctx: &mut Context, hWnd: HWND, lpRect: Ptr<RECT>) -> bool {
    if hWnd.to_raw() == super::DESKTOP_HWND {
        return lpRect
            .write(&mut ctx.memory, super::desktop_rect())
            .is_some();
    }
    let Some((rect, style, parent)) = with_window(hWnd, |w| (w.rect, w.style, w.parent)) else {
        return false;
    };
    // Wine: dlls/win32u/window.c get_window_rect -> get_window_rects(COORDS_SCREEN): a child's
    // rect (kept in its parent's client coordinates) moved by the parent's client origin on the
    // screen (issue 1697: GetWindowRect + ScreenToClient(parent) gives back its position).
    let rect = match (style & WS_CHILD != 0)
        .then(|| client_offset(parent))
        .flatten()
    {
        Some((dx, dy)) => RECT {
            left: rect.left.wrapping_add(dx),
            top: rect.top.wrapping_add(dy),
            right: rect.right.wrapping_add(dx),
            bottom: rect.bottom.wrapping_add(dy),
        },
        None => rect,
    };
    lpRect.write(&mut ctx.memory, rect).is_some()
}

/// Wine: dlls/win32u/window.c NtUserGetWindowPlacement (get_window_placement).
/// GetWindowPlacement: shown normally, at its rect (WINDOWPLACEMENT, 44 bytes).
#[win32_derive::dllexport(nolock)]
pub fn GetWindowPlacement(ctx: &mut Context, hWnd: HWND, lpwndpl: u32) -> bool {
    let Some(rect) = with_window(hWnd, |w| w.rect) else {
        return false;
    };
    // (Wine's get_window_placement stores through the pointer: NULL or one past the guest
    // memory faults on Windows; FALSE with ERROR_NOACCESS here, issue 1022.)
    // WINDOWPLACEMENT: length 44, flags 0, showCmd, ptMinPosition, ptMaxPosition,
    // rcNormalPosition. A window never minimized: SW_SHOWNORMAL, points 0, its rect. One that
    // has been keeps its minimized place (max -1,-1), and while minimized is
    // SW_SHOWMINIMIZED with the rect it will restore to.
    let kept = lock().windows.iconic.get(&hWnd.to_raw()).copied();
    let minimized = with_window(hWnd, |w| w.style & 0x2000_0000 != 0) == Some(true);
    let (show, (min_x, min_y), max, normal) = match kept {
        Some(k) => (
            if minimized { 2 } else { 1 },
            k.min_pos,
            -1,
            if minimized { k.normal } else { rect },
        ),
        None => (1, (0, 0), 0, rect),
    };
    let words: [i32; 11] = [
        44,
        0,
        show,
        min_x,
        min_y,
        max,
        max,
        normal.left,
        normal.top,
        normal.right,
        normal.bottom,
    ];
    let wp: Vec<u8> = words.iter().flat_map(|v| v.to_le_bytes()).collect();
    if !crate::guest::write_user(&mut ctx.memory, lpwndpl, &wp) {
        crate::guest::bad_pointer("GetWindowPlacement", lpwndpl);
        return false;
    }
    true
}

/// MoveWindow/SetWindowPos bookkeeping.
pub fn set_rect(hwnd: HWND, rect: RECT) {
    with_window(hwnd, |w| w.rect = rect);
}

/// The program's top-level windows (no WS_CHILD, excluding MESSAGE_HWND and message-only
/// windows), and the legacy host window: where a broadcast (HWND_BROADCAST) goes, in handle order.
pub(crate) fn top_level_windows() -> Vec<u32> {
    let st = lock();
    let mut out: Vec<u32> = st
        .windows
        .windows
        .iter()
        .filter(|(h, w)| **h != MESSAGE_HWND && w.parent == 0 && w.style & WS_CHILD == 0)
        .map(|(&h, _)| h)
        .collect();
    if let Some(h) = legacy_host_window_in(&st) {
        out.insert(0, h);
    }
    out
}

/// The windows of the table a broadcast (HWND_BROADCAST, HWND_TOPMOST) reaches, in handle order:
/// all but children without WS_POPUP (Microsoft's PostMessage page; Wine's msg.c
/// test_broadcast) and message-only windows (Microsoft's Window Features page).
pub(super) fn broadcast_windows() -> Vec<u32> {
    lock()
        .windows
        .windows
        .iter()
        .filter(|(h, w)| {
            **h != MESSAGE_HWND
                && **h != super::DESKTOP_HWND
                && w.parent != MESSAGE_HWND
                && w.style & (WS_CHILD | WS_POPUP) != WS_CHILD
        })
        .map(|(&h, _)| h)
        .collect()
}

/// Set and clear bits of a table window's extended style (the legacy host window keeps none).
pub(crate) fn update_ex_style(hwnd: u32, set: u32, clear: u32) {
    with_window(HWND::from_raw(hwnd), |w| {
        w.ex_style = (w.ex_style & !clear) | set
    });
}

/// A known window's procedure (GetWindowLongPtr(GWLP_WNDPROC)); None for a window user32 doesn't
/// keep (window.rs's single host window without THESEUS_CLASS_WINDOWS).
pub(crate) fn window_proc(hwnd: u32) -> Option<u32> {
    with_window(HWND::from_raw(hwnd), |w| w.wndproc)
}

/// Replace a known window's procedure, returning the old one, without changing whether it is a
/// W procedure (IsWindowUnicode): Wine's wined3d_register_window and restore_wndproc subclass
/// with SetWindowLongPtrW or A as the window already is (dlls/wined3d/wined3d_main.c).
pub(crate) fn replace_window_proc(hwnd: u32, wndproc: u32) -> Option<u32> {
    with_window(HWND::from_raw(hwnd), |w| {
        std::mem::replace(&mut w.wndproc, wndproc)
    })
}

/// A known window's rect (None for an unknown hWnd).
pub fn get_rect(hwnd: HWND) -> Option<RECT> {
    with_window(hwnd, |w| w.rect)
}

// ---- the non-client frame (issue 1337)

const WS_BORDER: u32 = 0x0080_0000;
const WS_DLGFRAME: u32 = 0x0040_0000;
const WS_CAPTION: u32 = 0x00c0_0000;
const WS_THICKFRAME: u32 = 0x0004_0000;
const WS_VSCROLL: u32 = 0x0020_0000;
const WS_HSCROLL: u32 = 0x0010_0000;
const WS_EX_DLGMODALFRAME: u32 = 0x1;
const WS_EX_TOOLWINDOW: u32 = 0x80;
const WS_EX_CLIENTEDGE: u32 = 0x200;
const WS_EX_STATICEDGE: u32 = 0x2_0000;
const WS_EX_LEFTSCROLLBAR: u32 = 0x4000;
const WS_CLIPSIBLINGS: u32 = 0x0400_0000;
const WS_EX_WINDOWEDGE: u32 = 0x100;

/// WS_EX_WINDOWEDGE follows the other styles: set with WS_EX_DLGMODALFRAME, or WS_DLGFRAME or
/// WS_THICKFRAME without WS_EX_STATICEDGE; cleared otherwise.
// Wine: dlls/win32u/window.c fix_exstyle.
fn fix_exstyle(style: u32, ex_style: u32) -> u32 {
    if ex_style & WS_EX_DLGMODALFRAME != 0
        || (ex_style & WS_EX_STATICEDGE == 0 && style & (WS_DLGFRAME | WS_THICKFRAME) != 0)
    {
        ex_style | WS_EX_WINDOWEDGE
    } else {
        ex_style & !WS_EX_WINDOWEDGE
    }
}

// provenance: wine-port dlls/win32u/window.c get_min_max_info (lines 4591-4676) (LGPL-2.1-or-later)
/// A window's MINMAXINFO as WM_GETMINMAXINFO leaves it (ptReserved, ptMaxSize, ptMaxPosition,
/// ptMinTrackSize, ptMaxTrackSize): the defaults, then the message on the guest stack.
// Wine: dlls/win32u/window.c get_min_max_info (ptMaxSize its parent's client area grown by the
// frame; the min track SM_CXMINTRACK/SM_CYMINTRACK for a bordered window that isn't a tool
// window, else twice the frame; the max track SM_CXMAXTRACK/SM_CYMAXTRACK, then at least the
// min track). The work area is the screen here, so Wine's adaptation of ptMaxSize and
// ptMaxPosition to the monitor's maximized rect changes nothing.
pub(crate) fn min_max_info(ctx: &mut Context, hwnd: u32) -> [i32; 10] {
    use super::misc::system_metric as m;
    const WM_GETMINMAXINFO: u32 = 0x0024;
    let Some((style, ex_style, id, parent, rect)) = with_window(HWND::from_raw(hwnd), |w| {
        (w.style, w.ex_style, w.id, w.parent, w.rect)
    }) else {
        return [0; 10];
    };
    let adjusted = if style & WS_CAPTION == WS_CAPTION {
        style & !WS_BORDER
    } else {
        style
    };
    let (pw, ph) = if parent == 0 {
        (m(0), m(1)) // the desktop: SM_CXSCREEN x SM_CYSCREEN
    } else {
        client_size(parent).unwrap_or((m(0), m(1)))
    };
    let menu = style & WS_POPUP != 0 && id != 0;
    let rc = adjust_window_rect(
        RECT {
            left: 0,
            top: 0,
            right: pw,
            bottom: ph,
        },
        adjusted,
        menu,
        ex_style,
    );
    let (xinc, yinc) = (rc.left.wrapping_neg(), rc.top.wrapping_neg());
    let (min_x, min_y) =
        if style & (WS_DLGFRAME | WS_BORDER) != 0 && ex_style & WS_EX_TOOLWINDOW == 0 {
            (m(34), m(35)) // SM_CXMINTRACK, SM_CYMINTRACK
        } else {
            (xinc.wrapping_mul(2), yinc.wrapping_mul(2))
        };
    let info = [
        rect.left,
        rect.top,
        rc.right.wrapping_sub(rc.left),
        rc.bottom.wrapping_sub(rc.top),
        xinc.wrapping_neg(),
        yinc.wrapping_neg(),
        min_x,
        min_y,
        m(59), // SM_CXMAXTRACK
        m(60), // SM_CYMAXTRACK
    ];
    let saved_esp = ctx.cpu.regs.esp;
    let at = saved_esp.wrapping_sub(0x40) & !0xf;
    ctx.cpu.regs.esp = at;
    ctx.memory.write(at, info);
    send_message(ctx, hwnd, WM_GETMINMAXINFO, 0, at);
    let info: [i32; 10] = ctx.memory.read(at);
    ctx.cpu.regs.esp = saved_esp;
    // ptMaxTrackSize is at least ptMinTrackSize.
    let [a, b, c, d, e, f, min_x, min_y, max_x, max_y] = info;
    [
        a,
        b,
        c,
        d,
        e,
        f,
        min_x,
        min_y,
        max_x.max(min_x),
        max_y.max(min_y),
    ]
}

/// Grow a client rect to its window's rect: the frame, caption, menu bar and client edge the
/// style has. The sizes are GetSystemMetrics' (SPI_GETNONCLIENTMETRICS' iBorderWidth is the
/// thick frame's extra border, SM_CXFRAME less SM_CXDLGFRAME; SM_CYCAPTION, SM_CYSMCAPTION
/// and SM_CYMENU are iCaptionHeight, iSmCaptionHeight and iMenuHeight plus one).
// Wine: dlls/win32u/defwnd.c adjust_window_rect (the same rules: outer frame, resize border,
// the other border, caption, menu, client edge).
pub(crate) fn adjust_window_rect(rect: RECT, style: u32, menu: bool, ex_style: u32) -> RECT {
    use super::misc::system_metric as m;
    let mut adjust: i32 = 0;
    if ex_style & (WS_EX_STATICEDGE | WS_EX_DLGMODALFRAME) == WS_EX_STATICEDGE {
        adjust = 1;
    } else if ex_style & WS_EX_DLGMODALFRAME != 0 || style & (WS_THICKFRAME | WS_DLGFRAME) != 0 {
        adjust = 2;
    }
    if style & WS_THICKFRAME != 0 {
        adjust = adjust.wrapping_add(m(32).wrapping_sub(m(7))); // SM_CXFRAME - SM_CXDLGFRAME: iBorderWidth
    }
    if style & (WS_BORDER | WS_DLGFRAME) != 0 || ex_style & WS_EX_DLGMODALFRAME != 0 {
        adjust = adjust.wrapping_add(1);
    }
    let mut r = RECT {
        left: rect.left.wrapping_sub(adjust),
        top: rect.top.wrapping_sub(adjust),
        right: rect.right.wrapping_add(adjust),
        bottom: rect.bottom.wrapping_add(adjust),
    };
    if style & WS_CAPTION == WS_CAPTION {
        // SM_CYSMCAPTION for a tool window, else SM_CYCAPTION
        let caption = if ex_style & WS_EX_TOOLWINDOW != 0 {
            m(51)
        } else {
            m(4)
        };
        r.top = r.top.wrapping_sub(caption);
    }
    if menu {
        r.top = r.top.wrapping_sub(m(15)); // SM_CYMENU
    }
    if ex_style & WS_EX_CLIENTEDGE != 0 {
        let (cx, cy) = (m(45), m(46)); // SM_CXEDGE, SM_CYEDGE
        r = RECT {
            left: r.left.wrapping_sub(cx),
            top: r.top.wrapping_sub(cy),
            right: r.right.wrapping_add(cx),
            bottom: r.bottom.wrapping_add(cy),
        };
    }
    r
}

/// DefWindowProc's WM_NCCALCSIZE: a window rect (in its parent's coordinates) less the frame of
/// `hwnd`'s style, menu bar, client edge and scroll bars, which is its client rect there. A
/// minimized window's client area is empty. The menu bar is one line (SM_CYMENU).
// Wine: dlls/win32u/defwnd.c handle_nc_calc_size (get_menu_bar_height lays the menu out; one
// line of SM_CYMENU here).
pub(crate) fn nc_calc_size(hwnd: u32, win_rect: RECT) -> RECT {
    use super::misc::system_metric as m;
    const WS_MINIMIZE: u32 = 0x2000_0000;
    let Some((style, ex_style, id)) =
        with_window(HWND::from_raw(hwnd), |w| (w.style, w.ex_style, w.id))
    else {
        return win_rect;
    };
    let mut r = win_rect;
    if style & WS_MINIMIZE != 0 {
        r.right = r.left;
        r.bottom = r.top;
        return r;
    }
    let frame = adjust_window_rect(RECT::default(), style, false, ex_style & !WS_EX_CLIENTEDGE);
    r.left = r.left.wrapping_sub(frame.left);
    r.top = r.top.wrapping_sub(frame.top);
    r.right = r.right.wrapping_sub(frame.right);
    r.bottom = r.bottom.wrapping_sub(frame.bottom);
    // A top-level window's menu (its id field holds the HMENU).
    if style & (WS_CHILD | WS_POPUP) != WS_CHILD && id != 0 {
        r.top = r.top.wrapping_add(m(15)); // SM_CYMENU
    }
    if ex_style & WS_EX_CLIENTEDGE != 0 {
        let (cx, cy) = (m(45), m(46));
        if r.right.wrapping_sub(r.left) > cx.wrapping_mul(2)
            && r.bottom.wrapping_sub(r.top) > cy.wrapping_mul(2)
        {
            r = RECT {
                left: r.left.wrapping_add(cx),
                top: r.top.wrapping_add(cy),
                right: r.right.wrapping_sub(cx),
                bottom: r.bottom.wrapping_sub(cy),
            };
        }
    }
    if style & WS_VSCROLL != 0 && r.right.wrapping_sub(r.left) >= m(2) {
        if ex_style & WS_EX_LEFTSCROLLBAR != 0 {
            r.left = r.left.wrapping_add(m(2)); // SM_CXVSCROLL
        } else {
            r.right = r.right.wrapping_sub(m(2));
        }
    }
    if style & WS_HSCROLL != 0 && r.bottom.wrapping_sub(r.top) > m(3) {
        r.bottom = r.bottom.wrapping_sub(m(3)); // SM_CYHSCROLL
    }
    if r.top > r.bottom {
        r.bottom = r.top;
    }
    if r.left > r.right {
        r.right = r.left;
    }
    r
}

/// Recompute `hwnd`'s client area from its window rect and current style (what Windows does
/// with WM_NCCALCSIZE at creation and on a SetWindowPos that sizes the window or has
/// SWP_FRAMECHANGED; Wine: dlls/win32u/window.c calc_ncsize). WM_NCCALCSIZE isn't sent to the
/// window procedure: the client area is DefWindowProc's (faked).
pub(crate) fn recalc_client(hwnd: u32) {
    let Some(rect) = get_rect(HWND::from_raw(hwnd)) else {
        return;
    };
    crate::faked::faked!(
        "user32",
        "WM_NCCALCSIZE isn't sent to the window procedure: the client area is DefWindowProc's (the style's frame)"
    );
    let c = nc_calc_size(hwnd, rect);
    // Kept relative to the window's top-left corner, so a move keeps it.
    let rel = RECT {
        left: c.left.wrapping_sub(rect.left),
        top: c.top.wrapping_sub(rect.top),
        right: c.right.wrapping_sub(rect.left),
        bottom: c.bottom.wrapping_sub(rect.top),
    };
    lock().windows.client.insert(hwnd, rel);
}

/// A known window's client rect in its parent's coordinates (caller holds `user32::lock()`).
pub(crate) fn client_rect_in_parent_in(ws: &Windows, hwnd: u32) -> Option<RECT> {
    let rect = ws.windows.get(&hwnd)?.rect;
    let rel = ws.client.get(&hwnd).copied();
    Some(match rel {
        Some(c) => RECT {
            left: rect.left.wrapping_add(c.left),
            top: rect.top.wrapping_add(c.top),
            right: rect.left.wrapping_add(c.right),
            bottom: rect.top.wrapping_add(c.bottom),
        },
        None => rect,
    })
}

/// A known window's client rect in its parent's coordinates: its window rect less the frame
/// computed when it was last sized (recalc_client), the whole window for one never computed.
pub(crate) fn client_rect_in_parent(hwnd: u32) -> Option<RECT> {
    client_rect_in_parent_in(&lock().windows, hwnd)
}

/// A known window's client size (width, height), never negative (caller holds `user32::lock()`).
pub(crate) fn client_size_in(ws: &Windows, hwnd: u32) -> Option<(i32, i32)> {
    let c = client_rect_in_parent_in(ws, hwnd)?;
    Some((
        c.right.wrapping_sub(c.left).max(0),
        c.bottom.wrapping_sub(c.top).max(0),
    ))
}

/// A known window's client size (width, height), never negative.
pub(crate) fn client_size(hwnd: u32) -> Option<(i32, i32)> {
    client_size_in(&lock().windows, hwnd)
}

/// Whether the window AdjustWindowRect(Ex) sizes is (or will be) the legacy host window: a
/// class was registered by the legacy RegisterClass path (no class windows: Red Alert,
/// StarCraft), and the host window is not a table window (or there is none yet).
fn legacy_host_frameless() -> bool {
    let st = lock();
    if !st.windows.legacy_class {
        return false;
    }
    let host = st.window.as_ref().map(|w| w.hwnd.to_raw());
    host.is_none_or(|h| !st.windows.windows.contains_key(&h))
}

/// AdjustWindowRect(Ex)'s rect at `p`, grown by the frame (adjust_window_rect). A bad pointer:
/// FALSE (Windows faults).
fn adjust_guest_rect(ctx: &mut Context, p: u32, style: u32, menu: bool, ex_style: u32) -> bool {
    let ptr = Ptr::<RECT>::new(p);
    let Some(rect) = ptr.read(&ctx.memory).filter(|_| p != 0) else {
        crate::guest::bad_pointer("AdjustWindowRectEx", p);
        return false;
    };
    if legacy_host_frameless() {
        // The legacy RegisterClass host window has no frame (its client area is the whole
        // window, canvas and GetClientRect): the rect a program sizes that window from is its
        // client rect, unchanged (review r1 (2)).
        crate::faked::faked!(
            kind: "differs",
            "user32",
            "AdjustWindowRect(Ex): the rect is unchanged for the legacy RegisterClass host window, which has no frame (Wine grows it by the frame)"
        );
        return true;
    }
    ptr.write(
        &mut ctx.memory,
        adjust_window_rect(rect, style, menu, ex_style),
    )
    .is_some()
}

/// Wine: dlls/user32/sysparams.c AdjustWindowRect -> NtUserAdjustWindowRect(rect, style, menu,
/// 0) -> dlls/win32u/defwnd.c adjust_window_rect.
#[win32_derive::dllexport(nolock)]
pub fn AdjustWindowRect(ctx: &mut Context, lpRect: u32, dwStyle: u32, bMenu: bool) -> bool {
    adjust_guest_rect(ctx, lpRect, dwStyle, bMenu, 0)
}

/// Wine: dlls/user32/sysparams.c AdjustWindowRectEx -> dlls/win32u/defwnd.c adjust_window_rect.
#[win32_derive::dllexport(nolock)]
pub fn AdjustWindowRectEx(
    ctx: &mut Context,
    lpRect: u32,
    dwStyle: u32,
    bMenu: bool,
    dwExStyle: u32,
) -> bool {
    adjust_guest_rect(ctx, lpRect, dwStyle, bMenu, dwExStyle)
}

/// Wine: dlls/win32u/input.c NtUserSetActiveWindow (activate.rs set_active): the previous
/// active window of the calling thread; 0 for an invalid window (ERROR_INVALID_WINDOW_HANDLE).
#[win32_derive::dllexport(nolock)]
pub fn SetActiveWindow(ctx: &mut Context, hWnd: HWND) -> HWND {
    HWND::from_raw(super::activate::set_active(ctx, hWnd.to_raw()))
}

/// Wine: dlls/win32u/input.c NtUserSetForegroundWindow (activate.rs set_foreground_window):
/// FALSE with ERROR_INVALID_WINDOW_HANDLE for a handle that isn't a window.
#[win32_derive::dllexport(nolock)]
pub fn SetForegroundWindow(ctx: &mut Context, hWnd: HWND) -> bool {
    super::activate::set_foreground_window(ctx, hWnd.to_raw(), false, false)
}

/// Wine: dlls/user32/message.c RegisterWindowMessageW (win32u NtUserRegisterWindowMessage).
#[win32_derive::dllexport(nolock)]
pub fn RegisterWindowMessageW(ctx: &mut Context, lpString: Ptr<u16>) -> u32 {
    // (NULL or unreadable: empty, ERROR_INVALID_NAME as ""; issue 1022.)
    let name = name_text(ctx, lpString.addr, true);
    register_window_message(name)
}

// Wine: dlls/user32/message.c RegisterWindowMessageA (win32u NtUserRegisterWindowMessage)
#[win32_derive::dllexport(nolock)]
pub fn RegisterWindowMessageA(ctx: &mut Context, lpString: Ptr<u8>) -> u32 {
    // (Wine converts NULL to an empty string first: ERROR_INVALID_NAME, as "".)
    let name = if lpString.addr == 0 {
        String::new()
    } else {
        name_text(ctx, lpString.addr, false)
    };
    register_window_message(name)
}

fn register_window_message(name: String) -> u32 {
    user_atom(&name).map_or(0, u32::from)
}

/// Wine's builtin classes with string names (dlls/win32u/class.c builtin_classes, registered at
/// start-up by register_builtins): the first atoms of the user atom table.
const BUILTIN_CLASS_ATOMS: &[&str] = &[
    "ScrollBar",
    "Message",
    "Button",
    "ComboBox",
    "ComboLBox",
    "Edit",
    "ListBox",
    "MDIClient",
    "Static",
    "IME",
];

/// The user atom table (class names, window messages, clipboard formats): the atom for `name`,
/// added if new, compared without case; string atoms from 0xc000. "#<n>" is the integer atom n.
/// Wine: dlls/win32u/class.c NtUserRegisterWindowMessage (is_integral_atom, then the server's
/// add_user_atom, server/atom.c: MIN_STR_ATOM 0xc000): an empty name is 0 with
/// ERROR_INVALID_NAME (STATUS_OBJECT_NAME_INVALID), an integer atom of 0 or >= 0xc000 or a name
/// longer than 255 characters 0 with ERROR_INVALID_PARAMETER.
pub fn user_atom(name: &str) -> Option<u16> {
    const ERROR_INVALID_NAME: u32 = 123;
    const MAX_ATOM_LEN: usize = 255;
    if name.is_empty() {
        crate::kernel32::set_last_error(ERROR_INVALID_NAME);
        return None;
    }
    if let Some(digits) = name.strip_prefix('#') {
        if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
            let n = digits.parse::<u32>().unwrap_or(u32::MAX);
            if n == 0 || n >= 0xc000 {
                crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
                return None;
            }
            return Some(n as u16);
        }
    }
    if name.chars().count() > MAX_ATOM_LEN {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return None;
    }
    let mut st = lock();
    let ws = &mut st.windows;
    if ws.atoms.is_empty() {
        ws.atoms = BUILTIN_CLASS_ATOMS.iter().map(|s| s.to_string()).collect();
    }
    let i = match ws.atoms.iter().position(|a| a.eq_ignore_ascii_case(name)) {
        Some(i) => i,
        None if ws.atoms.len() < 0x3fff => {
            ws.atoms.push(name.to_string());
            ws.atoms.len().saturating_sub(1)
        }
        None => {
            const ERROR_NOT_ENOUGH_MEMORY: u32 = 8;
            drop(st);
            crate::kernel32::set_last_error(ERROR_NOT_ENOUGH_MEMORY);
            return None;
        }
    };
    Some(0xc000 | i as u16) // (i < 0x3fff)
}

/// Look up the name of a user atom in `0xc000..=0xffff` (Wine: server/atom.c get_atom_information).
pub(crate) fn user_atom_name(atom: u32) -> Option<String> {
    if !(0xc000..=0xffff).contains(&atom) {
        return None;
    }
    let idx = atom.saturating_sub(0xc000) as usize;
    let st = lock();
    let ws = &st.windows;
    if ws.atoms.is_empty() {
        return BUILTIN_CLASS_ATOMS.get(idx).map(|s| (*s).to_string());
    }
    ws.atoms.get(idx).cloned()
}

/// A property name argument: an atom (below 0x10000) or a string, which names the property by
/// its global atom (Wine: server/window.c set_property/get_property: a string name is added to,
/// or looked up in, the global atom table; win32u tests win32u.c test_window_props: a
/// property set by GlobalAddAtom's atom is found by its name). With `add`, a new name is added;
/// else None for a name no atom has (no property can have it).
fn prop_key(ctx: &Context, hwnd: HWND, name: u32, wide: bool, add: bool) -> Option<(u32, u16)> {
    let atom = match class_key(ctx, name, wide) {
        Ok(atom) => atom,
        Err(_) => {
            // (class_key lowercases; atoms compare without case anyway.)
            let s = name_text(ctx, name, wide);
            // A property the window already has keeps its one reference to the name's global
            // atom (server/window.c set_property: the atom is added for a new property only).
            let existing = crate::kernel32::find_global_atom(&s)
                .filter(|&a| lock().windows.props.contains_key(&(hwnd.to_raw(), a)));
            match existing {
                Some(a) => a,
                None if add => crate::kernel32::add_global_atom(&s)?,
                None => crate::kernel32::find_global_atom(&s)?,
            }
        }
    };
    Some((hwnd.to_raw(), atom))
}

/// Wine: dlls/win32u/property.c NtUserSetProp (server set_window_property): FALSE with
/// ERROR_INVALID_WINDOW_HANDLE for an invalid window. `data` is a handle: all 64 bits of a
/// 64-bit program's are kept.
pub(crate) fn set_prop(ctx: &Context, hwnd: HWND, name: u32, data: u64, wide: bool) -> bool {
    if !is_window(hwnd.to_raw()) {
        crate::kernel32::set_last_error(ERROR_INVALID_WINDOW_HANDLE);
        return false;
    }
    let Some(key) = prop_key(ctx, hwnd, name, wide, true) else {
        return false;
    };
    let mut st = lock();
    st.windows.props.insert(key, data as u32);
    let high = (data >> 32) as u32;
    if high == 0 {
        st.windows.props_high.remove(&key);
    } else {
        st.windows.props_high.insert(key, high);
    }
    true
}

pub(crate) fn get_prop(ctx: &Context, hwnd: HWND, name: u32, wide: bool) -> u64 {
    let Some(key) = prop_key(ctx, hwnd, name, wide, false) else {
        return 0;
    };
    let st = lock();
    let Some(&low) = st.windows.props.get(&key) else {
        return 0;
    };
    let high = st.windows.props_high.get(&key).copied().unwrap_or(0);
    u64::from(high) << 32 | u64::from(low)
}

pub(crate) fn remove_prop(ctx: &Context, hwnd: HWND, name: u32, wide: bool) -> u64 {
    let Some(key) = prop_key(ctx, hwnd, name, wide, false) else {
        return 0;
    };
    let mut st = lock();
    let high = st.windows.props_high.remove(&key).unwrap_or(0);
    let Some(low) = st.windows.props.remove(&key) else {
        return 0;
    };
    u64::from(high) << 32 | u64::from(low)
}

// The property functions for code inside winapi; a program's calls enter in wide.rs.
#[allow(dead_code)]
pub fn SetPropA(ctx: &mut Context, hWnd: HWND, lpString: u32, hData: u32) -> bool {
    set_prop(ctx, hWnd, lpString, hData.into(), false)
}

#[allow(dead_code)]
pub fn SetPropW(ctx: &mut Context, hWnd: HWND, lpString: u32, hData: u32) -> bool {
    set_prop(ctx, hWnd, lpString, hData.into(), true)
}

#[allow(dead_code)]
pub fn GetPropA(ctx: &mut Context, hWnd: HWND, lpString: u32) -> u32 {
    get_prop(ctx, hWnd, lpString, false) as u32
}

#[allow(dead_code)]
pub fn GetPropW(ctx: &mut Context, hWnd: HWND, lpString: u32) -> u32 {
    get_prop(ctx, hWnd, lpString, true) as u32
}

#[allow(dead_code)]
pub fn RemovePropA(ctx: &mut Context, hWnd: HWND, lpString: u32) -> u32 {
    remove_prop(ctx, hWnd, lpString, false) as u32
}

#[allow(dead_code)]
pub fn RemovePropW(ctx: &mut Context, hWnd: HWND, lpString: u32) -> u32 {
    remove_prop(ctx, hWnd, lpString, true) as u32
}

// Wine: dlls/user32/win.c IsWindowEnabled
#[win32_derive::dllexport(nolock)]
pub fn IsWindowEnabled(_ctx: &mut Context, hWnd: HWND) -> bool {
    const WS_DISABLED: u32 = 0x0800_0000;
    with_window(hWnd, |w| w.style & WS_DISABLED == 0).unwrap_or(false)
}

/// Wine: dlls/user32/win.c IsIconic: WS_MINIMIZE in the window's style (issue 1032: always
/// FALSE). Windows aren't minimized here unless created or styled so.
/// ShowWindow's effect on WS_MINIMIZE/WS_MAXIMIZE (Wine: dlls/win32u/window.c show_window ->
/// NtUserMinMaximize): the minimizing commands set WS_MINIMIZE, SW_SHOWMAXIMIZED sets
/// WS_MAXIMIZE (and clears WS_MINIMIZE), SW_SHOWNORMAL, SW_RESTORE and SW_SHOWDEFAULT restore
/// (clear both: a minimized window that was maximized comes back normal here, faked); the
/// other commands keep them. (The window's rect isn't changed: no iconic size here.)
pub(crate) fn min_max_for_show(hwnd: HWND, cmd: u32) {
    const WS_MINIMIZE: u32 = 0x2000_0000;
    const WS_MAXIMIZE: u32 = 0x0100_0000;
    let (set, clear) = match cmd {
        2 | 6 | 7 | 11 => (WS_MINIMIZE, 0), // SHOWMINIMIZED, MINIMIZE, SHOWMINNOACTIVE, FORCEMINIMIZE
        3 => (WS_MAXIMIZE, WS_MINIMIZE),    // SW_SHOWMAXIMIZED
        // SHOWNORMAL, SHOWNOACTIVATE, RESTORE, SHOWDEFAULT (Wine: dlls/win32u/window.c
        // window_min_maximize: SW_SHOWNOACTIVATE falls through to SW_RESTORE).
        1 | 4 | 9 | 10 => (0, WS_MINIMIZE | WS_MAXIMIZE),
        _ => return,
    };
    with_window(hwnd, |w| w.style = (w.style & !clear) | set);
}

/// Wine: dlls/user32/win.c IsIconic (WS_MINIMIZE in the style; min_max_for_show keeps it).
#[win32_derive::dllexport(nolock)]
pub fn IsIconic(_ctx: &mut Context, hWnd: HWND) -> bool {
    const WS_MINIMIZE: u32 = 0x2000_0000;
    get_window_long(hWnd, -16) & WS_MINIMIZE != 0
}

/// SendMessageTimeout: a window of this thread gets the call at once (the timeout doesn't
/// apply); another thread's is waited for at most `uTimeout` ms (0 and INFINITE: no limit),
/// not at all when SMTO_ABORTIFHUNG finds its thread hung (sent.rs). TRUE with the result
/// stored, FALSE (result not stored) on a timeout (ERROR_TIMEOUT), a thread that ended, or no
/// such window. Wine: dlls/win32u/message.c send_client_message -> process_message;
/// put_message_in_queue (timeout 0 or INFINITE is none, a negative one 0); SMTO_NORMAL,
/// SMTO_BLOCK, SMTO_ABORTIFHUNG are honoured; SMTO_NOTIMEOUTIFNOTHUNG and
/// SMTO_ERRORONEXIT are ignored, as Wine does.
#[allow(clippy::too_many_arguments)]
pub(super) fn send_message_timeout_kind(
    ctx: &mut Context,
    hWnd: HWND,
    msg: u32,
    w: u64,
    l: u64,
    flags: u32,
    timeout: u32,
    result: u32,
    wide: bool,
) -> u32 {
    let timeout = match timeout {
        0 | u32::MAX => None,
        t => Some((t as i32).max(0) as u32),
    };
    if super::message::is_broadcast(hWnd.to_raw()) {
        // Each window a broadcast reaches, in turn and with the whole timeout; nonzero however
        // each answers (Microsoft's SendMessageTimeout page), and 1 is stored at lpdwResult
        // (recorded: testdata/user32_clip_release.wine.txt).
        if super::message::broadcastable(msg) {
            for h in broadcast_windows() {
                // (One sent to before may have destroyed it.)
                if is_window(h) {
                    send_kind(wide, || {
                        send_message_timeout_wide(ctx, h, msg, w, l, flags, timeout)
                    });
                }
            }
        }
        if result != 0 {
            crate::guest::write_ptr(ctx, result, 1);
        }
        return 1;
    }
    if !lock().windows.windows.contains_key(&hWnd.to_raw()) {
        // 0 is stored at lpdwResult (recorded: testdata/user32_64_values*.wine.txt,
        // "timeout.destroyed").
        if result != 0 {
            crate::guest::write_ptr(ctx, result, 0);
        }
        crate::kernel32::set_last_error(1400); // ERROR_INVALID_WINDOW_HANDLE
        return 0;
    }
    let r = send_kind(wide, || {
        send_message_timeout_wide(ctx, hWnd.to_raw(), msg, w, l, flags, timeout)
    });
    let Some(r) = r else {
        return 0;
    };
    // (lpdwResult is a DWORD_PTR: the program's pointer size.)
    if result != 0 {
        crate::guest::write_ptr(ctx, result, r);
    }
    1
}

// The program's calls of SendMessageTimeout enter in wide.rs; what follows is for code inside
// winapi.

#[allow(dead_code, clippy::too_many_arguments)]
pub fn SendMessageTimeoutW(
    ctx: &mut Context,
    hWnd: HWND,
    Msg: u32,
    wParam: u32,
    lParam: u32,
    fuFlags: u32,
    uTimeout: u32,
    lpdwResult: u32,
) -> u32 {
    let (w, l) = (wParam.into(), lParam.into());
    send_message_timeout_kind(ctx, hWnd, Msg, w, l, fuFlags, uTimeout, lpdwResult, true)
}

#[allow(dead_code, clippy::too_many_arguments)]
pub fn SendMessageTimeoutA(
    ctx: &mut Context,
    hWnd: HWND,
    Msg: u32,
    wParam: u32,
    lParam: u32,
    fuFlags: u32,
    uTimeout: u32,
    lpdwResult: u32,
) -> u32 {
    let (w, l) = (wParam.into(), lParam.into());
    send_message_timeout_kind(ctx, hWnd, Msg, w, l, fuFlags, uTimeout, lpdwResult, false)
}

/// FindWindow(Ex): the program's own windows under `parent` (0: the top-level ones) after
/// `after`, of the class (an atom or a name; 0: any) and title (0: any; compared without case).
/// Wine: dlls/win32u/window.c NtUserFindWindowEx (an empty class name is NULL, a class no
/// window has finds none). Other programs' windows don't exist here (faked). Issue 1031: it
/// found nothing, the program's own windows included.
pub(crate) fn find_window(
    ctx: &Context,
    parent: u32,
    after: u32,
    class: u32,
    title: u32,
    wide: bool,
) -> HWND {
    crate::faked::faked!(
        "user32",
        "FindWindow: only the program's own windows exist, no other program's"
    );
    let atom = if class == 0 {
        None
    } else {
        let key = class_key(ctx, class, wide);
        if matches!(&key, Err(name) if name.is_empty()) {
            return HWND::null();
        }
        // (The name's atom: windows of any class of that name match, as Wine's find_window
        // compares class atoms.)
        let st = lock();
        match find_class_registered_in(&st.windows, &key, None)
            .and_then(|id| class_by_id(&st.windows, id))
        {
            Some(c) => Some(c.atom),
            None => return HWND::null(),
        }
    };
    let title: Option<Vec<u16>> =
        (title != 0).then(|| name_text(ctx, title, wide).encode_utf16().collect());
    // Wine: dlls/win32u/window.c find_window: the parent's children in z-order, top first;
    // with hWndChildAfter, those after it, and NULL when it isn't one of them.
    let st = lock();
    let ws = &st.windows;
    let list = children_in(ws, parent);
    let start = if after == 0 {
        0
    } else {
        match list.iter().position(|&h| h == after) {
            Some(i) => i.saturating_add(1),
            None => return HWND::null(),
        }
    };
    let lower = |s: &[u16]| String::from_utf16_lossy(s).to_lowercase();
    list.iter()
        .skip(start)
        .filter_map(|h| ws.windows.get(h).map(|w| (h, w)))
        .filter(|(_, w)| {
            atom.is_none_or(|a| class_by_id(&ws, w.class).is_some_and(|c| c.atom == a))
        })
        .find(|(h, _)| {
            title.as_ref().is_none_or(|t| {
                let have = ws.texts.get(*h).map(Vec::as_slice).unwrap_or_default();
                lower(have) == lower(t)
            })
        })
        .map_or(HWND::null(), |(&h, _)| HWND::from_raw(h))
}

// Wine: dlls/user32/win.c FindWindowExA (FindWindowExW)
#[win32_derive::dllexport(nolock)]
pub fn FindWindowExA(
    ctx: &mut Context,
    hWndParent: HWND,
    hWndChildAfter: HWND,
    lpszClass: u32,
    lpszWindow: u32,
) -> HWND {
    let parent = hWndParent.to_raw();
    let parent = if parent == super::DESKTOP_HWND {
        0
    } else if parent == HWND_MESSAGE {
        ensure_message_parent()
    } else {
        parent
    };
    find_window(
        ctx,
        parent,
        hWndChildAfter.to_raw(),
        lpszClass,
        lpszWindow,
        false,
    )
}

// Wine: dlls/win32u/window.c NtUserFindWindowEx
#[win32_derive::dllexport(nolock)]
pub fn FindWindowExW(
    ctx: &mut Context,
    hWndParent: HWND,
    hWndChildAfter: HWND,
    lpszClass: u32,
    lpszWindow: u32,
) -> HWND {
    let parent = hWndParent.to_raw();
    let parent = if parent == super::DESKTOP_HWND {
        0
    } else if parent == HWND_MESSAGE {
        ensure_message_parent()
    } else {
        parent
    };
    find_window(
        ctx,
        parent,
        hWndChildAfter.to_raw(),
        lpszClass,
        lpszWindow,
        true,
    )
}

/// Whether `hwnd` is a dialog: Wine's DIALOG_get_info(hwnd, FALSE) finds its DIALOGINFO,
/// which create_dialog and DefDlgProc make (dialog::has_info).
pub(crate) fn is_dialog(_ctx: &mut Context, hwnd: u32) -> bool {
    super::dialog::has_info(hwnd)
}

/// A modeless dialog (CreateDialogParam) without its template's controls: a hidden "#32770"
/// window. As Wine's DIALOG_CreateIndirect (dlls/user32/dialog.c): its window procedure is the
/// class's (DefDlgProcA; DefDlgProcW for a W dialog while the class keeps the builtin one;
/// SetClassLong on "#32770" is honoured), the dialog procedure is at DWLP_DLGPROC, the dialog
/// info (default id: the template's default push button, else IDOK) is made before
/// WM_INITDIALOG, and WM_INITDIALOG is sent to the window, which DefDlgProc hands the dialog
/// procedure. The window is put in the table directly rather than through CreateWindowEx, so
/// it gets no WM_NCCREATE/WM_CREATE (faked): CreateWindowEx would make a dialog created before
/// the main window the host window (splash screens). Dialogs never become the host window.
pub fn create_dialog(
    ctx: &mut Context,
    parent: u32,
    dlgproc: u32,
    param: u32,
    wide: bool,
    default_id: Option<u32>,
) -> HWND {
    create_dialog_wide(ctx, parent, dlgproc, param.into(), wide, default_id)
}

/// create_dialog with a 64-bit program's whole dwInitParam.
pub(crate) fn create_dialog_wide(
    ctx: &mut Context,
    parent: u32,
    dlgproc: u32,
    param: u64,
    wide: bool,
    default_id: Option<u32>,
) -> HWND {
    const WM_INITDIALOG: u32 = 0x0110;
    const WS_POPUP: u32 = 0x8000_0000;
    let Some(class_id) = find_class(ctx, &Err("#32770".into()), None) else {
        return HWND::null();
    };
    let owner = top_level_owner(parent);
    let Some((class_proc, class_unicode, extra_len, atom)) = class_by_id(&lock().windows, class_id)
        .map(|c| (c.wndproc, c.unicode, window_extra_len(c.wnd_extra), c.atom))
    else {
        return HWND::null();
    };
    // (The class's builtin DefDlgProc, A or W: the dialog's own kind, as Wine's
    // CreateWindowExA/W of the class takes that procedure of its winproc.)
    let (wndproc, unicode) = match super::dialog::builtin_dlg_proc(ctx, class_proc) {
        Some(_) => (super::dialog::def_dlg_proc_addr(ctx, wide), wide),
        None => (class_proc, class_unicode),
    };
    crate::faked::faked!(
        "user32",
        "CreateDialogParam: the dialog window gets no WM_NCCREATE/WM_CREATE/WM_SETFONT (not made through CreateWindowEx), and the template's caption, style (WS_VISIBLE), size, menu, class and controls are ignored"
    );
    let extra = vec![0u8; extra_len];
    let long = ctx.cpu.long_mode();
    let hwnd = {
        let mut st = lock();
        let ws = &mut st.windows;
        ws.next_hwnd = ws
            .next_hwnd
            .max(crate::kernel32::xproc::hwnd_floor())
            .wrapping_add(4);
        let hwnd = ws.next_hwnd;
        // (Other processes' messages may reach it: kernel32 xproc.rs.)
        crate::kernel32::xproc::window_created(hwnd);
        super::sent::queue_created(ctx.thread_id);
        ws.windows.insert(
            hwnd,
            WndInfo {
                class: class_id,
                wndproc,
                unicode,
                style: WS_POPUP,
                ex_style: 0,
                parent: 0,
                owner,
                id: 0,
                hinstance: 0,
                userdata: 0,
                extra,
                rect: RECT::default(),
                visible: false,
                style_hidden: false,
                tid: ctx.thread_id,
            },
        );
        hwnd
    };
    super::dialog::set_dlg_proc(long, hwnd, dlgproc);
    // (Wine creates a dialog with CreateWindowEx, so its hooks see HCBT_CREATEWND: class
    // "#32770" as its atom, WS_POPUP, no name, at 0,0 of size 0.)
    let cs = [
        param,
        0,
        0,
        crate::guest::handle64(parent),
        0,
        0,
        0,
        0,
        WS_POPUP.into(),
        0,
        atom.into(),
        0,
    ];
    let Some(hooked) = cbt_create(ctx, hwnd, false, cs) else {
        log::warn!("CreateDialogParam: creation refused by a WH_CBT hook");
        drop_unmade_window(hwnd);
        return HWND::null();
    };
    // A hook that destroyed the dialog: NULL (Wine: create_window's get_win_ptr fails).
    if !is_window(hwnd) {
        log::warn!("CreateDialogParam: the dialog was destroyed by a WH_CBT hook");
        return HWND::null();
    }
    if hooked != cs {
        crate::faked::faked!(
            "user32",
            "CreateDialogParam: a WH_CBT hook's HCBT_CREATEWND CREATESTRUCT changes aren't applied"
        );
    }
    super::dialog::init_info(hwnd, default_id);
    log::info!("CreateDialogParam: dialog {hwnd:#x} (no controls)");
    // (Wine: only with a dialog procedure. wParam: the first tab-stop control, none here.)
    if dlgproc != 0 {
        send_message_wide(ctx, hwnd, WM_INITDIALOG, 0, param);
    }
    HWND::from_raw(hwnd)
}

// ---- focus, capture, enabling, the window tree and class longs

const ERROR_INVALID_WINDOW_HANDLE: u32 = 1400;
const ERROR_INVALID_INDEX: u32 = 1413;
const ERROR_CLASS_DOES_NOT_EXIST: u32 = 1411;
const ERROR_CLASS_HAS_WINDOWS: u32 = 1412;
const ERROR_INVALID_PARAMETER: u32 = 87;
const WS_POPUP: u32 = 0x8000_0000;
const WS_DISABLED: u32 = 0x0800_0000;
const WS_MINIMIZE: u32 = 0x2000_0000;
pub(crate) const WM_SETFOCUS: u32 = 0x0007;
const WM_KILLFOCUS: u32 = 0x0008;
const WM_ENABLE: u32 = 0x000a;
const WM_CANCELMODE: u32 = 0x001f;
const WM_CAPTURECHANGED: u32 = 0x0215;

/// window.rs's host window when it isn't one of `windows`: the one window of a program that
/// registered its class with RegisterClass (the single-window path).
/// A call about the legacy host window, which keeps no record in the window table (no class,
/// id or tree): it answers as for no window, logged as faked.
fn note_legacy_host(hwnd: u32, what: &str) {
    if legacy_host_window() == Some(hwnd) {
        log::warn!("{what} of the legacy host window {hwnd:#x}: not kept");
        crate::faked::faked!(
            "user32",
            "the legacy host window has no class, id or place in the window tree"
        );
    }
}

pub(super) fn legacy_host_window() -> Option<u32> {
    legacy_host_window_in(&lock())
}

fn legacy_host_window_in(st: &State) -> Option<u32> {
    let hwnd = st.window.as_ref()?.hwnd.to_raw();
    // Only the host window made without a table window (window.rs: handle 1) is one: a table
    // window's handle the host kept after the window was destroyed or refused its creation
    // names nothing (issue 1023: IsWindow, PostMessage and the rest took it for the host).
    (hwnd == LEGACY_HOST_HWND && !st.windows.windows.contains_key(&hwnd)).then_some(hwnd)
}

/// The handle of a host window made without a table window (window.rs create_window and
/// create_host_window). Table windows' handles start above DESKTOP_HWND.
pub(crate) const LEGACY_HOST_HWND: u32 = 1;

/// Window `hwnd` is gone: if the host window showed it, another shown top-level window takes
/// the host (as when a window is hidden and another is shown); with none, the host keeps the
/// dead handle, which names nothing (issue 1023).
fn host_window_gone(ctx: &mut Context, hwnd: u32) {
    let next = {
        let st = lock();
        if !st.window.as_ref().is_some_and(|w| w.hwnd.to_raw() == hwnd) {
            return;
        }
        st.windows
            .windows
            .iter()
            .find(|(_, w)| w.visible && w.style & WS_CHILD == 0)
            .map(|(&h, _)| h)
    };
    if let Some(next) = next {
        take_host_window(ctx, next);
    }
}

/// The child of `dlg` that is `hwnd` or holds it (`hwnd` itself when it's not under `dlg`).
fn child_holding(dlg: u32, hwnd: u32) -> u32 {
    let mut h = hwnd;
    for _ in 0..64 {
        match with_window(HWND::from_raw(h), |w| (w.style, w.parent)) {
            Some((style, parent)) if style & WS_CHILD != 0 && parent == dlg => return h,
            Some((style, parent)) if style & WS_CHILD != 0 && parent != 0 => h = parent,
            _ => return hwnd,
        }
    }
    hwnd
}

/// The first visible, enabled child of `dlg` (Wine: GetNextDlgGroupItem(hDlg, hDlg, FALSE)).
pub(crate) fn first_visible_enabled_child(dlg: u32) -> Option<u32> {
    children(dlg).into_iter().find(|&c| {
        let style = style_of(c);
        style & WS_VISIBLE != 0 && style & WS_DISABLED == 0
    })
}

/// GetNextDlgTabItem's walk over `dlg`'s direct children (Wine: dlls/user32/dialog.c
/// DIALOG_GetNextTabItem, without descending into WS_EX_CONTROLPARENT children): the
/// visible, enabled WS_TABSTOP child after `from` in z-order (before it when `prev`), wrapping
/// around (and possibly `from` itself; a window deeper down counts as the child holding
/// it); from None or a window not under `dlg`, the first (last when `prev`). None when
/// there's no tab stop.
pub(crate) fn next_tab_stop(dlg: u32, from: Option<u32>, prev: bool) -> Option<u32> {
    const WS_TABSTOP: u32 = 0x0001_0000;
    let mut kids = children(dlg);
    if prev {
        kids.reverse();
    }
    // (A focus deeper down, an edit inside a panel: from the child of dlg that holds it.
    // Wine's DIALOG_GetNextTabItem goes on after GetParent(focus).)
    let from = from.map(|f| child_holding(dlg, f));
    let start = from
        .and_then(|f| kids.iter().position(|&c| c == f))
        .map_or(0, |i| i.saturating_add(1));
    // (After `from`, then around from the start.)
    let order = kids.iter().skip(start).chain(kids.iter().take(start));
    order.copied().find(|&c| {
        let style = style_of(c);
        style & WS_TABSTOP != 0 && style & WS_VISIBLE != 0 && style & WS_DISABLED == 0
    })
}

/// A handle naming a window of the program: one of `windows`, or the legacy host window.
pub(crate) fn is_window(hwnd: u32) -> bool {
    if hwnd == 0 {
        return false;
    }
    is_window_in(&lock(), hwnd)
}

/// is_window for a caller that holds the lock.
fn is_window_in(st: &State, hwnd: u32) -> bool {
    st.windows.windows.contains_key(&hwnd) || legacy_host_window_in(st) == Some(hwnd)
}

/// Whether `hwnd` is a window that isn't being destroyed (caller holds the lock).
pub(super) fn is_live_window_in(st: &State, hwnd: u32) -> bool {
    hwnd != 0 && is_window_in(st, hwnd) && !st.windows.destroying.contains(&hwnd)
}

/// Send a message to any window of the program: a `windows` one's procedure, or the legacy
/// host window's class procedure (as DispatchMessage reaches it).
/// A table window's class hbrBackground (None: not a table window).
pub(crate) fn class_brush(hwnd: u32) -> Option<u32> {
    let st = lock();
    let id = st.windows.windows.get(&hwnd)?.class;
    Some(class_by_id(&st.windows, id).map_or(0, |c| c.hbr_background))
}

pub(crate) fn send_to_window(ctx: &mut Context, hwnd: u32, msg: u32, w: u32, l: u32) -> u32 {
    let (in_table, legacy_proc) = {
        let st = lock();
        if st.windows.windows.contains_key(&hwnd) {
            (true, None)
        } else if legacy_host_window_in(&st) == Some(hwnd) {
            (false, st.wndclass.as_ref().map(|c| c.wndproc))
        } else {
            (false, None)
        }
    };
    if in_table {
        return send_message(ctx, hwnd, msg, w, l);
    }
    match legacy_proc {
        Some(p) => super::message::in_window_proc(|| ctx.call_guest(p, &[hwnd, msg, w, l])),
        None => 0,
    }
}

fn style_of(hwnd: u32) -> u32 {
    with_window(HWND::from_raw(hwnd), |w| w.style).unwrap_or(0)
}

/// The focus window: SetFocus's, else (never set) the host window, which ShowWindow brings up
/// focused.
pub(crate) fn focus_window() -> u32 {
    let st = lock();
    st.windows
        .focus
        .unwrap_or_else(|| st.window.as_ref().map_or(0, |w| w.hwnd.to_raw()))
}

// Wine: dlls/win32u/input.c get_focus (NtUserGetGUIThreadInfo hwndFocus)
#[win32_derive::dllexport(nolock)]
pub fn GetFocus(_ctx: &mut Context) -> HWND {
    HWND::from_raw(focus_window())
}

/// Wine: dlls/win32u/input.c NtUserSetFocus and set_focus_window: an invalid window is 0 with
/// ERROR_INVALID_WINDOW_HANDLE; the focus window already is 0 (unchanged); a disabled or
/// minimized window, or one under a disabled or minimized ancestor, can't take it (0). The old
/// focus window gets WM_KILLFOCUS (wParam: the new one), the new one WM_SETFOCUS (wParam: the
/// old one); the result is the old one. The new focus window's top-level window is activated
/// first when it isn't the active one (and made the foreground one when nothing is active).
#[win32_derive::dllexport(nolock)]
pub fn SetFocus(ctx: &mut Context, hWnd: HWND) -> HWND {
    let hwnd = hWnd.to_raw();
    let previous = focus_window();
    if hwnd != 0 {
        if !is_window(hwnd) {
            crate::kernel32::set_last_error(ERROR_INVALID_WINDOW_HANDLE);
            return HWND::null();
        }
        if hwnd == previous {
            return HWND::from_raw(previous);
        }
        // The window and its ancestors up to the top-level one.
        let mut top = hwnd;
        for _ in 0..64 {
            let style = style_of(top);
            if style & (WS_MINIMIZE | WS_DISABLED) != 0 {
                return HWND::null();
            }
            if style & WS_CHILD == 0 {
                break;
            }
            let parent = with_window(HWND::from_raw(top), |w| w.parent).unwrap_or(0);
            if parent == 0 || parent == super::DESKTOP_HWND || !is_window(parent) {
                if style & (WS_POPUP | WS_CHILD) == WS_CHILD {
                    return HWND::null(); // a child of the desktop
                }
                break;
            }
            top = parent;
        }
        // Activate the top-level window if needed (legacy host window: always active).
        let top_active = {
            let st = lock();
            st.windows
                .windows
                .contains_key(&top)
                .then(|| st.windows.active.get(&ctx.thread_id).copied().unwrap_or(0))
        };
        if let Some(active) = top_active {
            if active == 0 && !super::activate::set_foreground_window(ctx, top, false, false) {
                return HWND::null();
            }
            let active = super::activate::active_window(ctx.thread_id);
            if top != active {
                if super::activate::set_active_window(ctx, top, false, false, 0, false).is_none()
                    || !is_window(hwnd)
                    || super::activate::active_window(ctx.thread_id) != top
                {
                    return HWND::null();
                }
            }
        }
    } else if previous == 0 {
        return HWND::null(); // nothing to do
    }
    HWND::from_raw(set_focus_window(ctx, hwnd))
}

/// Wine: dlls/win32u/input.c set_focus_window: the focus moves to `hwnd` (0: none) without
/// checks; the old focus window gets WM_KILLFOCUS, the new one WM_SETFOCUS; the old one.
pub(crate) fn set_focus_window(ctx: &mut Context, hwnd: u32) -> u32 {
    set_focus_window_ex(ctx, hwnd, true)
}

/// set_focus_window; `notify_new` false: the new focus window's WM_SETFOCUS isn't sent (the
/// host window's quiet activation, for which ShowWindow posts it).
pub(crate) fn set_focus_window_ex(ctx: &mut Context, hwnd: u32, notify_new: bool) -> u32 {
    let previous = focus_window();
    if previous == hwnd {
        return previous;
    }
    lock().windows.focus = Some(hwnd);
    // Wine: the focus is per thread input (server/queue.c set_focus_window 3846 answers the
    // caller's own queue's focus), so the WM_KILLFOCUS (win32u input.c set_focus_window 2095)
    // goes to a window of this thread; another thread's window loses its focus in its own
    // deactivation. The focus is one value here: another thread's old focus window isn't sent
    // WM_KILLFOCUS, which as a cross-thread send would wait for that thread to pump, e.g. a
    // thread whose SetForegroundWindow the main thread waits for (d3d8/d3d9 device.c
    // test_wndproc's wndproc_thread).
    // (The window's own thread, as route() takes it: activate's map misses some windows.)
    let prev_thread = if previous != 0 {
        with_window(HWND::from_raw(previous), |w| w.tid).unwrap_or(0)
    } else {
        0
    };
    if previous != 0 && prev_thread != 0 && prev_thread != ctx.thread_id {
        crate::faked::faked!(
            kind: "differs",
            "user32",
            "focus: another thread's focus window loses the focus without its WM_KILLFOCUS (one focus, not one per thread input)"
        );
    } else if previous != 0 {
        send_to_window(ctx, previous, WM_KILLFOCUS, hwnd, 0);
    }
    // (The old focus window's procedure may have moved the focus elsewhere meanwhile.)
    if notify_new && hwnd != 0 && focus_window() == hwnd && is_window(hwnd) {
        send_to_window(ctx, hwnd, WM_SETFOCUS, previous, 0);
    }
    previous
}

/// Wine: dlls/win32u/input.c set_capture_window (server/queue.c set_capture_window: a handle
/// that isn't a window fails, ERROR_INVALID_WINDOW_HANDLE): the old capture window gets
/// WM_CAPTURECHANGED (lParam: the new one).
fn set_capture(ctx: &mut Context, hwnd: u32) -> Option<u32> {
    if hwnd != 0 && !is_window(hwnd) {
        crate::kernel32::set_last_error(ERROR_INVALID_WINDOW_HANDLE);
        return None;
    }
    let previous = std::mem::replace(&mut lock().windows.capture, hwnd);
    if previous != 0 {
        send_to_window(ctx, previous, WM_CAPTURECHANGED, 0, hwnd);
    }
    Some(previous)
}

/// Wine: dlls/win32u/input.c NtUserSetCapture: the previous capture window (0 if none, or on
/// failure).
#[win32_derive::dllexport(nolock)]
pub fn SetCapture(ctx: &mut Context, hWnd: HWND) -> HWND {
    HWND::from_raw(set_capture(ctx, hWnd.to_raw()).unwrap_or(0))
}

/// Wine: dlls/win32u/input.c NtUserReleaseCapture (set_capture_window(0): TRUE).
#[win32_derive::dllexport(nolock)]
pub fn ReleaseCapture(ctx: &mut Context) -> bool {
    set_capture(ctx, 0).is_some()
}

/// Wine: dlls/win32u/input.c NtUserGetGUIThreadInfo's hwndCapture (user32 GetCapture).
#[win32_derive::dllexport(nolock)]
pub fn GetCapture(_ctx: &mut Context) -> HWND {
    HWND::from_raw(lock().windows.capture)
}

/// Wine: dlls/win32u/window.c NtUserEnableWindow: TRUE if the window was disabled before.
/// Disabling sends WM_CANCELMODE first, then (if it changed) takes the focus away from the
/// window and sends WM_ENABLE(FALSE); enabling sends WM_ENABLE(TRUE) if it changed. The legacy
/// host window has no style to change: always enabled (FALSE: it wasn't disabled).
#[win32_derive::dllexport(nolock)]
pub fn EnableWindow(ctx: &mut Context, hWnd: HWND, bEnable: bool) -> bool {
    let hwnd = hWnd.to_raw();
    let set = |bits: u32, clear: u32| {
        with_window(hWnd, |w| {
            let old = w.style;
            w.style = (old | bits) & !clear;
            old
        })
    };
    if bEnable {
        let Some(old) = set(0, WS_DISABLED) else {
            return false;
        };
        let was_disabled = old & WS_DISABLED != 0;
        if was_disabled {
            send_message(ctx, hwnd, WM_ENABLE, 1, 0);
        }
        was_disabled
    } else {
        if !lock().windows.windows.contains_key(&hwnd) {
            return false;
        }
        send_message(ctx, hwnd, WM_CANCELMODE, 0, 0);
        let was_disabled = set(WS_DISABLED, 0).is_some_and(|old| old & WS_DISABLED != 0);
        if !was_disabled {
            if focus_window() == hwnd {
                SetFocus(ctx, HWND::null()); // a disabled window can't have the focus
            }
            send_message(ctx, hwnd, WM_ENABLE, 0, 0);
        }
        was_disabled
    }
}

/// Wine: dlls/win32u/window.c get_parent: the owner of a WS_POPUP window, the parent of a
/// WS_CHILD one, else 0 (by style: a child made WS_POPUP answers its owner, none); an invalid
/// window is 0 with ERROR_INVALID_WINDOW_HANDLE.
#[win32_derive::dllexport(nolock)]
pub fn GetParent(_ctx: &mut Context, hWnd: HWND) -> HWND {
    if hWnd.to_raw() == super::DESKTOP_HWND {
        return HWND::null(); // (WND_DESKTOP: 0, no error)
    }
    let Some((style, parent, owner)) = with_window(hWnd, |w| (w.style, w.parent, w.owner)) else {
        if legacy_host_window() != Some(hWnd.to_raw()) {
            crate::kernel32::set_last_error(ERROR_INVALID_WINDOW_HANDLE);
        }
        return HWND::null();
    };
    if style & WS_POPUP != 0 {
        HWND::from_raw(owner)
    } else if style & WS_CHILD != 0 {
        HWND::from_raw(if parent == 0 {
            super::DESKTOP_HWND
        } else {
            parent
        })
    } else {
        HWND::null()
    }
}

const GA_PARENT: u32 = 1;
const GA_ROOT: u32 = 2;
const GA_ROOTOWNER: u32 = 3;

/// Wine: dlls/win32u/window.c NtUserGetAncestor:
/// - GA_PARENT: the parent (the desktop for a top-level window); the desktop has none (0); an
///   invalid window is 0 with ERROR_INVALID_WINDOW_HANDLE.
/// - GA_ROOT: the window's last ancestor below the desktop (itself when top-level); 0 for the
///   desktop and for an invalid window.
/// - GA_ROOTOWNER: GetParent followed to the end (parents, then owners of popups); 0 for the
///   desktop. An invalid window is returned as it is (GetParent of it is 0, with
///   ERROR_INVALID_WINDOW_HANDLE).
/// - Any other flag: 0, no error.
#[win32_derive::dllexport(nolock)]
pub fn GetAncestor(ctx: &mut Context, hwnd: HWND, gaFlags: u32) -> HWND {
    let h = hwnd.to_raw();
    let desktop = super::DESKTOP_HWND;
    match gaFlags {
        GA_PARENT => {
            if h == desktop || h == MESSAGE_HWND {
                return HWND::null();
            }
            if legacy_host_window() == Some(h) {
                return HWND::from_raw(desktop);
            }
            match with_window(hwnd, |w| w.parent) {
                Some(0) => HWND::from_raw(desktop),
                Some(p) => HWND::from_raw(p),
                None => {
                    crate::kernel32::set_last_error(ERROR_INVALID_WINDOW_HANDLE);
                    HWND::null()
                }
            }
        }
        GA_ROOT => {
            // (The desktop and message parent have no parents to list: 0.)
            if h == desktop || h == MESSAGE_HWND {
                return HWND::null();
            }
            if legacy_host_window() == Some(h) {
                return hwnd;
            }
            let mut cur = h;
            for _ in 0..64 {
                match with_window(HWND::from_raw(cur), |w| w.parent) {
                    Some(0) | Some(MESSAGE_HWND) => return HWND::from_raw(cur),
                    Some(p) => cur = p,
                    // Wine: list_window_parents: get_win_ptr fails, no last error.
                    None if cur == h => return HWND::null(),
                    // A parent that is no window any more (destroyed under its child).
                    None => return HWND::from_raw(cur),
                }
            }
            HWND::from_raw(cur)
        }
        GA_ROOTOWNER => {
            if h == desktop {
                return HWND::null();
            }
            let mut cur = hwnd;
            for _ in 0..64 {
                let p = GetParent(ctx, cur);
                if p.is_null() {
                    break;
                }
                cur = p;
            }
            cur
        }
        _ => HWND::null(),
    }
}

/// Wine: dlls/win32u/window.c NtUserGetWindowThread: the creating thread's id and (if asked)
/// the process id; 0 with ERROR_INVALID_WINDOW_HANDLE for an invalid window. All the windows are
/// the main thread's (user32's message queue is), in this process (GetCurrentProcessId's id).
#[win32_derive::dllexport(nolock)]
pub fn GetWindowThreadProcessId(ctx: &mut Context, hWnd: HWND, lpdwProcessId: u32) -> u32 {
    if !is_window(hWnd.to_raw()) {
        if crate::kernel32::xproc::maybe_foreign(hWnd.to_raw()) {
            crate::faked::faked!(
                kind: "differs",
                "user32",
                "GetWindowThreadProcessId: another process's window is ERROR_INVALID_WINDOW_HANDLE (only PostMessage/SendMessage/SendNotifyMessage reach other processes' windows)"
            );
        }
        crate::kernel32::set_last_error(ERROR_INVALID_WINDOW_HANDLE);
        return 0;
    }
    if lpdwProcessId != 0 {
        let pid = crate::kernel32::GetCurrentProcessId(ctx);
        ctx.memory.write::<u32>(lpdwProcessId, pid);
    }
    super::message::MAIN_THREAD_ID
}

/// A window's place among its siblings, lower is higher up: the key SetWindowPos gave it, else
/// its creation place (a child below the earlier ones, a top-level window above them).
fn z_key(ws: &Windows, hwnd: u32, top: bool) -> i64 {
    ws.zorder.get(&hwnd).copied().unwrap_or(if top {
        // a u32 handle negated as i64 cannot overflow
        i64::from(hwnd).wrapping_neg()
    } else {
        i64::from(hwnd)
    })
}

/// SetWindowPos's z-order (Wine: dlls/win32u/window.c set_window_pos -> server/window.c
/// link_window): `hwnd` moves among its siblings to the top (HWND_TOP, 0), the bottom
/// (HWND_BOTTOM, 1) or just below the sibling `after`. The siblings are renumbered from the
/// lowest key up, so no key passes the largest (a later child, keyed by its larger handle,
/// stays below them all; a later top-level window, keyed by minus its handle, above).
pub(crate) fn set_z_order(hwnd: u32, after: u32) {
    let mut st = lock();
    let ws = &mut st.windows;
    let Some(parent) = ws.windows.get(&hwnd).map(|w| w.parent) else {
        return;
    };
    let top = parent == 0;
    let mut list = children_in(ws, parent);
    let Some(i) = list.iter().position(|&h| h == hwnd) else {
        return;
    };
    let Some(base) = list.iter().map(|&h| z_key(ws, h, top)).min() else {
        return;
    };
    list.remove(i);
    let at = match after {
        0 => 0,
        1 => list.len(),
        h => match list.iter().position(|&s| s == h) {
            Some(j) => j.saturating_add(1),
            None => return, // itself (Wine: SWP_NOZORDER), or no sibling
        },
    };
    list.insert(at, hwnd);
    for (k, h) in (base..).zip(list) {
        ws.zorder.insert(h, k);
    }
}

fn children_in(ws: &Windows, parent: u32) -> Vec<u32> {
    let top = parent == 0 || parent == super::DESKTOP_HWND;
    let mut list: Vec<u32> = ws
        .windows
        .iter()
        .filter(|(h, w)| {
            (if top {
                w.parent == 0
            } else {
                w.parent == parent
            }) && !ws.unlinked.contains(h)
        })
        .map(|(&h, _)| h)
        .collect();
    list.sort_by_key(|&h| z_key(ws, h, top));
    list
}

/// The children of `parent` (0: the top-level windows) in z-order, top first. Wine links a new
/// child below its siblings and a new top-level window above the others (server/window.c
/// set_parent_window: link_window(WINPTR_TOP) for top-level, user32 tests dialog.c
/// test_GetDlgItem: the first child created is the top one); here z-order is creation order
/// (handles grow, so creation order is handle order), until SetWindowPos moves one
/// (set_z_order). A window still being created (Windows::unlinked: during its HCBT_CREATEWND
/// hooks) isn't listed, as Wine keeps it on the parent's unlinked list.
pub(crate) fn children(parent: u32) -> Vec<u32> {
    children_in(&lock().windows, parent)
}

const CWP_SKIPINVISIBLE: u32 = 0x1;
const CWP_SKIPDISABLED: u32 = 0x2;
const CWP_SKIPTRANSPARENT: u32 = 0x4;
const WS_EX_TRANSPARENT: u32 = 0x20;

/// The child of `parent` at (x, y), in its client coordinates: NULL for a point outside the
/// client area or a parent that isn't a window; else the first child in z-order whose rect has
/// the point and that `flags` doesn't skip, or `parent`. Wine: dlls/win32u/window.c
/// NtUserChildWindowFromPointEx.
fn child_window_from_point(parent: u32, x: i32, y: i32, flags: u32) -> u32 {
    let inside = |r: &RECT| r.left <= x && x < r.right && r.top <= y && y < r.bottom;
    if !is_window(parent) && parent != super::DESKTOP_HWND {
        return 0;
    }
    if !inside(&super::client_rect_of(HWND::from_raw(parent))) {
        return 0;
    }
    let st = lock();
    let ws = &st.windows;
    for h in children_in(ws, parent) {
        let Some(w) = ws.windows.get(&h) else {
            continue;
        };
        if !inside(&w.rect) {
            continue;
        }
        // (WS_VISIBLE is the window's shown state: get_window_long.)
        if flags & CWP_SKIPINVISIBLE != 0 && !w.visible {
            continue;
        }
        if flags & CWP_SKIPDISABLED != 0 && w.style & WS_DISABLED != 0 {
            continue;
        }
        if flags & CWP_SKIPTRANSPARENT != 0 && w.ex_style & WS_EX_TRANSPARENT != 0 {
            continue;
        }
        return h;
    }
    parent
}

/// Wine: dlls/win32u/window.c NtUserChildWindowFromPointEx (POINT by value: x, y).
#[win32_derive::dllexport(nolock)]
pub fn ChildWindowFromPointEx(_ctx: &mut Context, hwndParent: u32, pt: u64, flags: u32) -> u32 {
    let (x, y) = crate::point_xy(pt);
    child_window_from_point(hwndParent, x, y, flags)
}

/// Wine: dlls/user32/win.c ChildWindowFromPoint: ChildWindowFromPointEx with CWP_ALL.
#[win32_derive::dllexport(nolock)]
pub fn ChildWindowFromPoint(_ctx: &mut Context, hWndParent: u32, pt: u64) -> u32 {
    let (x, y) = crate::point_xy(pt);
    child_window_from_point(hWndParent, x, y, 0)
}

/// Wine: dlls/win32u/window.c NtUserRealChildWindowFromPoint: ChildWindowFromPointEx with
/// CWP_SKIPTRANSPARENT | CWP_SKIPINVISIBLE. (Windows also skips group boxes and HTTRANSPARENT
/// children: Wine's user32/tests/win.c test_child_window_from_point todo_wine rows; Wine
/// doesn't, nor do we.)
#[win32_derive::dllexport(nolock)]
pub fn RealChildWindowFromPoint(_ctx: &mut Context, hwndParent: u32, pt: u64) -> u32 {
    let (x, y) = crate::point_xy(pt);
    child_window_from_point(hwndParent, x, y, CWP_SKIPTRANSPARENT | CWP_SKIPINVISIBLE)
}

const GW_HWNDFIRST: u32 = 0;
const GW_HWNDLAST: u32 = 1;
const GW_HWNDNEXT: u32 = 2;
const GW_HWNDPREV: u32 = 3;
const GW_OWNER: u32 = 4;
const GW_CHILD: u32 = 5;

/// Wine: dlls/win32u/window.c get_window_relative (NtUserGetWindowRelative): GW_HWNDFIRST/
/// LAST/NEXT/PREV among the window's siblings in z-order, GW_OWNER (a top-level window's
/// owner), GW_CHILD (the top child); 0 when there is none, or for a relation it doesn't know
/// (no error set). An invalid window is 0 with ERROR_INVALID_WINDOW_HANDLE (server/window.c
/// get_window), ERROR_INVALID_HANDLE for GW_OWNER (answered from the local window pointer).
#[win32_derive::dllexport(nolock)]
pub fn GetWindow(_ctx: &mut Context, hWnd: u32, uCmd: u32) -> u32 {
    let hwnd = hWnd;
    if hwnd == super::DESKTOP_HWND {
        return match uCmd {
            GW_CHILD => children(0).first().copied().unwrap_or(0),
            _ => 0,
        };
    }
    let Some((parent, owner)) = with_window(HWND::from_raw(hwnd), |w| (w.parent, w.owner)) else {
        note_legacy_host(hwnd, "GetWindow");
        const ERROR_INVALID_HANDLE: u32 = 6;
        crate::kernel32::set_last_error(if uCmd == GW_OWNER {
            ERROR_INVALID_HANDLE
        } else {
            ERROR_INVALID_WINDOW_HANDLE
        });
        return 0;
    };
    let siblings = || children(parent);
    match uCmd {
        GW_HWNDFIRST => siblings().first().copied().unwrap_or(0),
        GW_HWNDLAST => siblings().last().copied().unwrap_or(0),
        GW_HWNDNEXT | GW_HWNDPREV => {
            let list = siblings();
            let Some(i) = list.iter().position(|&h| h == hwnd) else {
                return 0;
            };
            let j = if uCmd == GW_HWNDNEXT {
                i.checked_add(1)
            } else {
                i.checked_sub(1)
            };
            j.and_then(|j| list.get(j)).copied().unwrap_or(0)
        }
        GW_OWNER => owner,
        GW_CHILD => children(hwnd).first().copied().unwrap_or(0),
        _ => 0,
    }
}

/// Wine: dlls/user32/win.c GetTopWindow: GetWindow(hwnd or the desktop, GW_CHILD).
#[win32_derive::dllexport(nolock)]
pub fn GetTopWindow(ctx: &mut Context, hWnd: u32) -> u32 {
    GetWindow(
        ctx,
        if hWnd == 0 { super::DESKTOP_HWND } else { hWnd },
        GW_CHILD,
    )
}

/// Wine: dlls/user32/dialog.c GetDlgItem: the first child (in z-order) whose id is the one
/// asked for; 0 if none, and 0 for a NULL dialog (GetWindow(NULL, GW_CHILD) fails: no
/// top-level window is taken for a control; dialog.c test_GetDlgItemText).
#[win32_derive::dllexport(nolock)]
pub fn GetDlgItem(_ctx: &mut Context, hDlg: HWND, nIDDlgItem: i32) -> HWND {
    if hDlg.is_null() {
        return HWND::null();
    }
    let id = nIDDlgItem as u32;
    let found = children(hDlg.to_raw())
        .into_iter()
        .find(|&h| with_window(HWND::from_raw(h), |w| w.id) == Some(id));
    HWND::from_raw(found.unwrap_or(0))
}

/// Wine: dlls/win32u/window.c is_child: whether `hWnd` is a WS_CHILD descendant of
/// `hWndParent` (the chain of parents stops at the first window that isn't WS_CHILD).
#[win32_derive::dllexport(nolock)]
pub fn IsChild(_ctx: &mut Context, hWndParent: HWND, hWnd: HWND) -> bool {
    let mut hwnd = hWnd.to_raw();
    for _ in 0..64 {
        let Some((style, parent)) = with_window(HWND::from_raw(hwnd), |w| (w.style, w.parent))
        else {
            return false;
        };
        if style & WS_CHILD == 0 {
            return false;
        }
        if parent == hWndParent.to_raw() {
            return true;
        }
        hwnd = parent;
    }
    false
}

/// The offset of a window's client area from the screen's origin: its client rect's place in
/// its parent's client area (or, top-level, on the screen: the window rect's origin plus the
/// frame's inset), plus its parent's offset. The desktop's and the legacy host window's (no
/// frame, not in the window table) are at the screen origin. None for an invalid window.
/// Wine: dlls/win32u/window.c get_windows_offset / client_to_screen (the client rect of each
/// window up to the desktop).
pub(crate) fn client_offset_in(st: &State, hwnd: u32) -> Option<(i32, i32)> {
    if hwnd == super::DESKTOP_HWND || legacy_host_window_in(st) == Some(hwnd) {
        return Some((0, 0));
    }
    let (mut x, mut y) = (0i32, 0i32);
    let mut h = hwnd;
    for _ in 0..64 {
        // A child of the legacy host or the desktop (neither is in the window table): their
        // client areas are at the screen origin, so the walk ends there (issue 1026: it failed
        // with ERROR_INVALID_WINDOW_HANDLE).
        if h != hwnd && (h == 0 || h == super::DESKTOP_HWND || legacy_host_window_in(st) == Some(h))
        {
            break;
        }
        let (style, parent) = st.windows.windows.get(&h).map(|w| (w.style, w.parent))?;
        let client = client_rect_in_parent_in(&st.windows, h)?;
        x = x.wrapping_add(client.left);
        y = y.wrapping_add(client.top);
        if style & WS_CHILD == 0 {
            break;
        }
        h = parent;
    }
    Some((x, y))
}

pub(crate) fn client_offset(hwnd: u32) -> Option<(i32, i32)> {
    client_offset_in(&lock(), hwnd)
}

/// Wine: dlls/win32u/window.c client_to_screen and screen_to_client: a null or invalid window
/// is FALSE with ERROR_INVALID_WINDOW_HANDLE; else the point moves by the client area's offset.
fn map_point(ctx: &mut Context, hwnd: u32, p: u32, sign: i32) -> bool {
    let Some((dx, dy)) = (hwnd != 0).then(|| client_offset(hwnd)).flatten() else {
        crate::kernel32::set_last_error(ERROR_INVALID_WINDOW_HANDLE);
        return false;
    };
    let ptr = Ptr::<crate::POINT>::new(p);
    let Some(pt) = ptr.read(&ctx.memory) else {
        crate::guest::bad_pointer("ClientToScreen", p);
        return false;
    };
    let pt = crate::POINT {
        x: pt.x.wrapping_add(sign.wrapping_mul(dx)),
        y: pt.y.wrapping_add(sign.wrapping_mul(dy)),
    };
    ptr.write(&mut ctx.memory, pt).is_some()
}

// Wine: dlls/win32u/window.c client_to_screen
#[win32_derive::dllexport(nolock)]
pub fn ClientToScreen(ctx: &mut Context, hWnd: HWND, lpPoint: u32) -> bool {
    map_point(ctx, hWnd.to_raw(), lpPoint, 1)
}

// Wine: dlls/win32u/window.c screen_to_client
#[win32_derive::dllexport(nolock)]
pub fn ScreenToClient(ctx: &mut Context, hWnd: HWND, lpPoint: u32) -> bool {
    map_point(ctx, hWnd.to_raw(), lpPoint, -1)
}

const GCL_MENUNAME: i32 = -8;
const GCL_HBRBACKGROUND: i32 = -10;
const GCL_HCURSOR: i32 = -12;
const GCL_HICON: i32 = -14;
const GCL_HMODULE: i32 = -16;
const GCL_CBWNDEXTRA: i32 = -18;
const GCL_CBCLSEXTRA: i32 = -20;
const GCL_WNDPROC: i32 = -24;
const GCL_STYLE: i32 = -26;
const GCW_ATOM: i32 = -32;
const GCL_HICONSM: i32 = -34;

/// Run `f` on the class of window `hwnd`; None (ERROR_INVALID_WINDOW_HANDLE) for an invalid
/// window or one with no class here (the legacy host window's class isn't kept).
fn with_class<R>(hwnd: HWND, f: impl FnOnce(&mut ClassInfo) -> R) -> Option<R> {
    let mut st = lock();
    let id = st.windows.windows.get(&hwnd.to_raw()).map(|w| w.class);
    let class = id.and_then(|id| st.windows.classes.iter_mut().find(|c| c.id == id));
    let Some(class) = class else {
        drop(st);
        note_legacy_host(hwnd.to_raw(), "GetClassLong/SetClassLong");
        crate::kernel32::set_last_error(ERROR_INVALID_WINDOW_HANDLE);
        return None;
    };
    Some(f(class))
}

/// Wine: dlls/win32u/class.c get_class_long_size: the class's fields by GCL_* index, or a
/// DWORD of its cbClsExtra bytes; an offset outside them is 0 with ERROR_INVALID_INDEX.
fn get_class_long(hwnd: HWND, index: i32) -> u32 {
    let r = with_class(hwnd, |c| {
        Some(match index {
            GCW_ATOM => c.atom as u32,
            GCL_STYLE => c.style,
            GCL_WNDPROC => c.wndproc,
            GCL_CBCLSEXTRA => c.extra.len() as u32,
            GCL_CBWNDEXTRA => c.wnd_extra as u32,
            GCL_HMODULE => c.hinstance,
            GCL_HICON => c.hicon,
            GCL_HICONSM => c.hicon_sm,
            GCL_HCURSOR => c.hcursor,
            GCL_HBRBACKGROUND => c.hbr_background,
            GCL_MENUNAME => c.menu_name,
            i => {
                let i = usize::try_from(i).ok()?;
                let b = c.extra.get(i..i.checked_add(4)?)?;
                u32::from_le_bytes(b.try_into().ok()?)
            }
        })
    });
    match r {
        Some(Some(v)) => v,
        Some(None) => {
            crate::kernel32::set_last_error(ERROR_INVALID_INDEX);
            0
        }
        None => 0,
    }
}

/// Wine: dlls/win32u/class.c set_class_long_size: the old value; GCL_CBCLSEXTRA can't change
/// (ERROR_INVALID_PARAMETER), an unknown negative index or an offset outside the extra bytes is
/// ERROR_INVALID_INDEX (server/class.c set_class_info).
fn set_class_long(hwnd: HWND, index: i32, value: u32, wide: bool) -> u32 {
    let r = with_class(hwnd, |c| {
        if index == GCL_WNDPROC {
            // Wine: dlls/win32u/class.c NtUserSetClassLong (alloc_winproc(newval, ansi)): the
            // new procedure is A or W as the function that set it.
            c.unicode = wide;
        }
        let slot = match index {
            GCL_STYLE => &mut c.style,
            GCL_WNDPROC => &mut c.wndproc,
            GCL_CBWNDEXTRA => {
                let old = c.wnd_extra as u32;
                c.wnd_extra = value as i32;
                return Ok(old);
            }
            GCL_HMODULE => &mut c.hinstance,
            GCL_HICON => &mut c.hicon,
            GCL_HICONSM => &mut c.hicon_sm,
            GCL_HCURSOR => &mut c.hcursor,
            GCL_HBRBACKGROUND => &mut c.hbr_background,
            GCL_MENUNAME => &mut c.menu_name,
            GCL_CBCLSEXTRA => return Err(ERROR_INVALID_PARAMETER),
            i => {
                let Some(b) = usize::try_from(i)
                    .ok()
                    .and_then(|i| c.extra.get_mut(i..i.checked_add(4)?))
                else {
                    return Err(ERROR_INVALID_INDEX);
                };
                let old = u32::from_le_bytes(b.try_into().unwrap_or([0; 4]));
                for (d, s) in b.iter_mut().zip(value.to_le_bytes()) {
                    *d = s;
                }
                return Ok(old);
            }
        };
        Ok(std::mem::replace(slot, value))
    });
    match r {
        Some(Ok(v)) => v,
        Some(Err(e)) => {
            crate::kernel32::set_last_error(e);
            0
        }
        None => 0,
    }
}

// Wine: dlls/win32u/class.c get_class_long_size (NtUserCallHwndParam GetClassLongA)
#[win32_derive::dllexport(nolock)]
pub fn GetClassLongA(ctx: &mut Context, hWnd: HWND, nIndex: i32) -> u32 {
    let v = get_class_long(hWnd, nIndex);
    wndproc_out(ctx, nIndex == GCL_WNDPROC, v, false)
}

// Wine: dlls/win32u/class.c get_class_long_size
#[win32_derive::dllexport(nolock)]
pub fn GetClassLongW(ctx: &mut Context, hWnd: HWND, nIndex: i32) -> u32 {
    let v = get_class_long(hWnd, nIndex);
    wndproc_out(ctx, nIndex == GCL_WNDPROC, v, true)
}

// Wine: dlls/win32u/class.c NtUserSetClassLong (set_class_long_size)
#[win32_derive::dllexport(nolock)]
pub fn SetClassLongA(ctx: &mut Context, hWnd: HWND, nIndex: i32, dwNewLong: u32) -> u32 {
    let old = set_class_long(hWnd, nIndex, dwNewLong, false);
    wndproc_out(ctx, nIndex == GCL_WNDPROC, old, false)
}

// Wine: dlls/win32u/class.c NtUserSetClassLong (set_class_long_size)
#[win32_derive::dllexport(nolock)]
pub fn SetClassLongW(ctx: &mut Context, hWnd: HWND, nIndex: i32, dwNewLong: u32) -> u32 {
    let old = set_class_long(hWnd, nIndex, dwNewLong, true);
    wndproc_out(ctx, nIndex == GCL_WNDPROC, old, true)
}

/// GetClassLongPtr, or SetClassLongPtr of `new`: the value before the call. The extra bytes
/// hold 8 bytes; the rest is as in Get/SetClassLong.
fn class_long_ptr(hwnd: HWND, index: i32, new: Option<u64>, wide: bool) -> u64 {
    if index >= 0 {
        let r = with_class(hwnd, |c| {
            qword_at(&mut c.extra, 0, index).map(|at| swap_qword(at, new))
        });
        return match r {
            Some(Some(v)) => v,
            Some(None) => {
                crate::kernel32::set_last_error(ERROR_INVALID_INDEX);
                0
            }
            None => 0,
        };
    }
    u64::from(match new {
        None => get_class_long(hwnd, index),
        // The style is a DWORD.
        Some(v) if index == GCL_STYLE => set_class_long(hwnd, index, v as u32, wide),
        Some(v) => set_class_long(hwnd, index, narrow(v), wide),
    })
}

// Microsoft: "GetClassLongPtrA function"; Wine: dlls/user32/user32.spec (-arch=win64)
#[win32_derive::dllexport(nolock)]
pub fn GetClassLongPtrA(ctx: &mut Context, hWnd: HWND, nIndex: i32) -> u64 {
    let v = class_long_ptr(hWnd, nIndex, None, false);
    long_ptr_out(ctx, nIndex == GCL_WNDPROC, v, false)
}

// Microsoft: "GetClassLongPtrW function"
// Wine: dlls/user32/tests/class.c test_class_name
#[win32_derive::dllexport(nolock)]
pub fn GetClassLongPtrW(ctx: &mut Context, hWnd: HWND, nIndex: i32) -> u64 {
    let v = class_long_ptr(hWnd, nIndex, None, true);
    long_ptr_out(ctx, nIndex == GCL_WNDPROC, v, true)
}

// Microsoft: "SetClassLongPtrA function"
// Wine: dlls/user32/tests/class.c test_class_name
#[win32_derive::dllexport(nolock)]
pub fn SetClassLongPtrA(ctx: &mut Context, hWnd: HWND, nIndex: i32, dwNewLong: u64) -> u64 {
    let old = class_long_ptr(hWnd, nIndex, Some(dwNewLong), false);
    long_ptr_out(ctx, nIndex == GCL_WNDPROC, old, false)
}

// Microsoft: "SetClassLongPtrW function"
// Wine: dlls/user32/tests/class.c test_class_name
#[win32_derive::dllexport(nolock)]
pub fn SetClassLongPtrW(ctx: &mut Context, hWnd: HWND, nIndex: i32, dwNewLong: u64) -> u64 {
    let old = class_long_ptr(hWnd, nIndex, Some(dwNewLong), true);
    long_ptr_out(ctx, nIndex == GCL_WNDPROC, old, true)
}

/// Wine: dlls/win32u/class.c get_class_long_size (size = 2): reads GCW_ATOM (-32) or a 16-bit
/// word from the class's extra bytes; other negative indices or out-of-bounds offsets return 0
/// with ERROR_INVALID_INDEX.
#[win32_derive::dllexport(nolock)]
pub fn GetClassWord(_ctx: &mut Context, hWnd: HWND, nIndex: i32) -> u16 {
    let r = with_class(hWnd, |c| match nIndex {
        GCW_ATOM => Some(c.atom),
        i => {
            let i = usize::try_from(i).ok()?;
            let b = c.extra.get(i..i.checked_add(2)?)?;
            Some(u16::from_le_bytes(b.try_into().ok()?))
        }
    });
    match r {
        Some(Some(v)) => v,
        Some(None) => {
            crate::kernel32::set_last_error(ERROR_INVALID_INDEX);
            0
        }
        None => 0,
    }
}

/// Wine: dlls/win32u/class.c NtUserSetClassWord (set_class_long_size with size = 2): writes a
/// 16-bit word in the class's extra bytes and returns the previous word; negative indices or
/// out-of-bounds offsets return 0 with ERROR_INVALID_INDEX.
#[win32_derive::dllexport(nolock)]
pub fn SetClassWord(_ctx: &mut Context, hWnd: HWND, nIndex: i32, wNewWord: u16) -> u16 {
    let r = with_class(hWnd, |c| {
        let Some(b) = usize::try_from(nIndex)
            .ok()
            .and_then(|i| c.extra.get_mut(i..i.checked_add(2)?))
        else {
            return Err(ERROR_INVALID_INDEX);
        };
        let old = u16::from_le_bytes(b.try_into().unwrap_or([0; 2]));
        for (d, s) in b.iter_mut().zip(wNewWord.to_le_bytes()) {
            *d = s;
        }
        Ok(old)
    });
    match r {
        Some(Ok(v)) => v,
        Some(Err(e)) => {
            crate::kernel32::set_last_error(e);
            0
        }
        None => 0,
    }
}

/// Wine: dlls/win32u/class.c NtUserUnregisterClass (server/class.c destroy_class): a class that
/// doesn't exist is FALSE with ERROR_CLASS_DOES_NOT_EXIST, one with windows FALSE with
/// ERROR_CLASS_HAS_WINDOWS; else it's removed. A program on the single-window path
/// (RegisterClass without THESEUS_CLASS_WINDOWS) has its one class kept by window.rs, which
/// doesn't keep the name: TRUE, as before, and the class stays.
fn unregister_class(ctx: &mut Context, name: u32, instance: u32, wide: bool) -> bool {
    let key = class_key(ctx, name, wide);
    // The class for the instance, as CreateWindowEx finds it (a null instance: the first found);
    // a system class not used yet is registered first, so it can be unregistered (Wine
    // registers them all at start-up).
    ensure_system_class(ctx, &key);
    let mut st = lock();
    let id = find_class_registered_in(&st.windows, &key, (instance != 0).then_some(instance));
    let Some(id) = id else {
        if st.windows.legacy_class {
            return true;
        }
        drop(st);
        crate::kernel32::set_last_error(ERROR_CLASS_DOES_NOT_EXIST);
        return false;
    };
    if st.windows.windows.values().any(|w| w.class == id) {
        drop(st);
        crate::kernel32::set_last_error(ERROR_CLASS_HAS_WINDOWS);
        return false;
    }
    st.windows.classes.retain(|c| c.id != id);
    drop(st);
    super::dce::forget_class(id);
    true
}

// Wine: dlls/user32/class.c UnregisterClassA (NtUserUnregisterClass)
#[win32_derive::dllexport(nolock)]
pub fn UnregisterClassA(ctx: &mut Context, lpClassName: u32, hInstance: u32) -> bool {
    unregister_class(ctx, lpClassName, hInstance, false)
}

// Wine: dlls/user32/class.c UnregisterClassW (NtUserUnregisterClass)
#[win32_derive::dllexport(nolock)]
pub fn UnregisterClassW(ctx: &mut Context, lpClassName: u32, hInstance: u32) -> bool {
    unregister_class(ctx, lpClassName, hInstance, true)
}

/// A window's class name, as registered (Wine: dlls/win32u/class.c NtUserGetClassName reads
/// the class's name; ours is its atom's in the user atom table).
pub(crate) fn class_name_of(hwnd: u32) -> Option<String> {
    let st = lock();
    let ws = &st.windows;
    let id = ws.windows.get(&hwnd)?.class;
    let Some(c) = class_by_id(ws, id) else {
        return Some(format!("#{id}"));
    };
    let spelled = c
        .atom
        .checked_sub(0xc000)
        .and_then(|i| ws.atoms.get(usize::from(i)))
        .cloned();
    Some(spelled.unwrap_or_else(|| c.name.clone()))
}

/// GetClassNameA/W's lookup: the name, or 0 with ERROR_INVALID_WINDOW_HANDLE (a legacy host
/// window keeps no class name: faked).
fn class_name_for(hwnd: u32) -> Option<String> {
    if hwnd == MESSAGE_HWND {
        return Some("Message".to_string());
    }
    if let Some(name) = class_name_of(hwnd) {
        return Some(name);
    }
    if is_window(hwnd) {
        crate::faked::faked!(
            "user32",
            "GetClassName: the legacy host window's class has no name"
        );
    }
    crate::kernel32::set_last_error(ERROR_INVALID_WINDOW_HANDLE);
    None
}

/// Wine: dlls/user32/class.c GetClassNameW (win32u NtUserGetClassName): a buffer of one unit or
/// less is 0 with ERROR_INSUFFICIENT_BUFFER; else up to count - 1 units and a NUL, their count
/// returned.
#[win32_derive::dllexport(nolock)]
pub fn GetClassNameW(ctx: &mut Context, hWnd: HWND, lpClassName: u32, nMaxCount: i32) -> i32 {
    if nMaxCount <= 1 {
        crate::kernel32::set_last_error(122); // ERROR_INSUFFICIENT_BUFFER
        return 0;
    }
    let Some(name) = class_name_for(hWnd.to_raw()) else {
        return 0;
    };
    let units: Vec<u16> = name
        .encode_utf16()
        .take(nMaxCount.wrapping_sub(1) as usize)
        .collect();
    for (i, u) in units.iter().chain(std::iter::once(&0)).enumerate() {
        ctx.memory
            .write::<u16>(lpClassName.wrapping_add((i as u32).wrapping_mul(2)), *u);
    }
    units.len() as i32
}

/// Wine: dlls/user32/class.c GetClassNameA: a count of 0 or less is 0; else the name in the
/// ANSI code page, up to count - 1 bytes and a NUL, their count returned.
#[win32_derive::dllexport(nolock)]
pub fn GetClassNameA(ctx: &mut Context, hWnd: HWND, lpClassName: u32, nMaxCount: i32) -> i32 {
    if nMaxCount <= 0 {
        return 0;
    }
    let Some(name) = class_name_for(hWnd.to_raw()) else {
        return 0;
    };
    let bytes: Vec<u8> = name
        .encode_utf16()
        .map(|u| crate::kernel32::unicode_to_cp1252(u).unwrap_or(b'?'))
        .take(nMaxCount.wrapping_sub(1) as usize)
        .collect();
    for (i, b) in bytes.iter().chain(std::iter::once(&0)).enumerate() {
        ctx.memory
            .write::<u8>(lpClassName.wrapping_add(i as u32), *b);
    }
    bytes.len() as i32
}

/// Wine: dlls/user32/class.c RealGetWindowClassW -> NtUserGetClassName(hwnd, TRUE, &name).
#[win32_derive::dllexport(nolock)]
pub fn RealGetWindowClassW(
    ctx: &mut Context,
    hwnd: HWND,
    ptszClassName: u32,
    cchClassNameMax: u32,
) -> u32 {
    crate::faked::faked!(
        "user32",
        "RealGetWindowClass: the registered class name, not the builtin class a superclass forwards to"
    );
    let max = i32::try_from(cchClassNameMax).unwrap_or(i32::MAX);
    GetClassNameW(ctx, hwnd, ptszClassName, max).max(0) as u32
}

/// Wine: dlls/user32/class.c RealGetWindowClassA.
#[win32_derive::dllexport(nolock)]
pub fn RealGetWindowClassA(ctx: &mut Context, hwnd: HWND, pszType: u32, cchType: u32) -> u32 {
    crate::faked::faked!(
        "user32",
        "RealGetWindowClass: the registered class name, not the builtin class a superclass forwards to"
    );
    let max = i32::try_from(cchType).unwrap_or(i32::MAX);
    GetClassNameA(ctx, hwnd, pszType, max).max(0) as u32
}

/// Wine: dlls/user32/dialog.c GetDlgCtrlID: GetWindowLongPtrW(GWLP_ID) (0 with
/// ERROR_INVALID_WINDOW_HANDLE for no window).
#[win32_derive::dllexport(nolock)]
pub fn GetDlgCtrlID(_ctx: &mut Context, hWnd: HWND) -> i32 {
    match with_window(hWnd, |w| w.id) {
        Some(id) => id as i32,
        None if legacy_host_window() == Some(hWnd.to_raw()) => {
            // A top-level window's id: its menu, none here.
            note_legacy_host(hWnd.to_raw(), "GetDlgCtrlID");
            0
        }
        None => {
            crate::kernel32::set_last_error(ERROR_INVALID_WINDOW_HANDLE);
            0
        }
    }
}

/// Wine: dlls/win32u/sysparams.c NtUserMessageBeep: TRUE (the driver beeps; no sound here:
/// faked).
#[win32_derive::dllexport(nolock)]
pub fn MessageBeep(_ctx: &mut Context, _uType: u32) -> bool {
    crate::faked::faked!("user32", "MessageBeep: no sound");
    true
}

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
    user32::{HWND, WndClass, state},
};

pub struct ClassInfo {
    pub name: String,
    pub atom: u16,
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
    /// Registered with the W function: its windows' procedure takes Unicode messages.
    pub unicode: bool,
}

pub struct WndInfo {
    pub class: u16,
    pub wndproc: u32,
    /// IsWindowUnicode: the procedure is a W one (its class's; SetWindowLongA/W(GWL_WNDPROC)
    /// changes it).
    pub unicode: bool,
    pub style: u32,
    pub ex_style: u32,
    pub parent: u32,
    pub id: u32,
    pub hinstance: u32,
    pub userdata: u32,
    pub extra: Vec<u8>,
    pub rect: RECT,
    pub visible: bool,
}

#[derive(Default)]
pub struct Windows {
    pub classes: Vec<ClassInfo>,
    pub windows: BTreeMap<u32, WndInfo>,
    pub next_hwnd: u32,
    pub focus: u32,
    pub messages: Vec<String>,
    /// Window properties (SetProp): (hwnd, lowercase name or "#atom") -> value.
    pub props: BTreeMap<(u32, String), u32>,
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
    } else if wide {
        Err(ctx
            .memory
            .read_wstr(p)
            .to_string_lossy()
            .to_ascii_lowercase())
    } else {
        Err(ctx.memory.read_str(p).to_ascii_lowercase())
    }
}

/// Windows' predefined control classes, which Unreal subclasses: registered on first use,
/// handled by DefWindowProc.
const SYSTEM_CLASSES: &[&str] = &[
    "button",
    "combobox",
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

fn ensure_system_class(ctx: &mut Context, key: &Result<u16, String>) {
    let Err(name) = key else { return };
    if !SYSTEM_CLASSES.contains(&name.as_str()) || find_class_registered(key).is_some() {
        return;
    }
    // DefWindowProc, as the program has it: W, else A (a program importing only one has only
    // that one; Prey's engine imports DefWindowProcA); 0 (call_wndproc's DefWindowProc) with
    // neither.
    let wndproc = ctx
        .try_proc_addr(super::DefWindowProcW_stdcall)
        .or_else(|| ctx.try_proc_addr(super::DefWindowProcA_stdcall))
        .unwrap_or(0);
    let mut ws = state().windows.borrow_mut();
    let atom = 0xc000 + ws.classes.len() as u16;
    ws.classes.push(ClassInfo {
        name: name.clone(),
        atom,
        style: 0,
        wndproc,
        cls_extra: 0,
        wnd_extra: 0,
        hinstance: 0,
        hicon: 0,
        hcursor: 0,
        hbr_background: 0,
        menu_name: 0,
        hicon_sm: 0,
        unicode: ctx.try_proc_addr(super::DefWindowProcW_stdcall).is_some(),
    });
}

fn find_class(ctx: &mut Context, key: &Result<u16, String>) -> Option<u16> {
    ensure_system_class(ctx, key);
    find_class_registered(key)
}

fn find_class_registered(key: &Result<u16, String>) -> Option<u16> {
    let w = state().windows.borrow();
    w.classes
        .iter()
        .find(|c| match key {
            Ok(atom) => c.atom == *atom,
            Err(name) => c.name == *name,
        })
        .map(|c| c.atom)
}

/// Call a window procedure (guest code or a builtin such as DefWindowProc), returning its
/// result. 0 is DefWindowProc: a system class registered for a program that imports neither
/// DefWindowProcA nor W has no guest address for it.
pub fn call_wndproc(ctx: &mut Context, wndproc: u32, hwnd: u32, msg: u32, w: u32, l: u32) -> u32 {
    if wndproc == 0 {
        return super::DefWindowProcW(ctx, HWND::from_raw(hwnd), msg.try_into(), w, l);
    }
    let f: Cont = ctx.indirect32(wndproc);
    ctx.call_guest(f, &[hwnd, msg, w, l])
}

/// SendMessage: run the window's procedure on this message now.
pub fn send_message(ctx: &mut Context, hwnd: u32, msg: u32, w: u32, l: u32) -> u32 {
    crate::trace::note_message(msg, w);
    let wndproc = state()
        .windows
        .borrow()
        .windows
        .get(&hwnd)
        .map(|w| w.wndproc);
    match wndproc {
        Some(p) => call_wndproc(ctx, p, hwnd, msg, w, l),
        _ => {
            log::warn!("SendMessage({hwnd:#x}, {msg:#x}): no such window");
            0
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
pub fn register_class(ctx: &mut Context, p: u32, wide: bool) -> u16 {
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

fn register_class_ex(ctx: &mut Context, p: u32, wide: bool) -> u16 {
    // WNDCLASSEX: cbSize style lpfnWndProc cbClsExtra cbWndExtra hInstance hIcon hCursor
    // hbrBackground lpszMenuName lpszClassName hIconSm
    let f: Vec<u32> = (0..12).map(|i| ctx.memory.read::<u32>(p + 4 * i)).collect();
    let r = |o: u32| f[o as usize / 4];
    let name_ptr = r(40);
    let name = match class_key(ctx, name_ptr, wide) {
        Err(name) => name,
        Ok(atom) => format!("#{atom}"),
    };
    if find_class(ctx, &Err(name.clone())).is_some() {
        crate::kernel32::set_last_error(1410); // ERROR_CLASS_ALREADY_EXISTS
        return 0;
    }
    let mut ws = state().windows.borrow_mut();
    let atom = 0xc000 + ws.classes.len() as u16;
    let class = ClassInfo {
        name,
        atom,
        style: r(4),
        wndproc: r(8),
        cls_extra: r(12) as i32,
        wnd_extra: r(16) as i32,
        hinstance: r(20),
        hicon: r(24),
        hcursor: r(28),
        hbr_background: r(32),
        menu_name: r(36),
        hicon_sm: r(44),
        unicode: wide,
    };
    log::info!("RegisterClassEx({:?}) = {atom:#x}", class.name);
    // window.rs keeps one class for painting (its background); that is never needed for
    // these windows' content, so keep it to the procedure.
    let wndproc = ctx.indirect32(class.wndproc);
    ws.classes.push(class);
    drop(ws);
    *state().wndclass.borrow_mut() = Some(WndClass {
        wndproc,
        background: None,
    });
    atom
}

#[win32_derive::dllexport]
pub fn RegisterClassExW(ctx: &mut Context, lpwcx: u32) -> u16 {
    register_class_ex(ctx, lpwcx, true)
}

#[win32_derive::dllexport]
pub fn RegisterClassExA(ctx: &mut Context, lpwcx: u32) -> u16 {
    register_class_ex(ctx, lpwcx, false)
}

fn get_class_info_ex(ctx: &mut Context, name: u32, out: u32, wide: bool) -> u32 {
    let key = class_key(ctx, name, wide);
    let atom = find_class(ctx, &key);
    let ws = state().windows.borrow();
    let Some(c) = atom.and_then(|atom| ws.classes.iter().find(|c| c.atom == atom)) else {
        drop(ws);
        crate::kernel32::set_last_error(1411); // ERROR_CLASS_DOES_NOT_EXIST
        return 0;
    };
    let vals = [
        48,
        c.style,
        c.wndproc,
        c.cls_extra as u32,
        c.wnd_extra as u32,
        c.hinstance,
        c.hicon,
        c.hcursor,
        c.hbr_background,
        c.menu_name,
        name,
        c.hicon_sm,
    ];
    let atom = c.atom;
    drop(ws);
    for (i, v) in vals.iter().enumerate() {
        ctx.memory.write::<u32>(out + 4 * i as u32, *v);
    }
    atom as u32
}

#[win32_derive::dllexport]
pub fn GetClassInfoExW(ctx: &mut Context, _hInstance: u32, lpszClass: u32, lpwcx: u32) -> u32 {
    get_class_info_ex(ctx, lpszClass, lpwcx, true)
}

#[win32_derive::dllexport]
pub fn GetClassInfoExA(ctx: &mut Context, _hInstance: u32, lpszClass: u32, lpwcx: u32) -> u32 {
    get_class_info_ex(ctx, lpszClass, lpwcx, false)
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
    let key = class_key(ctx, class, wide);
    let atom = find_class(ctx, &key)?;
    let (wndproc, wnd_extra, unicode) = {
        let ws = state().windows.borrow();
        let c = ws.classes.iter().find(|c| c.atom == atom).unwrap();
        (c.wndproc, c.wnd_extra.max(0) as usize, c.unicode)
    };
    let title = if name == 0 {
        String::new()
    } else if wide {
        ctx.memory.read_wstr(name).to_string_lossy()
    } else {
        ctx.memory.read_str(name).to_string()
    };
    let [x, y, mut w, mut h] = xywh;
    const CW_USEDEFAULT: i32 = 0x8000_0000u32 as i32;
    let (x, y) = if x == CW_USEDEFAULT { (0, 0) } else { (x, y) };
    if w == CW_USEDEFAULT {
        w = 640;
        h = 480;
    }
    let top_level = style & WS_CHILD == 0;
    let hwnd = {
        let mut ws = state().windows.borrow_mut();
        ws.next_hwnd = ws.next_hwnd.max(0x1_0010) + 4;
        let hwnd = ws.next_hwnd;
        ws.windows.insert(
            hwnd,
            WndInfo {
                class: atom,
                wndproc,
                unicode,
                style,
                ex_style,
                parent,
                id: if top_level { 0 } else { menu },
                hinstance,
                userdata: 0,
                extra: vec![0; wnd_extra],
                rect: RECT {
                    left: x,
                    top: y,
                    right: x + w,
                    bottom: y + h,
                },
                visible: style & WS_VISIBLE != 0,
            },
        );
        hwnd
    };
    log::info!("CreateWindowEx({key:?}, {title:?}, {w}x{h}, style {style:#x}) = {hwnd:#x}");
    if top_level && state().window.borrow().is_none() {
        state().create_host_window(HWND::from_raw(hwnd), &title, x, y, w as u32, h as u32);
    } else if top_level && style & WS_VISIBLE != 0 {
        take_host_window(ctx, hwnd);
    }

    // CREATESTRUCT on the guest stack, for WM_NCCREATE and WM_CREATE.
    let saved_esp = ctx.cpu.regs.esp;
    let cs = (saved_esp - 0x40) & !0xf;
    ctx.cpu.regs.esp = cs;
    for (i, v) in [
        param, hinstance, menu, parent, h as u32, w as u32, y as u32, x as u32, style, name, class,
        ex_style,
    ]
    .iter()
    .enumerate()
    {
        ctx.memory.write::<u32>(cs + 4 * i as u32, *v);
    }
    let ok = send_message(ctx, hwnd, WM_NCCREATE, 0, cs) != 0
        && send_message(ctx, hwnd, WM_CREATE, 0, cs) != u32::MAX;
    ctx.cpu.regs.esp = saved_esp;
    if !ok {
        log::warn!("CreateWindowEx: creation refused by the window procedure");
        state().windows.borrow_mut().windows.remove(&hwnd);
        return Some(HWND::null());
    }
    send_message(
        ctx,
        hwnd,
        WM_SIZE,
        0,
        (h as u32) << 16 | (w as u32 & 0xffff),
    );
    send_message(
        ctx,
        hwnd,
        WM_MOVE,
        0,
        (y as u32) << 16 | (x as u32 & 0xffff),
    );
    Some(HWND::from_raw(hwnd))
}

#[win32_derive::dllexport]
pub fn DestroyWindow(ctx: &mut Context, hWnd: HWND) -> bool {
    let hwnd = hWnd.to_raw();
    if !state().windows.borrow().windows.contains_key(&hwnd) {
        return false;
    }
    send_message(ctx, hwnd, WM_DESTROY, 0, 0);
    send_message(ctx, hwnd, WM_NCDESTROY, 0, 0);
    let mut ws = state().windows.borrow_mut();
    ws.windows.remove(&hwnd);
    ws.props.retain(|(h, _), _| *h != hwnd);
    true
}

fn with_window<R>(hwnd: HWND, f: impl FnOnce(&mut WndInfo) -> R) -> Option<R> {
    state()
        .windows
        .borrow_mut()
        .windows
        .get_mut(&hwnd.to_raw())
        .map(f)
}

fn get_window_long(hwnd: HWND, index: i32) -> u32 {
    with_window(hwnd, |w| match index {
        GWL_WNDPROC => w.wndproc,
        GWL_HINSTANCE => w.hinstance,
        GWL_HWNDPARENT => w.parent,
        GWL_ID => w.id,
        GWL_STYLE => w.style,
        GWL_EXSTYLE => w.ex_style,
        GWL_USERDATA => w.userdata,
        i if i >= 0 && (i as usize + 4) <= w.extra.len() => {
            u32::from_le_bytes(w.extra[i as usize..i as usize + 4].try_into().unwrap())
        }
        i => {
            log::warn!("GetWindowLong({hwnd:?}, {i}): unsupported index");
            0
        }
    })
    .unwrap_or(0)
}

fn set_window_long(hwnd: HWND, index: i32, value: u32, wide: bool) -> u32 {
    with_window(hwnd, |w| {
        if index == GWL_WNDPROC {
            // Wine: dlls/win32u/window.c set_window_long (WINPROC_AllocProc(newval, ansi)):
            // the new procedure is A or W as the function that set it.
            w.unicode = wide;
        }
        let slot = match index {
            GWL_WNDPROC => &mut w.wndproc,
            GWL_HINSTANCE => &mut w.hinstance,
            GWL_HWNDPARENT => &mut w.parent,
            GWL_ID => &mut w.id,
            GWL_STYLE => &mut w.style,
            GWL_EXSTYLE => &mut w.ex_style,
            GWL_USERDATA => &mut w.userdata,
            i if i >= 0 && (i as usize + 4) <= w.extra.len() => {
                let r = &mut w.extra[i as usize..i as usize + 4];
                let old = u32::from_le_bytes(r.try_into().unwrap());
                r.copy_from_slice(&value.to_le_bytes());
                return old;
            }
            i => {
                log::warn!("SetWindowLong({hwnd:?}, {i}): unsupported index");
                return 0;
            }
        };
        std::mem::replace(slot, value)
    })
    .unwrap_or(0)
}

#[win32_derive::dllexport]
pub fn GetWindowLongW(_ctx: &mut Context, hWnd: HWND, nIndex: i32) -> u32 {
    get_window_long(hWnd, nIndex)
}

#[win32_derive::dllexport]
pub fn GetWindowLongA(_ctx: &mut Context, hWnd: HWND, nIndex: i32) -> u32 {
    get_window_long(hWnd, nIndex)
}

// Wine: dlls/user32/win.c SetWindowLongW (dlls/win32u/window.c set_window_long)
#[win32_derive::dllexport]
pub fn SetWindowLongW(_ctx: &mut Context, hWnd: HWND, nIndex: i32, dwNewLong: u32) -> u32 {
    set_window_long(hWnd, nIndex, dwNewLong, true)
}

// Wine: dlls/user32/win.c SetWindowLongA (dlls/win32u/window.c set_window_long, ansi)
#[win32_derive::dllexport]
pub fn SetWindowLongA(_ctx: &mut Context, hWnd: HWND, nIndex: i32, dwNewLong: u32) -> u32 {
    set_window_long(hWnd, nIndex, dwNewLong, false)
}

#[win32_derive::dllexport]
pub fn CallWindowProcW(
    ctx: &mut Context,
    lpPrevWndFunc: u32,
    hWnd: HWND,
    Msg: u32,
    wParam: u32,
    lParam: u32,
) -> u32 {
    call_wndproc(ctx, lpPrevWndFunc, hWnd.to_raw(), Msg, wParam, lParam)
}

#[win32_derive::dllexport]
pub fn CallWindowProcA(
    ctx: &mut Context,
    lpPrevWndFunc: u32,
    hWnd: HWND,
    Msg: u32,
    wParam: u32,
    lParam: u32,
) -> u32 {
    call_wndproc(ctx, lpPrevWndFunc, hWnd.to_raw(), Msg, wParam, lParam)
}

#[win32_derive::dllexport]
pub fn IsWindow(_ctx: &mut Context, hWnd: HWND) -> bool {
    state()
        .windows
        .borrow()
        .windows
        .contains_key(&hWnd.to_raw())
}

/// IsWindowUnicode: whether the window's procedure takes Unicode messages; FALSE for a handle
/// that isn't a window, as Wine's.
// Wine: dlls/win32u/window.c is_window_unicode (get_window_wndproc_handle's ansi flag)
#[win32_derive::dllexport]
pub fn IsWindowUnicode(_ctx: &mut Context, hWnd: HWND) -> bool {
    if let Some(u) = with_window(hWnd, |w| w.unicode) {
        return u;
    }
    if state().window.borrow().is_some() && !hWnd.is_null() {
        // window.rs's single host window (no class record): its A/W isn't kept.
        crate::faked::faked!(
            "user32",
            "IsWindowUnicode on window.rs's host window: FALSE (A/W not tracked)"
        );
    }
    false
}

#[win32_derive::dllexport]
pub fn IsWindowVisible(_ctx: &mut Context, hWnd: HWND) -> bool {
    with_window(hWnd, |w| w.visible).unwrap_or(false)
}

/// ShowWindow's bookkeeping (window.rs posts the activation messages).
pub fn set_visible(hwnd: HWND, cmd: u32) -> bool {
    with_window(hwnd, |w| std::mem::replace(&mut w.visible, cmd != 0)).unwrap_or(false)
}

/// The host window shows the program's first top-level window. When another top-level window
/// becomes visible while that one is hidden or gone (Unreal's launcher first creates its log
/// window, hidden, then the game's viewport), the host window moves over to it: it takes the
/// new window's handle (painting and input go there) and size.
pub fn take_host_window(ctx: &mut Context, hwnd: u32) {
    let (top_level, rect) = match state().windows.borrow().windows.get(&hwnd) {
        Some(w) => (w.style & WS_CHILD == 0, w.rect),
        None => return,
    };
    let host = state().window.borrow().clone();
    let Some(host) = host else { return };
    let old = host.borrow().hwnd.to_raw();
    let old_shown = state()
        .windows
        .borrow()
        .windows
        .get(&old)
        .is_some_and(|w| w.visible);
    if !top_level || old == hwnd || old_shown {
        return;
    }
    log::info!("host window: {old:#x} -> {hwnd:#x}");
    let mut host = host.borrow_mut();
    host.hwnd = HWND::from_raw(hwnd);
    host.dirty = true;
    let (w, h) = (
        (rect.right - rect.left).max(1) as u32,
        (rect.bottom - rect.top).max(1) as u32,
    );
    if (w, h) != (host.width, host.height) {
        host.resize(ctx, w, h);
    }
}

#[win32_derive::dllexport]
pub fn IsZoomed(_ctx: &mut Context, _hWnd: HWND) -> bool {
    false
}

#[win32_derive::dllexport]
pub fn GetWindowRect(ctx: &mut Context, hWnd: HWND, lpRect: Ptr<RECT>) -> bool {
    if hWnd.to_raw() == super::DESKTOP_HWND {
        return lpRect
            .write(&mut ctx.memory, super::desktop_rect())
            .is_some();
    }
    let Some(rect) = with_window(hWnd, |w| w.rect) else {
        return false;
    };
    lpRect.write(&mut ctx.memory, rect).is_some()
}

/// GetWindowPlacement: shown normally, at its rect (WINDOWPLACEMENT, 44 bytes).
#[win32_derive::dllexport]
pub fn GetWindowPlacement(ctx: &mut Context, hWnd: HWND, lpwndpl: u32) -> bool {
    let Some(rect) = with_window(hWnd, |w| w.rect) else {
        return false;
    };
    ctx.memory[lpwndpl + 4..][..40].fill(0);
    ctx.memory.write::<u32>(lpwndpl, 44);
    ctx.memory.write::<u32>(lpwndpl + 8, 1); // SW_SHOWNORMAL
    ctx.memory.write(lpwndpl + 28, rect);
    true
}

/// MoveWindow/SetWindowPos bookkeeping.
pub fn set_rect(hwnd: HWND, rect: RECT) {
    with_window(hwnd, |w| w.rect = rect);
}

/// A known window's rect (None for an unknown hWnd).
pub fn get_rect(hwnd: HWND) -> Option<RECT> {
    with_window(hwnd, |w| w.rect)
}

#[win32_derive::dllexport]
pub fn AdjustWindowRect(_ctx: &mut Context, _lpRect: u32, _dwStyle: u32, _bMenu: bool) -> bool {
    true // windows have no frame: the client area is the whole window
}

#[win32_derive::dllexport]
pub fn AdjustWindowRectEx(
    _ctx: &mut Context,
    _lpRect: u32,
    _dwStyle: u32,
    _bMenu: bool,
    _dwExStyle: u32,
) -> bool {
    true
}

#[win32_derive::dllexport]
pub fn GetFocus(_ctx: &mut Context) -> HWND {
    let w = state().window.borrow();
    w.as_ref().map(|w| w.borrow().hwnd).unwrap_or(HWND::null())
}

#[win32_derive::dllexport]
pub fn GetCapture(_ctx: &mut Context) -> HWND {
    HWND::null()
}

#[win32_derive::dllexport]
pub fn SetActiveWindow(ctx: &mut Context, hWnd: HWND) -> HWND {
    let prev = GetFocus(ctx);
    let _ = hWnd;
    prev
}

#[win32_derive::dllexport]
pub fn SetForegroundWindow(_ctx: &mut Context, _hWnd: HWND) -> bool {
    true
}

#[win32_derive::dllexport]
pub fn GetMessageTime(_ctx: &mut Context) -> u32 {
    host::host().time()
}

#[win32_derive::dllexport]
pub fn ClipCursor(_ctx: &mut Context, _lpRect: u32) -> bool {
    true
}

#[win32_derive::dllexport]
pub fn GetMenu(_ctx: &mut Context, _hWnd: HWND) -> u32 {
    0
}

#[win32_derive::dllexport]
pub fn RegisterWindowMessageW(ctx: &mut Context, lpString: Ptr<u16>) -> u32 {
    let name = ctx.memory.read_wstr(lpString.addr).to_string_lossy();
    register_window_message(name)
}

#[win32_derive::dllexport]
pub fn RegisterWindowMessageA(ctx: &mut Context, lpString: Ptr<u8>) -> u32 {
    let name = ctx.memory.read_str(lpString.addr).to_string();
    register_window_message(name)
}

fn register_window_message(name: String) -> u32 {
    let mut ws = state().windows.borrow_mut();
    let i = match ws
        .messages
        .iter()
        .position(|m| m.eq_ignore_ascii_case(&name))
    {
        Some(i) => i,
        None => {
            ws.messages.push(name);
            ws.messages.len() - 1
        }
    };
    0xc100 + i as u32
}

#[win32_derive::dllexport]
pub fn SystemParametersInfoW(
    ctx: &mut Context,
    uiAction: u32,
    _uiParam: u32,
    pvParam: u32,
    _fWinIni: u32,
) -> bool {
    const SPI_GETWORKAREA: u32 = 0x30;
    match uiAction {
        SPI_GETWORKAREA if pvParam != 0 => {
            for (i, v) in [0u32, 0, 1024, 768].iter().enumerate() {
                ctx.memory.write::<u32>(pvParam + 4 * i as u32, *v);
            }
        }
        // SPI_GETMOUSE (thresholds and acceleration), SPI_GETSCREENSAVEACTIVE: all off.
        0x03 if pvParam != 0 => {
            for i in 0..3 {
                ctx.memory.write::<u32>(pvParam + 4 * i, 0);
            }
        }
        0x10 if pvParam != 0 => ctx.memory.write::<u32>(pvParam, 0),
        // Setters (and anything else): accept and ignore.
        _ => {}
    }
    true
}

#[win32_derive::dllexport]
pub fn SystemParametersInfoA(
    ctx: &mut Context,
    uiAction: u32,
    uiParam: u32,
    pvParam: u32,
    fWinIni: u32,
) -> bool {
    SystemParametersInfoW(ctx, uiAction, uiParam, pvParam, fWinIni)
}

/// A property name argument: an atom (below 0x10000) or a string; names are case-insensitive.
fn prop_key(ctx: &Context, hwnd: HWND, name: u32, wide: bool) -> (u32, String) {
    let name = match class_key(ctx, name, wide) {
        Ok(atom) => format!("#{atom}"),
        Err(name) => name,
    };
    (hwnd.to_raw(), name)
}

fn set_prop(ctx: &Context, hwnd: HWND, name: u32, data: u32, wide: bool) -> bool {
    let key = prop_key(ctx, hwnd, name, wide);
    state().windows.borrow_mut().props.insert(key, data);
    true
}

fn get_prop(ctx: &Context, hwnd: HWND, name: u32, wide: bool) -> u32 {
    let key = prop_key(ctx, hwnd, name, wide);
    state()
        .windows
        .borrow()
        .props
        .get(&key)
        .copied()
        .unwrap_or(0)
}

fn remove_prop(ctx: &Context, hwnd: HWND, name: u32, wide: bool) -> u32 {
    let key = prop_key(ctx, hwnd, name, wide);
    state().windows.borrow_mut().props.remove(&key).unwrap_or(0)
}

#[win32_derive::dllexport]
pub fn SetPropA(ctx: &mut Context, hWnd: HWND, lpString: u32, hData: u32) -> bool {
    set_prop(ctx, hWnd, lpString, hData, false)
}

#[win32_derive::dllexport]
pub fn SetPropW(ctx: &mut Context, hWnd: HWND, lpString: u32, hData: u32) -> bool {
    set_prop(ctx, hWnd, lpString, hData, true)
}

#[win32_derive::dllexport]
pub fn GetPropA(ctx: &mut Context, hWnd: HWND, lpString: u32) -> u32 {
    get_prop(ctx, hWnd, lpString, false)
}

#[win32_derive::dllexport]
pub fn GetPropW(ctx: &mut Context, hWnd: HWND, lpString: u32) -> u32 {
    get_prop(ctx, hWnd, lpString, true)
}

#[win32_derive::dllexport]
pub fn RemovePropA(ctx: &mut Context, hWnd: HWND, lpString: u32) -> u32 {
    remove_prop(ctx, hWnd, lpString, false)
}

#[win32_derive::dllexport]
pub fn RemovePropW(ctx: &mut Context, hWnd: HWND, lpString: u32) -> u32 {
    remove_prop(ctx, hWnd, lpString, true)
}

/// The parent of a child window, or the owner of a top-level one.
#[win32_derive::dllexport]
pub fn GetParent(_ctx: &mut Context, hWnd: HWND) -> HWND {
    HWND::from_raw(with_window(hWnd, |w| w.parent).unwrap_or(0))
}

#[win32_derive::dllexport]
pub fn IsWindowEnabled(_ctx: &mut Context, hWnd: HWND) -> bool {
    const WS_DISABLED: u32 = 0x0800_0000;
    with_window(hWnd, |w| w.style & WS_DISABLED == 0).unwrap_or(false)
}

/// Windows are never minimized here.
#[win32_derive::dllexport]
pub fn IsIconic(_ctx: &mut Context, _hWnd: HWND) -> bool {
    false
}

/// The program's windows are the only ones, all on one thread (id 1) of one process (id 1).
#[win32_derive::dllexport]
pub fn GetWindowThreadProcessId(ctx: &mut Context, hWnd: HWND, lpdwProcessId: u32) -> u32 {
    if !state()
        .windows
        .borrow()
        .windows
        .contains_key(&hWnd.to_raw())
    {
        return 0;
    }
    if lpdwProcessId != 0 {
        ctx.memory.write::<u32>(lpdwProcessId, 1);
    }
    1
}

/// SendMessage that can't time out: the target is always this thread's own window.
#[win32_derive::dllexport]
pub fn SendMessageTimeoutW(
    ctx: &mut Context,
    hWnd: HWND,
    Msg: u32,
    wParam: u32,
    lParam: u32,
    _fuFlags: u32,
    _uTimeout: u32,
    lpdwResult: u32,
) -> u32 {
    if !state()
        .windows
        .borrow()
        .windows
        .contains_key(&hWnd.to_raw())
    {
        return 0;
    }
    let r = send_message(ctx, hWnd.to_raw(), Msg, wParam, lParam);
    if lpdwResult != 0 {
        ctx.memory.write::<u32>(lpdwResult, r);
    }
    1
}

/// No other program's windows exist (see FindWindowA).
#[win32_derive::dllexport]
pub fn FindWindowExA(
    _ctx: &mut Context,
    _hWndParent: HWND,
    _hWndChildAfter: HWND,
    _lpszClass: u32,
    _lpszWindow: u32,
) -> HWND {
    HWND::null()
}

#[win32_derive::dllexport]
pub fn FindWindowExW(
    _ctx: &mut Context,
    _hWndParent: HWND,
    _hWndChildAfter: HWND,
    _lpszClass: u32,
    _lpszWindow: u32,
) -> HWND {
    HWND::null()
}

/// A modeless dialog (CreateDialogParam) without its template's controls: a hidden "#32770"
/// window whose messages go straight to the dialog procedure, which gets WM_INITDIALOG.
/// Enough for splash screens; dialogs never become the host window.
pub fn create_dialog(ctx: &mut Context, parent: u32, dlgproc: u32, param: u32) -> HWND {
    const WM_INITDIALOG: u32 = 0x0110;
    const WS_POPUP: u32 = 0x8000_0000;
    let Some(atom) = find_class(ctx, &Err("#32770".into())) else {
        return HWND::null();
    };
    let hwnd = {
        let mut ws = state().windows.borrow_mut();
        ws.next_hwnd = ws.next_hwnd.max(0x1_0010) + 4;
        let hwnd = ws.next_hwnd;
        ws.windows.insert(
            hwnd,
            WndInfo {
                class: atom,
                wndproc: dlgproc,
                unicode: false, // (CreateDialogParam's A/W isn't passed down)
                style: WS_POPUP,
                ex_style: 0,
                parent,
                id: 0,
                hinstance: 0,
                userdata: 0,
                extra: vec![0; 30], // DLGWINDOWEXTRA
                rect: RECT::default(),
                visible: false,
            },
        );
        hwnd
    };
    log::info!("CreateDialogParam: dialog {hwnd:#x} (no controls)");
    call_wndproc(ctx, dlgproc, hwnd, WM_INITDIALOG, 0, param);
    HWND::from_raw(hwnd)
}

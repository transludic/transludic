//! user32's builtin control classes that are modelled (ListBox, Edit, ComboBox and its
//! ComboLBox list): their window procedures
//! live in winapi, at reserved guest addresses that are the classes' GCL_WNDPROC, and
//! call_wndproc runs them (wnd.rs hooks: ensure_system_class takes class_proc, call_wndproc
//! asks dispatch first). Each control's state is host-side, keyed by its window, dropped at
//! WM_NCDESTROY.
//!
//! The control procedures are Wine ports kept in their own files (listbox.rs, edit.rs) so
//! they can be replaced as units; this dispatch is our own.
// provenance-file: wine-informed dlls/user32/winproc.c

use crate::user32::HWND;
use runtime::{Cont, Context};

/// The ListBox class's window procedure (A and W share one: the message's kind picks the
/// string handling, as Wine's builtin winproc pairs do).
pub const LISTBOX_PROC: u32 = 0xfafa_0010;
/// The Edit class's window procedure.
pub const EDIT_PROC: u32 = 0xfafa_0011;
/// The ComboBox class's window procedure (its ComboLBox list runs LISTBOX_PROC, as Wine's
/// ComboLBox class runs the listbox procedure).
pub const COMBO_PROC: u32 = 0xfafa_0012;
/// The Static class's window procedure (Wine: dlls/user32/static.c StaticWndProc_common).
pub const STATIC_PROC: u32 = 0xfafa_0014;
/// The Button class's window procedure (Wine: dlls/user32/button.c ButtonWndProc_common).
pub const BUTTON_PROC: u32 = 0xfafa_0015;

/// The window procedure of the modelled builtin class `name` (lower case), if any.
pub(crate) fn class_proc(name: &str) -> Option<u32> {
    match name {
        "listbox" | "combolbox" => Some(LISTBOX_PROC),
        "edit" => Some(EDIT_PROC),
        "combobox" => Some(COMBO_PROC),
        "mdiclient" => Some(super::mdi::MDICLIENT_PROC),
        "static" => Some(STATIC_PROC),
        "button" => Some(BUTTON_PROC),
        _ => None,
    }
}

/// Run a modelled control's procedure when `wndproc` is one: Some(result).
pub(crate) fn dispatch(
    ctx: &mut Context,
    wndproc: u32,
    hwnd: u32,
    msg: u32,
    w: u32,
    l: u32,
    kind: Option<bool>,
) -> Option<u32> {
    if !is_control_proc(wndproc) {
        return None;
    }
    let wide = kind.unwrap_or_else(|| {
        super::wnd::with_window(HWND::from_raw(hwnd), |w| w.unicode).unwrap_or(false)
    });
    Some(super::message::in_window_proc(|| match wndproc {
        LISTBOX_PROC => super::listbox::proc(ctx, hwnd, msg, w, l, wide),
        EDIT_PROC => super::edit::proc(ctx, hwnd, msg, w, l, wide),
        super::mdi::MDICLIENT_PROC => super::mdi::proc(ctx, hwnd, msg, w, l, wide),
        STATIC_PROC => super::stdctrl::static_proc(ctx, hwnd, msg, w, l, wide),
        BUTTON_PROC => super::stdctrl::button_proc(ctx, hwnd, msg, w, l, wide),
        _ => super::combo::proc(ctx, hwnd, msg, w, l, wide),
    }))
}

/// Whether `wndproc` is one of the modelled controls' procedures.
pub(crate) fn is_control_proc(wndproc: u32) -> bool {
    matches!(
        wndproc,
        LISTBOX_PROC
            | EDIT_PROC
            | COMBO_PROC
            | super::mdi::MDICLIENT_PROC
            | STATIC_PROC
            | BUTTON_PROC
    )
}

/// After SetWindowPos/MoveWindow sized a modelled control: WM_SIZE(SIZE_RESTORED, client
/// size), which Windows' DefWindowProc sends from WM_WINDOWPOSCHANGED (Wine:
/// dlls/win32u/defwnd.c handle_window_pos_changed). Only the modelled controls get it here:
/// set_window_pos sends no WM_WINDOWPOSCHANGED to class windows yet, and the controls lay
/// themselves out on WM_SIZE (Wine: EDIT_WM_Size, COMBO_Size, LISTBOX's WM_SIZE).
pub(crate) fn sized(ctx: &mut Context, hwnd: u32, old_client: Option<(i32, i32)>) {
    let Some(proc) = super::wnd::with_window(HWND::from_raw(hwnd), |w| w.wndproc) else {
        return;
    };
    if !matches!(
        proc,
        LISTBOX_PROC | EDIT_PROC | COMBO_PROC | super::mdi::MDICLIENT_PROC
    ) {
        return;
    }
    let (cw, ch) = client(hwnd);
    if old_client == Some((cw, ch)) {
        return;
    }
    const WM_SIZE: u32 = 0x5;
    let l = (cw as u32 & 0xffff) | ((ch as u32 & 0xffff) << 16);
    super::wnd::send_message(ctx, hwnd, WM_SIZE, 0, l);
}

/// Run `f` with `bytes` copied to scratch guest stack memory (16-aligned, below the current
/// stack pointer, which is moved past it while `f` runs so guest code `f` calls keeps off it).
pub(crate) fn with_guest_bytes<R>(
    ctx: &mut Context,
    bytes: &[u8],
    f: impl FnOnce(&mut Context, u32) -> R,
) -> R {
    let saved = ctx.cpu.regs.esp;
    let len = u32::try_from(bytes.len()).unwrap_or(0x1000).min(0x1000);
    let at = saved.wrapping_sub(len.wrapping_add(0x40)) & !0xf;
    ctx.cpu.regs.esp = at;
    crate::guest::write_user(
        &mut ctx.memory,
        at,
        bytes.get(..len as usize).unwrap_or(&[]),
    );
    let r = f(ctx, at);
    ctx.cpu.regs.esp = saved;
    r
}

/// CreateWindowEx of a builtin class `class` (a W name) as a child part of a control: the
/// new window, 0 when it wasn't made.
#[allow(clippy::too_many_arguments)]
pub(crate) fn create_part(
    ctx: &mut Context,
    ex_style: u32,
    class: &str,
    style: u32,
    xywh: [i32; 4],
    parent: u32,
    id: u32,
    param: u32,
    wide: bool,
) -> u32 {
    let mut name: Vec<u8> = class.encode_utf16().flat_map(|c| c.to_le_bytes()).collect();
    name.extend_from_slice(&[0, 0]);
    let hinstance = super::wnd::with_window(HWND::from_raw(parent), |w| w.hinstance).unwrap_or(0);
    let h = with_guest_bytes(ctx, &name, |ctx, at| {
        super::wnd::create_window_ex(
            ctx, ex_style, at, 0, style, xywh, parent, id, hinstance, param, true,
        )
    });
    let h = h.map_or(0, |h| h.to_raw());
    // (The part's kind follows the control's: Wine creates it with CreateWindowExA/W.)
    if h != 0 && !wide {
        super::wnd::with_window(HWND::from_raw(h), |w| w.unicode = false);
    }
    h
}

/// DefWindowProc of the message's kind.
pub(crate) fn def(ctx: &mut Context, hwnd: u32, msg: u32, w: u32, l: u32, wide: bool) -> u32 {
    if wide {
        super::DefWindowProcW(ctx, HWND::from_raw(hwnd), msg.try_into(), w, l)
    } else {
        super::DefWindowProcA(ctx, HWND::from_raw(hwnd), msg.try_into(), w, l)
    }
}

/// The window's (style, parent, id).
pub(crate) fn window_info(hwnd: u32) -> (u32, u32, u32) {
    super::wnd::with_window(HWND::from_raw(hwnd), |w| (w.style, w.parent, w.id))
        .unwrap_or((0, 0, 0))
}

/// WM_COMMAND(MAKEWPARAM(id, code), hwnd) to the control's parent.
pub(crate) fn notify(ctx: &mut Context, hwnd: u32, code: u32) {
    let (_, parent, id) = window_info(hwnd);
    if parent != 0 {
        const WM_COMMAND: u32 = 0x111;
        super::wnd::send_message(ctx, parent, WM_COMMAND, (id & 0xffff) | (code << 16), hwnd);
    }
}

/// Send `msg` to `to` with `words` (a struct of u32s) on the guest stack as lParam; the struct
/// as the receiver left it.
pub(crate) fn send_struct<const N: usize>(
    ctx: &mut Context,
    to: u32,
    msg: u32,
    w: u32,
    words: [u32; N],
) -> (u32, [u32; N]) {
    let saved = ctx.cpu.regs.esp;
    let at = saved.wrapping_sub((N as u32).wrapping_mul(4).wrapping_add(0x40)) & !0xf;
    ctx.cpu.regs.esp = at;
    for (i, v) in words.iter().enumerate() {
        ctx.memory
            .write::<u32>(at.wrapping_add((i as u32).wrapping_mul(4)), *v);
    }
    let r = super::wnd::send_message(ctx, to, msg, w, at);
    let mut out = [0u32; N];
    for (i, v) in out.iter_mut().enumerate() {
        *v = ctx
            .memory
            .read::<u32>(at.wrapping_add((i as u32).wrapping_mul(4)));
    }
    ctx.cpu.regs.esp = saved;
    (r, out)
}

/// A guest string (ANSI when !wide), None when unreadable.
pub(crate) fn read_text(ctx: &Context, addr: u32, wide: bool) -> Option<Vec<u16>> {
    if addr == 0 {
        return None;
    }
    super::guest_text(ctx, addr, !wide)
}

/// `text` as the message's kind: UTF-16 units, or cp1252 bytes.
pub(crate) fn encode(text: &[u16], wide: bool) -> Vec<u8> {
    if wide {
        text.iter().flat_map(|c| c.to_le_bytes()).collect()
    } else {
        text.iter()
            .map(|&c| crate::kernel32::unicode_to_cp1252(c).unwrap_or(b'?'))
            .collect()
    }
}

/// Write `text` and its NUL to guest `addr`; false when not writable.
pub(crate) fn write_text(ctx: &mut Context, addr: u32, text: &[u16], wide: bool) -> bool {
    let mut b = encode(text, wide);
    b.extend_from_slice(if wide { &[0, 0] } else { &[0] });
    crate::guest::write_user(&mut ctx.memory, addr, &b)
}

/// The text height of the window's font (`font`, or the DC's default): TEXTMETRIC tmHeight.
pub(crate) fn font_height(ctx: &mut Context, hwnd: u32, font: u32) -> i32 {
    let dc = super::GetDC(ctx, HWND::from_raw(hwnd));
    let old = (font != 0)
        .then(|| crate::gdi32::SelectObject(ctx, dc, crate::gdi32::HGDIOBJ::from_raw(font)));
    let h = crate::gdi32::dc_text_metrics(dc).map_or(16, |tm| tm.height);
    if let Some(old) = old {
        crate::gdi32::SelectObject(ctx, dc, old);
    }
    super::ReleaseDC(ctx, HWND::from_raw(hwnd), dc);
    h
}

/// The client size (width, height).
pub(crate) fn client(hwnd: u32) -> (i32, i32) {
    super::wnd::client_size(hwnd).unwrap_or((0, 0))
}

/// The ListBox procedure called directly by the guest at its reserved address (a program
/// calling the GCL_WNDPROC it read instead of going through CallWindowProc): stdcall, four
/// arguments. reserved.rs registers it.
pub fn listbox_proc_stdcall(ctx: &mut Context) -> Cont {
    guest_entry(ctx, LISTBOX_PROC)
}

/// The Edit procedure called directly by the guest (as listbox_proc_stdcall).
pub fn edit_proc_stdcall(ctx: &mut Context) -> Cont {
    guest_entry(ctx, EDIT_PROC)
}

/// The ComboBox procedure called directly by the guest (as listbox_proc_stdcall).
pub fn combo_proc_stdcall(ctx: &mut Context) -> Cont {
    guest_entry(ctx, COMBO_PROC)
}

/// The Static procedure called directly by the guest (as listbox_proc_stdcall).
pub fn static_proc_stdcall(ctx: &mut Context) -> Cont {
    guest_entry(ctx, STATIC_PROC)
}

/// The Button procedure called directly by the guest (as listbox_proc_stdcall).
pub fn button_proc_stdcall(ctx: &mut Context) -> Cont {
    guest_entry(ctx, BUTTON_PROC)
}

fn guest_entry(ctx: &mut Context, proc: u32) -> Cont {
    let esp = ctx.cpu.regs.esp;
    let [ret, hwnd, msg, w, l] =
        [0u32, 4, 8, 12, 16].map(|o| ctx.memory.read::<u32>(esp.wrapping_add(o)));
    let r = dispatch(ctx, proc, hwnd, msg, w, l, None).unwrap_or(0);
    ctx.cpu.regs.eax = r;
    ctx.cpu.regs.esp = esp.wrapping_add(20);
    ctx.indirect32(ret)
}

fn rect_bytes(r: [i32; 4]) -> Vec<u8> {
    r.iter().flat_map(|v| v.to_le_bytes()).collect()
}

fn read_rect(ctx: &Context, at: u32) -> [i32; 4] {
    [0u32, 4, 8, 12].map(|o| ctx.memory.read::<u32>(at.wrapping_add(o)) as i32)
}

/// GetWindowRect: the window's rect in screen coordinates.
pub(crate) fn window_rect(ctx: &mut Context, hwnd: u32) -> [i32; 4] {
    with_guest_bytes(ctx, &[0; 16], |ctx, at| {
        super::GetWindowRect(ctx, HWND::from_raw(hwnd), crate::Ptr::new(at));
        read_rect(ctx, at)
    })
}

/// MapWindowPoints of a rect (its two corners) from `from` to `to` (0: the screen).
pub(crate) fn map_rect(ctx: &mut Context, from: u32, to: u32, r: [i32; 4]) -> [i32; 4] {
    with_guest_bytes(ctx, &rect_bytes(r), |ctx, at| {
        super::MapWindowPoints(
            ctx,
            HWND::from_raw(from),
            HWND::from_raw(to),
            crate::Ptr::new(at),
            2,
        );
        read_rect(ctx, at)
    })
}

/// FillRect of `r` with `brush`.
pub(crate) fn fill(ctx: &mut Context, dc: crate::gdi32::HDC, r: [i32; 4], brush: u32) {
    with_guest_bytes(ctx, &rect_bytes(r), |ctx, at| {
        super::FillRect(ctx, dc, crate::Ptr::new(at), brush);
    });
}

/// ExtTextOutW of `text` at (x, y), opaque and clipped to `r`.
pub(crate) fn text_out(
    ctx: &mut Context,
    dc: crate::gdi32::HDC,
    x: i32,
    y: i32,
    r: [i32; 4],
    text: &[u16],
) {
    // (A text field shows a line: what fits the scratch space.)
    let text = text.get(..text.len().min(0x7e0)).unwrap_or(&[]);
    let mut b = rect_bytes(r);
    b.extend(text.iter().flat_map(|c| c.to_le_bytes()));
    const ETO_OPAQUE: u32 = 2;
    const ETO_CLIPPED: u32 = 4;
    with_guest_bytes(ctx, &b, |ctx, at| {
        crate::gdi32::ExtTextOutW(
            ctx,
            dc,
            x,
            y,
            ETO_OPAQUE | ETO_CLIPPED,
            at,
            at.wrapping_add(16),
            text.len() as u32,
            0,
        );
    });
}

/// SendMessage as the given kind (SendMessageW when `wide`, else SendMessageA): a control
/// passing a message on to its parts with the caller's strings.
pub(crate) fn send_as(ctx: &mut Context, hwnd: u32, msg: u32, w: u32, l: u32, wide: bool) -> u32 {
    super::wnd::send_kind(wide, || super::wnd::send_message(ctx, hwnd, msg, w, l))
}

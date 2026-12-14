//! user32's builtin control classes that are modelled (ListBox, Edit): their window procedures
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

/// The window procedure of the modelled builtin class `name` (lower case), if any.
pub(crate) fn class_proc(name: &str) -> Option<u32> {
    match name {
        "listbox" => Some(LISTBOX_PROC),
        "edit" => Some(EDIT_PROC),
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
    if wndproc != LISTBOX_PROC && wndproc != EDIT_PROC {
        return None;
    }
    let wide = kind.unwrap_or_else(|| {
        super::wnd::with_window(HWND::from_raw(hwnd), |w| w.unicode).unwrap_or(false)
    });
    Some(super::message::in_window_proc(|| {
        if wndproc == LISTBOX_PROC {
            super::listbox::proc(ctx, hwnd, msg, w, l, wide)
        } else {
            super::edit::proc(ctx, hwnd, msg, w, l, wide)
        }
    }))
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
    let at = (saved.wrapping_sub(4 * N as u32 + 0x40)) & !0xf;
    ctx.cpu.regs.esp = at;
    for (i, v) in words.iter().enumerate() {
        ctx.memory.write::<u32>(at + 4 * i as u32, *v);
    }
    let r = super::wnd::send_message(ctx, to, msg, w, at);
    let mut out = [0u32; N];
    for (i, v) in out.iter_mut().enumerate() {
        *v = ctx.memory.read::<u32>(at + 4 * i as u32);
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

fn guest_entry(ctx: &mut Context, proc: u32) -> Cont {
    let esp = ctx.cpu.regs.esp;
    let [ret, hwnd, msg, w, l] =
        [0u32, 4, 8, 12, 16].map(|o| ctx.memory.read::<u32>(esp.wrapping_add(o)));
    let r = dispatch(ctx, proc, hwnd, msg, w, l, None).unwrap_or(0);
    ctx.cpu.regs.eax = r;
    ctx.cpu.regs.esp = esp.wrapping_add(20);
    ctx.indirect32(ret)
}

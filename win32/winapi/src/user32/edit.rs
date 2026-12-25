// SPDX-License-Identifier: LGPL-2.1-or-later
//! The Edit control (user32's builtin "Edit" class): text, selection, limit, ES_PASSWORD,
//! ES_NUMBER, ES_UPPERCASE/ES_LOWERCASE, ES_READONLY, the format rectangle and margins,
//! EN_* notifications, WM_CHAR/WM_KEYDOWN editing and painting through GDI. Multi-line
//! controls keep lines split at CR LF only (no word wrap).
//!
//! Ported from Wine's dlls/user32/edit.c (the creation style fix-ups, the format rectangle's
//! border and margin rules, EM_SETLIMITTEXT, WM_SETTEXT's notifications), and kept here so it
//! can be replaced as a unit. Copyright the Wine project authors; LGPL-2.1-or-later.
// provenance-file: wine-port dlls/user32/edit.c EDIT_WM_NCCreate EDIT_SetRectNP EDIT_AdjustFormatRect EDIT_EM_SetLimitText EDIT_EM_ReplaceSel EDIT_WM_SetText EDIT_WM_Char EditWndProc_common (LGPL-2.1-or-later)

use super::controls::{self, client, notify};
use crate::user32::HWND;
use runtime::Context;
use std::collections::HashMap;

const ES_CENTER: u32 = 0x1;
const ES_RIGHT: u32 = 0x2;
const ES_MULTILINE: u32 = 0x4;
const ES_UPPERCASE: u32 = 0x8;
const ES_LOWERCASE: u32 = 0x10;
const ES_PASSWORD: u32 = 0x20;
const ES_AUTOVSCROLL: u32 = 0x40;
const ES_AUTOHSCROLL: u32 = 0x80;
const ES_READONLY: u32 = 0x800;
const ES_WANTRETURN: u32 = 0x1000;
const ES_NUMBER: u32 = 0x2000;
const WS_BORDER: u32 = 0x0080_0000;
const WS_HSCROLL: u32 = 0x0010_0000;
const WS_VSCROLL: u32 = 0x0020_0000;
const WS_EX_CLIENTEDGE: u32 = 0x200;

const EN_SETFOCUS: u32 = 0x100;
const EN_KILLFOCUS: u32 = 0x200;
const EN_CHANGE: u32 = 0x300;
const EN_UPDATE: u32 = 0x400;
const EN_MAXTEXT: u32 = 0x501;

/// Wine: BUFLIMIT_INITIAL.
const LIMIT_INITIAL: u32 = 30000;

#[derive(Default)]
struct Edit {
    style: u32,
    text: Vec<u16>,
    /// The selection's anchor and its caret end (not ordered).
    sel_start: usize,
    sel_end: usize,
    limit: u32,
    password: u16,
    modified: bool,
    font: u32,
    line_height: i32,
    char_width: i32,
    left_margin: i32,
    right_margin: i32,
    format: [i32; 4],
    undo: Option<(Vec<u16>, usize, usize)>,
    /// WM_GETDLGCODE was asked with a message: the control is in a dialog's keyboard
    /// handling (Wine: EF_DIALOGMODE).
    dialog_mode: bool,
    first_line: i32,
    in_focus: bool,
    wordbreak: u32,
}

static EDITS: std::sync::Mutex<Option<HashMap<u32, Edit>>> = std::sync::Mutex::new(None);

fn with<R>(hwnd: u32, f: impl FnOnce(&mut Edit) -> R) -> Option<R> {
    let mut guard = EDITS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    guard.as_mut().and_then(|m| m.get_mut(&hwnd).map(f))
}

fn ex_style(hwnd: u32) -> u32 {
    super::wnd::with_window(HWND::from_raw(hwnd), |w| w.ex_style).unwrap_or(0)
}

impl Edit {
    fn multi(&self) -> bool {
        self.style & ES_MULTILINE != 0
    }
    fn len(&self) -> usize {
        self.text.len()
    }
    fn sel(&self) -> (usize, usize) {
        (
            self.sel_start.min(self.sel_end),
            self.sel_start.max(self.sel_end),
        )
    }
    /// Line start offsets (CR LF splits a multi-line control's text).
    fn line_starts(&self) -> Vec<usize> {
        let mut v = vec![0];
        if self.multi() {
            let mut i = 0usize;
            while i.saturating_add(1) < self.text.len() {
                if self.text.get(i..i.saturating_add(2)) == Some(&[13, 10][..]) {
                    v.push(i.saturating_add(2));
                    i = i.saturating_add(2);
                } else {
                    i = i.saturating_add(1);
                }
            }
        }
        v
    }
    fn line_of(&self, ch: usize) -> usize {
        let starts = self.line_starts();
        starts.iter().rposition(|&s| s <= ch).unwrap_or(0)
    }
    fn line_len(&self, line: usize) -> usize {
        let starts = self.line_starts();
        let s = starts.get(line).copied().unwrap_or(0);
        let e = starts
            .get(line.saturating_add(1))
            .map_or(self.len(), |n| n.saturating_sub(2));
        e.saturating_sub(s)
    }

    /// The format rectangle from the client rectangle (`rc`: EM_SETRECT's). Wine:
    /// EDIT_SetRectNP and EDIT_AdjustFormatRect.
    fn set_rect(&mut self, hwnd: u32, rc: Option<[i32; 4]>) {
        let (cw, ch) = client(hwnd);
        let mut too_large = false;
        let mut f = match rc {
            Some(r) if r[2] > r[0] && r[3] > r[1] => {
                too_large = r[3].wrapping_sub(r[1]) > ch;
                r
            }
            _ => [0, 0, cw, ch],
        };
        if ex_style(hwnd) & WS_EX_CLIENTEDGE != 0 && !too_large {
            f[0] = f[0].wrapping_add(1);
            f[2] = f[2].wrapping_sub(1);
            if f[3].wrapping_sub(f[1]) >= self.line_height.wrapping_add(2) {
                f[1] = f[1].wrapping_add(1);
                f[3] = f[3].wrapping_sub(1);
            }
        } else if self.style & WS_BORDER != 0 {
            // SM_CXBORDER/SM_CYBORDER + 1
            let (bw, bh) = (2i32, 2i32);
            f[0] = f[0].wrapping_add(bw);
            f[2] = f[2].wrapping_sub(bw);
            if f[3].wrapping_sub(f[1]) >= self.line_height.wrapping_add(bh.wrapping_mul(2)) {
                f[1] = f[1].wrapping_add(bh);
                f[3] = f[3].wrapping_sub(bh);
            }
        }
        f[0] = f[0].wrapping_add(self.left_margin);
        f[2] = f[2].wrapping_sub(self.right_margin);
        f[2] = f[2].max(f[0].wrapping_add(self.char_width));
        if self.multi() {
            let lines = f[3]
                .wrapping_sub(f[1])
                .checked_div(self.line_height.max(1))
                .unwrap_or(1)
                .max(1);
            f[3] = f[1].wrapping_add(lines.wrapping_mul(self.line_height));
        } else {
            f[3] = f[1].wrapping_add(self.line_height).min(ch);
        }
        self.format = f;
    }
}

fn create(ctx: &mut Context, hwnd: u32, cs: u32, wide: bool) {
    let (style, _, _) = controls::window_info(hwnd);
    let mut style = style;
    // Wine: EDIT_WM_NCCreate's style fix-ups.
    if style & ES_MULTILINE != 0 {
        if style & WS_VSCROLL != 0 {
            style |= ES_AUTOVSCROLL;
        }
        if style & WS_HSCROLL != 0 {
            style |= ES_AUTOHSCROLL;
        }
        style &= !ES_PASSWORD;
    } else {
        if style & ES_RIGHT != 0 && style & ES_CENTER != 0 {
            style &= !ES_CENTER;
        }
        style &= !(WS_HSCROLL | WS_VSCROLL);
    }
    if style & ES_UPPERCASE != 0 {
        style &= !ES_LOWERCASE;
    }
    let mut e = Edit {
        style,
        limit: LIMIT_INITIAL,
        password: if style & ES_PASSWORD != 0 {
            u16::from(b'*')
        } else {
            0
        },
        ..Default::default()
    };
    set_font_metrics(ctx, hwnd, &mut e, 0);
    // The creation text: the title DefWindowProc's WM_NCCREATE stored, decoded as the
    // CreateWindowEx call's kind.
    let _ = (cs, wide);
    e.text = super::state()
        .windows
        .borrow()
        .texts
        .get(&hwnd)
        .cloned()
        .unwrap_or_default();
    // (The format rectangle stays empty until WM_CREATE: Wine's test_edit_control_5.)
    EDITS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get_or_insert_with(HashMap::new)
        .insert(hwnd, e);
}

fn set_font_metrics(ctx: &mut Context, hwnd: u32, e: &mut Edit, font: u32) {
    e.font = font;
    e.line_height = controls::font_height(ctx, hwnd, font).max(1);
    e.char_width = 8;
    let dc = super::GetDC(ctx, HWND::from_raw(hwnd));
    if font != 0 {
        crate::gdi32::SelectObject(ctx, dc, crate::gdi32::HGDIOBJ::from_raw(font));
    }
    if let Some(tm) = crate::gdi32::dc_text_metrics(dc) {
        e.char_width = tm.ave_char_width.max(1);
    }
    super::ReleaseDC(ctx, HWND::from_raw(hwnd), dc);
}

trait ReadU32 {
    fn memory_read(&self, at: u32) -> u32;
}
impl ReadU32 for Context {
    fn memory_read(&self, at: u32) -> u32 {
        crate::guest::bytes(&self.memory, at, 4)
            .and_then(|b| <[u8; 4]>::try_from(b).ok())
            .map_or(0, u32::from_le_bytes)
    }
}

/// Replace the selection with `s`; the caret goes after it. `honor_limit`: cut to the limit
/// (EN_MAXTEXT when it cuts). Some(changed). Wine: EDIT_EM_ReplaceSel.
fn replace_sel(
    ctx: &mut Context,
    hwnd: u32,
    s: &[u16],
    can_undo: bool,
    notify_change: bool,
    honor_limit: bool,
) -> bool {
    let Some((changed, maxed)) = with(hwnd, |e| {
        let (a, b) = e.sel();
        let (a, b) = (a.min(e.len()), b.min(e.len()));
        let mut maxed = false;
        let mut s: Vec<u16> = s.to_vec();
        if e.style & ES_UPPERCASE != 0 {
            s = s.iter().map(|&c| upper(c)).collect();
        } else if e.style & ES_LOWERCASE != 0 {
            s = s.iter().map(|&c| lower(c)).collect();
        }
        if honor_limit && !e.multi() && e.style & ES_AUTOHSCROLL == 0 {
            // A single-line control without ES_AUTOHSCROLL takes only what fits its format
            // rectangle (Wine: EDIT_EM_ReplaceSel's text-width check; here by the font's
            // average character width).
            let fit = e.format[2]
                .wrapping_sub(e.format[0])
                .checked_div(e.char_width.max(1))
                .unwrap_or(0)
                .max(0) as usize;
            let room = fit.saturating_sub(e.len().saturating_sub(b.saturating_sub(a)));
            if s.len() > room {
                s.truncate(room);
                maxed = true;
            }
        }
        if honor_limit && e.multi() && e.style & ES_AUTOVSCROLL == 0 {
            // A multi-line control without ES_AUTOVSCROLL refuses an insertion that leaves
            // more lines than it shows (Wine: EDIT_EM_ReplaceSel; lines split at CR LF only).
            let visible = e.format[3]
                .wrapping_sub(e.format[1])
                .checked_div(e.line_height.max(1))
                .unwrap_or(1)
                .max(1) as usize;
            let mut t: Vec<u16> = e.text.get(..a).unwrap_or(&[]).to_vec();
            t.extend_from_slice(&s);
            t.extend_from_slice(e.text.get(b..).unwrap_or(&[]));
            let lines = 1usize.saturating_add(t.windows(2).filter(|w| w == &[13, 10]).count());
            if lines > visible {
                s.clear();
                maxed = true;
            }
        }
        if honor_limit {
            let room =
                (e.limit as usize).saturating_sub(e.len().saturating_sub(b.saturating_sub(a)));
            if s.len() > room {
                s.truncate(room);
                maxed = true;
            }
        }
        if s.is_empty() && a == b {
            return (false, maxed);
        }
        if can_undo {
            e.undo = Some((e.text.clone(), e.sel_start, e.sel_end));
        }
        e.text.splice(a..b, s.iter().copied());
        e.sel_start = a.saturating_add(s.len());
        e.sel_end = e.sel_start;
        e.modified = true;
        (true, maxed)
    }) else {
        return false;
    };
    if maxed {
        notify(ctx, hwnd, EN_MAXTEXT);
    }
    if changed {
        if notify_change {
            notify(ctx, hwnd, EN_UPDATE);
            notify(ctx, hwnd, EN_CHANGE);
        }
        invalidate(ctx, hwnd);
    }
    changed
}

fn upper(c: u16) -> u16 {
    char::from_u32(u32::from(c))
        .and_then(|ch| ch.to_uppercase().next())
        .and_then(|u| u16::try_from(u32::from(u)).ok())
        .unwrap_or(c)
}
fn lower(c: u16) -> u16 {
    char::from_u32(u32::from(c))
        .and_then(|ch| ch.to_lowercase().next())
        .and_then(|u| u16::try_from(u32::from(u)).ok())
        .unwrap_or(c)
}

fn invalidate(ctx: &mut Context, hwnd: u32) {
    super::InvalidateRect(ctx, HWND::from_raw(hwnd), crate::Ptr::new(0), true);
}

fn set_sel(hwnd: u32, start: u32, end: u32) {
    with(hwnd, |e| {
        let len = e.len();
        let (s, en) = if start == u32::MAX {
            (e.sel_end, e.sel_end)
        } else {
            ((start as usize).min(len), (end as usize).min(len))
        };
        e.sel_start = s;
        e.sel_end = en;
    });
}

fn char_msg(ctx: &mut Context, hwnd: u32, c: u16) {
    let Some((style, multi)) = with(hwnd, |e| (e.style, e.multi())) else {
        return;
    };
    let ctrl = super::GetKeyState(ctx, 0x11) as u16 & 0x8000 != 0;
    match c {
        8 => {
            // Backspace: the selection, else the character before the caret.
            if style & ES_READONLY != 0 {
                return;
            }
            with(hwnd, |e| {
                let (a, b) = e.sel();
                if a == b && a > 0 {
                    let back = if e.multi()
                        && a >= 2
                        && e.text.get(a.saturating_sub(2)..a) == Some(&[13, 10][..])
                    {
                        2
                    } else {
                        1
                    };
                    e.sel_start = a.saturating_sub(back);
                    e.sel_end = a;
                }
            });
            replace_sel(ctx, hwnd, &[], true, true, false);
        }
        // A multi-line control without ES_WANTRETURN leaves Return to its dialog (Wine:
        // EDIT_WM_Char's '\r').
        13 if multi
            && style & ES_WANTRETURN == 0
            && with(hwnd, |e| e.dialog_mode).unwrap_or(false) => {}
        13 | 10 if multi => {
            if style & ES_READONLY == 0 {
                replace_sel(ctx, hwnd, &[13, 10], true, true, true);
            }
        }
        1 if ctrl => set_sel(hwnd, 0, u32::MAX - 1), // Ctrl-A
        3 if ctrl => {
            super::wnd::send_message(ctx, hwnd, 0x301, 0, 0); // WM_COPY
        }
        22 if ctrl => {
            super::wnd::send_message(ctx, hwnd, 0x302, 0, 0); // WM_PASTE
        }
        24 if ctrl => {
            super::wnd::send_message(ctx, hwnd, 0x300, 0, 0); // WM_CUT
        }
        26 if ctrl => {
            super::wnd::send_message(ctx, hwnd, 0xc7, 0, 0); // EM_UNDO
        }
        c if c >= 0x20 && c != 0x7f => {
            if style & ES_READONLY != 0 {
                return;
            }
            if style & ES_NUMBER != 0 && !(u16::from(b'0')..=u16::from(b'9')).contains(&c) {
                // Wine: EDIT_WM_Char's ES_NUMBER refusal (a beep).
                return;
            }
            replace_sel(ctx, hwnd, &[c], true, true, true);
        }
        _ => {}
    }
}

/// Return, Escape and Tab in a dialog (Wine: EDIT_WM_KeyDown): Return without ES_WANTRETURN
/// goes to the dialog's default button, Escape closes the dialog and Tab moves the focus, for
/// a multi-line control (a single-line one's dialog handles them before it). True when
/// handled here.
fn dialog_key(ctx: &mut Context, hwnd: u32, vk: u32, shift: bool) -> bool {
    let Some((style, dialog)) = with(hwnd, |e| (e.style, e.dialog_mode)) else {
        return false;
    };
    let multi = style & ES_MULTILINE != 0;
    let (_, parent, _) = controls::window_info(hwnd);
    const DM_GETDEFID: u32 = 0x400;
    const WM_NEXTDLGCTL: u32 = 0x28;
    const WM_CLOSE: u32 = 0x10;
    match vk {
        0x0d => {
            if multi && style & ES_WANTRETURN != 0 {
                return false;
            }
            let control = super::GetKeyState(ctx, 0x11) as u16 & 0x8000 != 0;
            if dialog && !control && parent != 0 {
                const DC_HASDEFID: u32 = 0x534b;
                let dw = super::wnd::send_message(ctx, parent, DM_GETDEFID, 0, 0);
                if dw >> 16 == DC_HASDEFID {
                    let def = super::GetDlgItem(ctx, HWND::from_raw(parent), (dw & 0xffff) as i32);
                    if !def.is_null() {
                        super::wnd::send_message(ctx, parent, WM_NEXTDLGCTL, def.to_raw(), 1);
                        super::PostMessageW(ctx, def, 0x100, 0x0d, 0);
                    }
                }
            }
            true
        }
        0x1b if multi && dialog && parent != 0 => {
            super::PostMessageW(ctx, HWND::from_raw(parent), WM_CLOSE, 0, 0);
            true
        }
        0x09 if multi && dialog && parent != 0 => {
            super::wnd::send_message(ctx, parent, WM_NEXTDLGCTL, shift as u32, 0);
            true
        }
        _ => false,
    }
}

fn key_down(ctx: &mut Context, hwnd: u32, vk: u32) {
    // A combo's edit passes F4, the arrows and the page keys to its combo (Wine:
    // EDIT_WM_KeyDown's EDIT_CheckCombo).
    if with(hwnd, |e| {
        e.style & super::combo::ES_COMBO != 0 && !e.multi()
    })
    .unwrap_or(false)
        && matches!(vk, 0x73 | 0x26 | 0x28 | 0x21 | 0x22)
        && super::combo::edit_key(ctx, hwnd, 0x100, vk)
    {
        return;
    }
    let shift = super::GetKeyState(ctx, 0x10) as u16 & 0x8000 != 0;
    if matches!(vk, 0x0d | 0x1b | 0x09) && dialog_key(ctx, hwnd, vk, shift) {
        return;
    }
    let readonly = with(hwnd, |e| e.style & ES_READONLY != 0).unwrap_or(true);
    if vk == 0x2e {
        // VK_DELETE: the selection, else the character after the caret.
        if readonly {
            return;
        }
        with(hwnd, |e| {
            let (a, b) = e.sel();
            if a == b && a < e.len() {
                let n = if e.multi() && e.text.get(a..a.saturating_add(2)) == Some(&[13, 10][..]) {
                    2
                } else {
                    1
                };
                e.sel_start = a;
                e.sel_end = a.saturating_add(n);
            }
        });
        replace_sel(ctx, hwnd, &[], true, true, false);
        return;
    }
    with(hwnd, |e| {
        let caret = e.sel_end;
        let line = e.line_of(caret);
        let starts = e.line_starts();
        let ls = starts.get(line).copied().unwrap_or(0);
        let new = match vk {
            0x25 => caret.saturating_sub(1),              // VK_LEFT
            0x27 => caret.saturating_add(1).min(e.len()), // VK_RIGHT
            0x24 => ls,                                   // VK_HOME
            0x23 => ls.saturating_add(e.line_len(line)),  // VK_END
            0x26 if line > 0 => {
                // VK_UP: the same column on the line above.
                let col = caret.saturating_sub(ls);
                let up = line.saturating_sub(1);
                starts
                    .get(up)
                    .copied()
                    .unwrap_or(0)
                    .saturating_add(col.min(e.line_len(up)))
            }
            0x28 if line.saturating_add(1) < starts.len() => {
                let col = caret.saturating_sub(ls);
                let dn = line.saturating_add(1);
                starts
                    .get(dn)
                    .copied()
                    .unwrap_or(0)
                    .saturating_add(col.min(e.line_len(dn)))
            }
            _ => return,
        };
        e.sel_end = new;
        if !shift {
            e.sel_start = new;
        }
    });
    invalidate(ctx, hwnd);
}

/// WM_PAINT: the text (masked for a password control), the selection highlighted.
fn paint(ctx: &mut Context, hwnd: u32) {
    let saved = ctx.cpu.regs.esp;
    let ps = (saved.wrapping_sub(0x100)) & !0xf;
    ctx.cpu.regs.esp = ps;
    let h = HWND::from_raw(hwnd);
    let dc = super::BeginPaint(ctx, h, crate::Ptr::new(ps));
    if let Some((lines, font, f, lh, readonly)) = with(hwnd, |e| {
        let starts = e.line_starts();
        let lines: Vec<Vec<u16>> = (0..starts.len())
            .skip(e.first_line.max(0) as usize)
            .map(|l| {
                let s = starts.get(l).copied().unwrap_or(0);
                let t: Vec<u16> = e
                    .text
                    .get(s..s.saturating_add(e.line_len(l)))
                    .unwrap_or(&[])
                    .to_vec();
                if e.password != 0 {
                    vec![e.password; t.len()]
                } else {
                    t
                }
            })
            .collect();
        (
            lines,
            e.font,
            e.format,
            e.line_height,
            e.style & ES_READONLY != 0,
        )
    }) {
        let (_, parent, _) = controls::window_info(hwnd);
        // WM_CTLCOLOREDIT, or WM_CTLCOLORSTATIC for a read-only control.
        let msg = if readonly { 0x138 } else { 0x133 };
        let brush = if parent != 0 {
            super::wnd::send_message(ctx, parent, msg, dc.to_raw(), hwnd)
        } else {
            0
        };
        let brush = if brush != 0 {
            brush
        } else {
            super::GetSysColorBrush(ctx, 5)
        };
        let (cw, ch) = client(hwnd);
        let at = ctx.cpu.regs.esp.wrapping_sub(0x20) & !0xf;
        for (k, v) in [0, 0, cw, ch].iter().enumerate() {
            crate::guest::write_bytes(
                &mut ctx.memory,
                at.wrapping_add(4u32.wrapping_mul(k as u32)),
                &v.to_le_bytes(),
            );
        }
        super::FillRect(ctx, dc, crate::Ptr::new(at), brush);
        if font != 0 {
            crate::gdi32::SelectObject(ctx, dc, crate::gdi32::HGDIOBJ::from_raw(font));
        }
        const TRANSPARENT: i32 = 1;
        crate::gdi32::SetBkMode(ctx, dc, TRANSPARENT);
        let mut y = f[1];
        for t in lines {
            if y >= ch {
                break;
            }
            // (A line's text capped, so the scratch space below the stack pointer stays
            // small; a longer line runs past the control anyway.)
            let t = t.get(..t.len().min(0x400)).unwrap_or(&[]);
            let s: Vec<u8> = t.iter().flat_map(|c| c.to_le_bytes()).collect();
            let sp = ctx
                .cpu
                .regs
                .esp
                .wrapping_sub((s.len() as u32).wrapping_add(0x40))
                & !0xf;
            crate::guest::write_bytes(&mut ctx.memory, sp, &s);
            crate::gdi32::TextOutW(ctx, dc, f[0], y, sp, t.len() as i32);
            y = y.wrapping_add(lh);
        }
    }
    super::EndPaint(ctx, h, crate::Ptr::new(ps));
    ctx.cpu.regs.esp = saved;
}

pub(crate) fn proc(ctx: &mut Context, hwnd: u32, msg: u32, w: u32, l: u32, wide: bool) -> u32 {
    const WM_NCCREATE: u32 = 0x81;
    const WM_NCDESTROY: u32 = 0x82;
    if msg == WM_NCCREATE {
        let r = controls::def(ctx, hwnd, msg, w, l, wide);
        create(ctx, hwnd, l, wide);
        return r;
    }
    if msg != WM_NCDESTROY && with(hwnd, |_| ()).is_none() {
        create(ctx, hwnd, 0, wide);
        with(hwnd, |e| e.set_rect(hwnd, None));
    }
    match msg {
        WM_NCDESTROY => {
            if let Some(m) = EDITS
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .as_mut()
            {
                m.remove(&hwnd);
            }
            controls::def(ctx, hwnd, msg, w, l, wide)
        }
        0x1 => {
            // WM_CREATE: the format rectangle from the client area.
            with(hwnd, |e| e.set_rect(hwnd, None));
            0
        }
        0xc => {
            // WM_SETTEXT (Wine: EDIT_WM_SetText: no limit, the caret at 0, EN_UPDATE and
            // EN_CHANGE for a single-line control only)
            let text = controls::read_text(ctx, l, wide).unwrap_or_default();
            // (Nor for a combo's edit: Wine's es->hwndListBox.)
            let multi = with(hwnd, |e| {
                e.sel_start = 0;
                e.sel_end = e.len();
                e.multi() || e.style & super::combo::ES_COMBO != 0
            })
            .unwrap_or(false);
            replace_sel(ctx, hwnd, &text, false, false, false);
            with(hwnd, |e| {
                e.modified = false;
                e.sel_start = 0;
                e.sel_end = 0;
                e.undo = None;
            });
            if !multi {
                notify(ctx, hwnd, EN_UPDATE);
                notify(ctx, hwnd, EN_CHANGE);
            }
            // (The window's own title follows, for GetWindowText of another process.)
            controls::def(ctx, hwnd, msg, w, l, wide);
            1
        }
        0xd => {
            // WM_GETTEXT
            let Some(text) = with(hwnd, |e| e.text.clone()) else {
                return 0;
            };
            if w == 0 {
                return 0;
            }
            let unit = if wide { 2 } else { 1 };
            let mut b = controls::encode(&text, wide);
            let max = (w as usize).saturating_sub(1).saturating_mul(unit);
            b.truncate(max);
            let n = b.len().checked_div(unit).unwrap_or(0);
            b.extend_from_slice(if wide { &[0, 0] } else { &[0] });
            if !crate::guest::write_user(&mut ctx.memory, l, &b) {
                return 0;
            }
            n as u32
        }
        0xe => with(hwnd, |e| {
            (controls::encode(&e.text, wide).len() as u32)
                .checked_div(if wide { 2 } else { 1 })
                .unwrap_or(0)
        })
        .unwrap_or(0), // WM_GETTEXTLENGTH
        0xb0 => {
            // EM_GETSEL
            let (a, b) = with(hwnd, |e| e.sel()).unwrap_or((0, 0));
            if w != 0 {
                crate::guest::write_bytes(&mut ctx.memory, w, &(a as u32).to_le_bytes());
            }
            if l != 0 {
                crate::guest::write_bytes(&mut ctx.memory, l, &(b as u32).to_le_bytes());
            }
            (a.min(0xffff) as u32) | ((b.min(0xffff) as u32) << 16)
        }
        0xb1 => {
            // EM_SETSEL
            set_sel(hwnd, w, l);
            invalidate(ctx, hwnd);
            1
        }
        0xb2 => {
            // EM_GETRECT
            let f = with(hwnd, |e| e.format).unwrap_or_default();
            let b: Vec<u8> = f.iter().flat_map(|v| v.to_le_bytes()).collect();
            crate::guest::write_user(&mut ctx.memory, l, &b);
            0
        }
        0xb3 | 0xb4 => {
            // EM_SETRECT, EM_SETRECTNP (lParam NULL: the client rectangle)
            let r =
                (l != 0).then(|| [0, 4, 8, 12].map(|o| ctx.memory_read(l.wrapping_add(o)) as i32));
            with(hwnd, |e| e.set_rect(hwnd, r));
            if msg == 0xb3 {
                invalidate(ctx, hwnd);
            }
            0
        }
        0xb8 => with(hwnd, |e| e.modified as u32).unwrap_or(0), // EM_GETMODIFY
        0xb9 => {
            with(hwnd, |e| e.modified = w != 0);
            0
        }
        0xba => with(hwnd, |e| e.line_starts().len() as u32).unwrap_or(1), // EM_GETLINECOUNT
        0xbb => with(hwnd, |e| {
            // EM_LINEINDEX (-1: the caret's line)
            let line = if w as i32 == -1 {
                e.line_of(e.sel_end)
            } else {
                w as usize
            };
            e.line_starts().get(line).map_or(u32::MAX, |&s| s as u32)
        })
        .unwrap_or(u32::MAX),
        0xc1 => with(hwnd, |e| {
            // EM_LINELENGTH (a character index; -1: the unselected characters of the
            // selection's lines)
            if !e.multi() {
                return e.len() as u32;
            }
            if w as i32 == -1 {
                let (a, b) = e.sel();
                let (la, lb) = (e.line_of(a), e.line_of(b));
                let starts = e.line_starts();
                let sa = starts.get(la).copied().unwrap_or(0);
                let eb = starts
                    .get(lb)
                    .copied()
                    .unwrap_or(0)
                    .saturating_add(e.line_len(lb));
                return a.saturating_sub(sa).saturating_add(eb.saturating_sub(b)) as u32;
            }
            if w as usize > e.len() {
                return 0;
            }
            e.line_len(e.line_of(w as usize)) as u32
        })
        .unwrap_or(0),
        0xc2 => {
            // EM_REPLACESEL (wParam: can undo)
            let text = controls::read_text(ctx, l, wide).unwrap_or_default();
            replace_sel(ctx, hwnd, &text, w != 0, true, true);
            0
        }
        0xc4 => {
            // EM_GETLINE: the buffer's first WORD is its size; no NUL is added.
            let Some(line) = with(hwnd, |e| {
                let line = if e.multi() { w as usize } else { 0 };
                let starts = e.line_starts();
                starts.get(line).map(|&s| {
                    e.text
                        .get(s..s.saturating_add(e.line_len(line)))
                        .unwrap_or(&[])
                        .to_vec()
                })
            })
            .flatten() else {
                return 0;
            };
            let max = crate::guest::bytes(&ctx.memory, l, 2).map_or(0, |b| {
                u16::from_le_bytes([
                    b.first().copied().unwrap_or(0),
                    b.get(1).copied().unwrap_or(0),
                ])
            }) as usize;
            let unit = if wide { 2 } else { 1 };
            let mut b = controls::encode(&line, wide);
            b.truncate(max.saturating_mul(unit));
            crate::guest::write_user(&mut ctx.memory, l, &b);
            b.len().checked_div(unit).unwrap_or(0) as u32
        }
        0xc5 => {
            // EM_LIMITTEXT / EM_SETLIMITTEXT (Wine: EDIT_EM_SetLimitText)
            with(hwnd, |e| {
                let lim = if w == 0 { u32::MAX } else { w };
                e.limit = if e.multi() { lim } else { lim.min(0x7fff_fffe) };
            });
            0
        }
        0xd5 => with(hwnd, |e| e.limit).unwrap_or(0), // EM_GETLIMITTEXT
        0xc6 => with(hwnd, |e| e.undo.is_some() as u32).unwrap_or(0), // EM_CANUNDO
        0xc7 | 0x304 => {
            // EM_UNDO, WM_UNDO: swaps the text with the undo buffer.
            let r = with(hwnd, |e| match e.undo.take() {
                Some((t, a, b)) => {
                    e.undo = Some((std::mem::replace(&mut e.text, t), e.sel_start, e.sel_end));
                    e.sel_start = a.min(e.len());
                    e.sel_end = b.min(e.len());
                    e.modified = true;
                    1
                }
                None => 0,
            })
            .unwrap_or(0);
            if r != 0 {
                notify(ctx, hwnd, EN_UPDATE);
                notify(ctx, hwnd, EN_CHANGE);
                invalidate(ctx, hwnd);
            }
            r
        }
        0xcd => {
            with(hwnd, |e| e.undo = None); // EM_EMPTYUNDOBUFFER
            0
        }
        0xc9 => with(hwnd, |e| {
            // EM_LINEFROMCHAR (-1: the caret's line)
            let ch = if w as i32 == -1 {
                e.sel_end
            } else {
                (w as usize).min(e.len())
            };
            e.line_of(ch) as u32
        })
        .unwrap_or(0),
        0xcc => {
            // EM_SETPASSWORDCHAR (multi-line controls have none)
            with(hwnd, |e| {
                if !e.multi() {
                    e.password = w as u16;
                }
            });
            invalidate(ctx, hwnd);
            0
        }
        0xd2 => with(hwnd, |e| e.password as u32).unwrap_or(0), // EM_GETPASSWORDCHAR
        0xce => with(hwnd, |e| if e.multi() { e.first_line as u32 } else { 0 }).unwrap_or(0), // EM_GETFIRSTVISIBLELINE
        0xcf => {
            // EM_SETREADONLY: the window style follows.
            let on = w != 0;
            with(hwnd, |e| {
                if on {
                    e.style |= ES_READONLY;
                } else {
                    e.style &= !ES_READONLY;
                }
            });
            super::wnd::with_window(HWND::from_raw(hwnd), |win| {
                if on {
                    win.style |= ES_READONLY;
                } else {
                    win.style &= !ES_READONLY;
                }
            });
            1
        }
        0xd0 => {
            with(hwnd, |e| e.wordbreak = l); // EM_SETWORDBREAKPROC
            crate::faked::faked!(
                "user32",
                "Edit EM_SETWORDBREAKPROC: kept for EM_GETWORDBREAKPROC but never called (no word wrap or word moves)"
            );
            0
        }
        0xd1 => with(hwnd, |e| e.wordbreak).unwrap_or(0), // EM_GETWORDBREAKPROC
        0xd3 => {
            // EM_SETMARGINS (EC_LEFTMARGIN 1, EC_RIGHTMARGIN 2; EC_USEFONTINFO 0xffff: none
            // for the stock fonts here)
            with(hwnd, |e| {
                let (lo, hi) = ((l & 0xffff) as i32, (l >> 16) as i32);
                if w & 1 != 0 {
                    e.left_margin = if lo == 0xffff { 0 } else { lo };
                }
                if w & 2 != 0 {
                    e.right_margin = if hi == 0xffff { 0 } else { hi };
                }
                e.set_rect(hwnd, None);
            });
            0
        }
        0xd4 => with(hwnd, |e| {
            (e.left_margin as u32 & 0xffff) | ((e.right_margin as u32) << 16)
        })
        .unwrap_or(0), // EM_GETMARGINS
        0xd6 => with(hwnd, |e| {
            // EM_POSFROMCHAR: the character's top left (no proportional widths: the average
            // character width), -1 past the text.
            let i = w as usize;
            if i > e.len() {
                return u32::MAX;
            }
            let line = e.line_of(i);
            let col = i.saturating_sub(e.line_starts().get(line).copied().unwrap_or(0));
            let x = e.format[0].wrapping_add((col as i32).wrapping_mul(e.char_width));
            let y = e.format[1].wrapping_add(
                (line as i32)
                    .wrapping_sub(e.first_line)
                    .wrapping_mul(e.line_height),
            );
            (x as u32 & 0xffff) | ((y as u32 & 0xffff) << 16)
        })
        .unwrap_or(u32::MAX),
        0xd7 => with(hwnd, |e| {
            // EM_CHARFROMPOS
            let (x, y) = ((l & 0xffff) as i16 as i32, (l >> 16) as i16 as i32);
            let starts = e.line_starts();
            let line = y
                .wrapping_sub(e.format[1])
                .checked_div(e.line_height.max(1))
                .unwrap_or(0)
                .wrapping_add(e.first_line)
                .max(0)
                .min((starts.len() as i32).wrapping_sub(1).max(0)) as usize;
            let col = x
                .wrapping_sub(e.format[0])
                .wrapping_add(e.char_width.checked_div(2).unwrap_or(0))
                .checked_div(e.char_width.max(1))
                .unwrap_or(0)
                .max(0) as usize;
            let ch = starts
                .get(line)
                .copied()
                .unwrap_or(0)
                .saturating_add(col.min(e.line_len(line)));
            (ch as u32 & 0xffff) | ((line as u32) << 16)
        })
        .unwrap_or(0),
        0xb7 | 0xb5 | 0xb6 => {
            // EM_SCROLLCARET, EM_SCROLL, EM_LINESCROLL: nothing scrolls here.
            crate::faked::faked!(
                "user32",
                "Edit: EM_SCROLL/EM_LINESCROLL/EM_SCROLLCARET don't scroll the text"
            );
            if msg == 0xb5 { 0 } else { 1 }
        }
        0xbd => 0, // EM_GETHANDLE: no local buffer handle
        0x30 => {
            // WM_SETFONT
            let mut e = EDITS
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .as_mut()
                .and_then(|m| m.remove(&hwnd))
                .unwrap_or_default();
            set_font_metrics(ctx, hwnd, &mut e, w);
            // (Wine: EDIT_WM_SetFont: the margins go back to EC_USEFONTINFO's, none here.)
            e.left_margin = 0;
            e.right_margin = 0;
            e.set_rect(hwnd, None);
            EDITS
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .get_or_insert_with(HashMap::new)
                .insert(hwnd, e);
            if l & 0xffff != 0 {
                invalidate(ctx, hwnd);
            }
            0
        }
        0x31 => with(hwnd, |e| e.font).unwrap_or(0), // WM_GETFONT
        0x05 => {
            // WM_SIZE: the format rectangle follows the client area.
            with(hwnd, |e| e.set_rect(hwnd, None));
            0
        }
        0x0f => {
            paint(ctx, hwnd);
            0
        }
        0x14 => 1, // WM_ERASEBKGND
        0x07 => {
            with(hwnd, |e| e.in_focus = true);
            notify(ctx, hwnd, EN_SETFOCUS);
            0
        }
        0x08 => {
            with(hwnd, |e| e.in_focus = false);
            notify(ctx, hwnd, EN_KILLFOCUS);
            0
        }
        0x104
            if (w == 0x26 || w == 0x28)
                && l & 0x2000_0000 != 0
                && with(hwnd, |e| e.style & super::combo::ES_COMBO != 0).unwrap_or(false)
                && super::combo::edit_key(ctx, hwnd, 0x104, w) =>
        {
            // WM_SYSKEYDOWN: Alt+Up/Down in a combo's edit (Wine: EDIT_WindowProc).
            0
        }
        0x87 => {
            // WM_GETDLGCODE: DLGC_WANTCHARS | DLGC_HASSETSEL | DLGC_WANTARROWS, plus
            // DLGC_WANTALLKEYS for a multi-line control.
            // Asked with a message (lParam): in a dialog's keyboard handling from now on.
            let multi = with(hwnd, |e| {
                if l != 0 {
                    e.dialog_mode = true;
                }
                e.multi()
            })
            .unwrap_or(false);
            0x80 | 0x8 | 0x1 | if multi { 0x4 } else { 0 }
        }
        0x102 => {
            // WM_CHAR (Wine: EditWndProc_common's WM_CHAR result is 1)
            char_msg(ctx, hwnd, w as u16);
            1
        }
        0x100 => {
            key_down(ctx, hwnd, w);
            0
        }
        0x201 => {
            super::SetFocus(ctx, HWND::from_raw(hwnd));
            let ch = proc(ctx, hwnd, 0xd7, 0, l, wide) & 0xffff;
            with(hwnd, |e| {
                e.sel_start = ch as usize;
                e.sel_end = ch as usize;
            });
            0
        }
        0x300 | 0x301 | 0x303 => {
            // WM_CUT, WM_COPY, WM_CLEAR: no clipboard here; WM_CUT and WM_CLEAR delete.
            if msg != 0x301 && !with(hwnd, |e| e.style & ES_READONLY != 0).unwrap_or(true) {
                replace_sel(ctx, hwnd, &[], true, true, false);
            }
            if msg != 0x303 {
                crate::faked::faked!(
                    "user32",
                    "Edit: WM_COPY/WM_CUT don't put the text on the clipboard"
                );
            }
            0
        }
        0x302 => {
            crate::faked::faked!(
                "user32",
                "Edit: WM_PASTE pastes nothing (no clipboard read)"
            );
            0
        }
        _ => controls::def(ctx, hwnd, msg, w, l, wide),
    }
}

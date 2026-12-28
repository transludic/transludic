//! Builtin Static and Button window procedures (Wine: dlls/user32/static.c StaticWndProc_common,
//! dlls/user32/button.c ButtonWndProc_common).
// provenance-file: wine-informed dlls/user32/static.c, dlls/user32/button.c

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

/// Call `DefWindowProcA/W` for messages not handled by `static_proc`/`button_proc`.
fn def(ctx: &mut Context, hwnd: u32, msg: u32, w: u32, l: u32, wide: bool) -> u32 {
    let h = HWND::from_raw(hwnd);
    if wide {
        super::window::def_window_proc_w_inner(ctx, h, msg.try_into(), w, l)
    } else {
        super::window::def_window_proc_a_inner(ctx, h, msg.try_into(), w, l)
    }
}

use runtime::Context;

use super::{HWND, controls};
use crate::{Ptr, RECT};

const WM_CREATE: u32 = 0x0001;
const WM_ENABLE: u32 = 0x000a;
const WM_SETTEXT: u32 = 0x000c;
const WM_PAINT: u32 = 0x000f;
const WM_ERASEBKGND: u32 = 0x0014;
const WM_SYSCOLORCHANGE: u32 = 0x0015;
const WM_DRAWITEM: u32 = 0x002b;
const WM_SETFONT: u32 = 0x0030;
const WM_GETFONT: u32 = 0x0031;
const WM_NCCREATE: u32 = 0x0081;
const WM_NCDESTROY: u32 = 0x0082;
const WM_NCHITTEST: u32 = 0x0084;
const WM_GETDLGCODE: u32 = 0x0087;
const WM_NCLBUTTONDOWN: u32 = 0x00a1;
const WM_NCLBUTTONDBLCLK: u32 = 0x00a3;
const WM_SETFOCUS: u32 = 0x0007;
const WM_KILLFOCUS: u32 = 0x0008;
const WM_KEYDOWN: u32 = 0x0100;
const WM_KEYUP: u32 = 0x0101;
const WM_CTLCOLORBTN: u32 = 0x0135;
const WM_CTLCOLORSTATIC: u32 = 0x0138;
const WM_MOUSEMOVE: u32 = 0x0200;
const WM_LBUTTONDOWN: u32 = 0x0201;
const WM_LBUTTONUP: u32 = 0x0202;
const WM_LBUTTONDBLCLK: u32 = 0x0203;
const WM_CAPTURECHANGED: u32 = 0x0215;
const WM_PRINTCLIENT: u32 = 0x0318;
const MK_LBUTTON: u32 = 0x0001;

/// An owner-drawn button's or static's WM_DRAWITEM to its parent.
fn send_draw_item(ctx: &mut Context, parent: u32, id: u32, dis: [u32; 12]) {
    if ctx.cpu.long_mode() {
        crate::faked::faked!(
            "user32",
            "owner-drawn button or static: a 64-bit program is sent the 32-bit DRAWITEMSTRUCT"
        );
    }
    controls::send_struct(ctx, parent, WM_DRAWITEM, id, dis);
}

const STM_SETICON: u32 = 0x0170;
const STM_GETICON: u32 = 0x0171;
const STM_SETIMAGE: u32 = 0x0172;
const STM_GETIMAGE: u32 = 0x0173;

const BM_GETCHECK: u32 = 0x00f0;
const BM_SETCHECK: u32 = 0x00f1;
const BM_GETSTATE: u32 = 0x00f2;
const BM_SETSTATE: u32 = 0x00f3;
const BM_SETSTYLE: u32 = 0x00f4;
const BM_CLICK: u32 = 0x00f5;
const BM_GETIMAGE: u32 = 0x00f6;
const BM_SETIMAGE: u32 = 0x00f7;

const SS_LEFT: u32 = 0x00;
const SS_CENTER: u32 = 0x01;
const SS_RIGHT: u32 = 0x02;
const SS_ICON: u32 = 0x03;
const SS_BLACKRECT: u32 = 0x04;
const SS_GRAYRECT: u32 = 0x05;
const SS_WHITERECT: u32 = 0x06;
const SS_BLACKFRAME: u32 = 0x07;
const SS_GRAYFRAME: u32 = 0x08;
const SS_WHITEFRAME: u32 = 0x09;
const SS_SIMPLE: u32 = 0x0b;
const SS_LEFTNOWORDWRAP: u32 = 0x0c;
const SS_OWNERDRAW: u32 = 0x0d;
const SS_BITMAP: u32 = 0x0e;
const SS_ENHMETAFILE: u32 = 0x0f;
const SS_ETCHEDHORZ: u32 = 0x10;
const SS_ETCHEDVERT: u32 = 0x11;
const SS_ETCHEDFRAME: u32 = 0x12;
const SS_TYPEMASK: u32 = 0x1f;
const SS_NOPREFIX: u32 = 0x0080;
const SS_NOTIFY: u32 = 0x0100;
const SS_CENTERIMAGE: u32 = 0x0200;
const SS_REALSIZECONTROL: u32 = 0x0040;
const SS_REALSIZEIMAGE: u32 = 0x0800;
const SS_SUNKEN: u32 = 0x1000;

const WS_EX_RIGHT: u32 = 0x0000_1000;
const WS_EX_STATICEDGE: u32 = 0x0002_0000;

const ODT_BUTTON: u32 = 4;
const ODT_STATIC: u32 = 5;
const ODA_DRAWENTIRE: u32 = 1;
const ODA_SELECT: u32 = 2;
const ODA_FOCUS: u32 = 4;
const ODS_SELECTED: u32 = 0x0001;
const ODS_DISABLED: u32 = 0x0004;
const ODS_FOCUS: u32 = 0x0010;

const BS_LEFTTEXT: u32 = 0x0020;
const BS_LEFT: u32 = 0x0100;
const BS_RIGHT: u32 = 0x0200;
const BS_CENTER: u32 = 0x0300;
const BS_TOP: u32 = 0x0400;
const BS_BOTTOM: u32 = 0x0800;
const BS_VCENTER: u32 = 0x0c00;
const BS_PUSHLIKE: u32 = 0x1000;
const BS_MULTILINE: u32 = 0x2000;

const DT_LEFT: u32 = 0x0000;
const DT_CENTER: u32 = 0x0001;
const DT_RIGHT: u32 = 0x0002;
const DT_VCENTER: u32 = 0x0004;
const DT_BOTTOM: u32 = 0x0008;
const DT_WORDBREAK: u32 = 0x0010;
const DT_SINGLELINE: u32 = 0x0020;
const DT_EXPANDTABS: u32 = 0x0040;
const DT_CALCRECT: u32 = 0x0400;
const DT_NOPREFIX: u32 = 0x0800;

const COLOR_WINDOW: i32 = 5;
const COLOR_WINDOWFRAME: i32 = 6;
const COLOR_3DFACE: i32 = 15;
const COLOR_3DSHADOW: i32 = 16;
const COLOR_GRAYTEXT: i32 = 17;
const COLOR_BTNTEXT: i32 = 18;
const COLOR_3DHILIGHT: i32 = 20;
const COLOR_3DDKSHADOW: i32 = 21;
const COLOR_3DLIGHT: i32 = 22;
const TRANSPARENT: i32 = 1;
const SRCCOPY: u32 = 0x00cc_0020;

const STN_CLICKED: u32 = 0;
const STN_DBLCLK: u32 = 1;
const STN_ENABLE: u32 = 2;
const STN_DISABLE: u32 = 3;

const WS_TABSTOP: u32 = 0x0001_0000;
const SWP_NOSIZE: u32 = 0x0001;
const SWP_NOMOVE: u32 = 0x0002;
const SWP_NOZORDER: u32 = 0x0004;
const SWP_NOACTIVATE: u32 = 0x0010;

const IMAGE_BITMAP: u32 = 0;
const IMAGE_ICON: u32 = 1;
const IMAGE_CURSOR: u32 = 2;
const IMAGE_ENHMETAFILE: u32 = 3;
const LR_SHARED: u32 = 0x8000;

const OBJ_BITMAP: u32 = 7;
const OBJ_ENHMETAFILE: u32 = 13;

const HTCLIENT: u32 = 1;
const HTTRANSPARENT: u32 = u32::MAX;

const DLGC_WANTARROWS: u32 = 0x0001;
const DLGC_DEFPUSHBUTTON: u32 = 0x0010;
const DLGC_UNDEFPUSHBUTTON: u32 = 0x0020;
const DLGC_RADIOBUTTON: u32 = 0x0040;
const DLGC_STATIC: u32 = 0x0100;
const DLGC_BUTTON: u32 = 0x2000;

const BS_PUSHBUTTON: u32 = 0x0;
const BS_DEFPUSHBUTTON: u32 = 0x1;
const BS_CHECKBOX: u32 = 0x2;
const BS_AUTOCHECKBOX: u32 = 0x3;
const BS_RADIOBUTTON: u32 = 0x4;
const BS_3STATE: u32 = 0x5;
const BS_AUTO3STATE: u32 = 0x6;
const BS_GROUPBOX: u32 = 0x7;
const BS_USERBUTTON: u32 = 0x8;
const BS_AUTORADIOBUTTON: u32 = 0x9;
const BS_OWNERDRAW: u32 = 0xb;
const BS_TYPEMASK: u32 = 0x0f;
const BS_ICON: u32 = 0x0040;
const BS_BITMAP: u32 = 0x0080;
const BS_NOTIFY: u32 = 0x4000;

const BST_CHECKED: u32 = 0x0001;
const BST_INDETERMINATE: u32 = 0x0002;
const BST_PUSHED: u32 = 0x0004;
const BST_FOCUS: u32 = 0x0008;
const BUTTON_BTNPRESSED: u32 = 0x0040;
const BUTTON_NSTATES: u32 = 0x000f;

const BN_CLICKED: u32 = 0;
const BN_DOUBLECLICKED: u32 = 5;
const BN_SETFOCUS: u32 = 6;
const BN_KILLFOCUS: u32 = 7;
const VK_SPACE: u32 = 0x20;

#[derive(Default)]
struct StaticState {
    font: u32,
    image: u32,
}

static STATICS: Mutex<Option<HashMap<u32, StaticState>>> = Mutex::new(None);

fn with_static<R>(hwnd: u32, f: impl FnOnce(&mut StaticState) -> R) -> R {
    let mut guard = STATICS.lock().unwrap_or_else(PoisonError::into_inner);
    let map = guard.get_or_insert_with(HashMap::new);
    f(map.entry(hwnd).or_default())
}

fn forget_static(hwnd: u32) {
    let mut guard = STATICS.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(map) = guard.as_mut() {
        map.remove(&hwnd);
    }
}

#[derive(Default)]
struct ButtonState {
    state: u32,
    font: u32,
    image: u32,
}

static BUTTONS: Mutex<Option<HashMap<u32, ButtonState>>> = Mutex::new(None);

fn with_button<R>(hwnd: u32, f: impl FnOnce(&mut ButtonState) -> R) -> R {
    let mut guard = BUTTONS.lock().unwrap_or_else(PoisonError::into_inner);
    let map = guard.get_or_insert_with(HashMap::new);
    f(map.entry(hwnd).or_default())
}

fn forget_button(hwnd: u32) {
    let mut guard = BUTTONS.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(map) = guard.as_mut() {
        map.remove(&hwnd);
    }
}

/// Current check state (`BST_UNCHECKED` / `BST_CHECKED` / `BST_INDETERMINATE`) for `dialog_canvas`.
pub(crate) fn button_check_state(hwnd: u32) -> u32 {
    with_button(hwnd, |b| b.state & 3)
}

fn has_text_style(style: u32) -> bool {
    matches!(
        style & SS_TYPEMASK,
        SS_SIMPLE | SS_LEFT | SS_LEFTNOWORDWRAP | SS_CENTER | SS_RIGHT | SS_OWNERDRAW
    )
}

/// Wine: dlls/user32/static.c STATIC_SendWmCtlColorStatic.
fn send_ctlcolor_static(ctx: &mut Context, hwnd: u32, hdc: u32) -> u32 {
    let parent = super::GetParent(ctx, HWND::from_raw(hwnd)).to_raw();
    let target = if parent != 0 { parent } else { hwnd };
    let mut hbrush = super::wnd::send_message(ctx, target, WM_CTLCOLORSTATIC, hdc, hwnd);
    if hbrush == 0 {
        hbrush = super::DefWindowProcW(
            ctx,
            HWND::from_raw(target),
            WM_CTLCOLORSTATIC.try_into(),
            hdc,
            hwnd,
        );
    }
    hbrush
}

/// Copy `rect` + `hwnd`'s full UTF-16 text into scratch guest memory (stack when `<= 0x1000`
/// bytes, otherwise process heap) and invoke `f(ctx, rect_addr, text_addr, utf16_len)`.
fn with_window_text_rect<R>(
    ctx: &mut Context,
    hwnd: u32,
    rect: [i32; 4],
    f: impl FnOnce(&mut Context, u32, u32, i32) -> R,
) -> Option<R> {
    let text = super::lock()
        .windows
        .texts
        .get(&hwnd)
        .cloned()
        .unwrap_or_default();
    if text.is_empty() {
        return None;
    }
    let build = |slice: &[u16]| {
        let mut bytes = Vec::with_capacity(16usize.saturating_add(slice.len().saturating_mul(2)));
        for v in rect {
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        for &u in slice {
            bytes.extend_from_slice(&u.to_le_bytes());
        }
        bytes
    };
    let full_bytes = 16usize.saturating_add(text.len().saturating_mul(2));
    if full_bytes <= 0x1000 {
        let bytes = build(&text);
        return Some(controls::with_guest_bytes(ctx, &bytes, |ctx, at| {
            f(ctx, at, at.wrapping_add(16), text.len() as i32)
        }));
    }
    // Bind outside `if let`: the kernel32 lock ends with this statement, before `f` (it draws,
    // which locks kernel32 again) and before `at` is freed (H141).
    let block = u32::try_from(full_bytes).ok().and_then(|len| {
        crate::kernel32::lock()
            .process_heap
            .try_alloc(&mut ctx.memory, len)
            .filter(|&a| a != 0)
    });
    if let Some(at) = block {
        let bytes = build(&text);
        crate::guest::write_bytes(&mut ctx.memory, at, &bytes);
        let r = f(ctx, at, at.wrapping_add(16), text.len() as i32);
        crate::kernel32::lock()
            .process_heap
            .free(&mut ctx.memory, at);
        return Some(r);
    }
    crate::faked::faked!(
        "user32",
        "stdctrl: long control text truncated to 0x7e0 UTF-16 units when heap scratch allocation fails"
    );
    let slice = text.get(..text.len().min(0x7e0)).unwrap_or(&[]);
    let bytes = build(slice);
    Some(controls::with_guest_bytes(ctx, &bytes, |ctx, at| {
        f(ctx, at, at.wrapping_add(16), slice.len() as i32)
    }))
}

/// Draw `hwnd`'s window text into `hdc` inside `rect` with `DrawTextW(format)`.
fn draw_window_text(
    ctx: &mut Context,
    hdc: crate::gdi32::HDC,
    hwnd: u32,
    rect: [i32; 4],
    format: u32,
) -> i32 {
    with_window_text_rect(ctx, hwnd, rect, |ctx, rect_at, text_at, len| {
        super::DrawTextW(ctx, hdc, text_at, len, rect_at, format)
    })
    .unwrap_or(0)
}

/// Measure `hwnd`'s window text width/height using `DrawTextW(format | DT_CALCRECT)`.
fn measure_window_text(
    ctx: &mut Context,
    hdc: crate::gdi32::HDC,
    hwnd: u32,
    rect: [i32; 4],
    format: u32,
) -> Option<[i32; 4]> {
    with_window_text_rect(ctx, hwnd, rect, |ctx, rect_at, text_at, len| {
        super::DrawTextW(ctx, hdc, text_at, len, rect_at, format | DT_CALCRECT);
        [
            ctx.memory.read::<i32>(rect_at),
            ctx.memory.read::<i32>(rect_at.wrapping_add(4)),
            ctx.memory.read::<i32>(rect_at.wrapping_add(8)),
            ctx.memory.read::<i32>(rect_at.wrapping_add(12)),
        ]
    })
}

/// Draw a 1-pixel alternating dotted focus rectangle inside `r` (Wine: DrawFocusRect).
fn draw_focus_dots(ctx: &mut Context, hdc: crate::gdi32::HDC, r: [i32; 4]) {
    let [l, t, rr, b] = r;
    if rr <= l.saturating_add(1) || b <= t.saturating_add(1) {
        return;
    }
    let col = <crate::gdi32::COLORREF as crate::FromABIParam>::from_abi(super::GetSysColor(
        ctx,
        COLOR_WINDOWFRAME,
    ));
    let x1 = rr.saturating_sub(1);
    let y1 = b.saturating_sub(1);
    let max_span = 4096i32;
    let x_end = x1.min(l.saturating_add(max_span));
    let y_end = y1.min(t.saturating_add(max_span));
    let mut x = l;
    while x <= x_end {
        if (x.wrapping_sub(l) & 1) == 0 {
            crate::gdi32::SetPixel(ctx, hdc, x, t, col);
            crate::gdi32::SetPixel(ctx, hdc, x, y1, col);
        }
        x = x.saturating_add(1);
    }
    let mut y = t.saturating_add(1);
    while y < y_end {
        if (y.wrapping_sub(t) & 1) == 0 {
            crate::gdi32::SetPixel(ctx, hdc, l, y, col);
            crate::gdi32::SetPixel(ctx, hdc, x1, y, col);
        }
        y = y.saturating_add(1);
    }
}

/// Draw a 13x13 circular radio-button indicator in `rbox` (distinct from a square checkbox).
fn draw_radio_indicator(
    ctx: &mut Context,
    hdc: crate::gdi32::HDC,
    rbox: [i32; 4],
    bg_br: u32,
    mark_br: Option<u32>,
) {
    // Horizontal insets for each row of a 13x13 circle.
    const OUTER: [i32; 13] = [4, 2, 1, 1, 0, 0, 0, 0, 0, 1, 1, 2, 4];
    const INNER: [i32; 13] = [0, 4, 2, 2, 1, 1, 1, 1, 1, 2, 2, 4, 0];
    let x0 = rbox[0];
    let y0 = rbox[1];
    let shadow = super::GetSysColorBrush(ctx, COLOR_3DSHADOW);
    let hilight = super::GetSysColorBrush(ctx, COLOR_3DHILIGHT);
    for (row, &ins) in OUTER.iter().enumerate() {
        let y = y0.saturating_add(row as i32);
        let lx = x0.saturating_add(ins);
        let rx = x0.saturating_add(13i32.saturating_sub(ins));
        let mid = x0.saturating_add(13i32.saturating_sub(row as i32));
        if lx < mid.min(rx) {
            controls::fill(ctx, hdc, [lx, y, mid.min(rx), y.saturating_add(1)], shadow);
        }
        if mid.max(lx) < rx {
            controls::fill(ctx, hdc, [mid.max(lx), y, rx, y.saturating_add(1)], hilight);
        }
    }
    for (row, &ins) in INNER.iter().enumerate() {
        if row == 0 || row == 12 {
            continue;
        }
        let y = y0.saturating_add(row as i32);
        let lx = x0.saturating_add(ins);
        let rx = x0.saturating_add(13i32.saturating_sub(ins));
        controls::fill(ctx, hdc, [lx, y, rx, y.saturating_add(1)], bg_br);
    }
    if let Some(mark) = mark_br {
        for (dy, (xl, xr)) in [
            (4, (5, 8)),
            (5, (4, 9)),
            (6, (4, 9)),
            (7, (4, 9)),
            (8, (5, 8)),
        ] {
            let y = y0.saturating_add(dy);
            controls::fill(
                ctx,
                hdc,
                [
                    x0.saturating_add(xl),
                    y,
                    x0.saturating_add(xr),
                    y.saturating_add(1),
                ],
                mark,
            );
        }
    }
}

/// Draw a 1-pixel 2-colour rectangular frame (`tl` top/left, `br` bottom/right).
fn draw_bevel(ctx: &mut Context, hdc: crate::gdi32::HDC, r: [i32; 4], tl: i32, br: i32) {
    let [l, t, rr, b] = r;
    if rr <= l || b <= t {
        return;
    }
    let tl_br = super::GetSysColorBrush(ctx, tl);
    let br_br = super::GetSysColorBrush(ctx, br);
    controls::fill(
        ctx,
        hdc,
        [l, t, rr.saturating_sub(1), t.saturating_add(1)],
        tl_br,
    );
    controls::fill(
        ctx,
        hdc,
        [l, t, l.saturating_add(1), b.saturating_sub(1)],
        tl_br,
    );
    controls::fill(ctx, hdc, [l, b.saturating_sub(1), rr, b], br_br);
    controls::fill(ctx, hdc, [rr.saturating_sub(1), t, rr, b], br_br);
}

fn inset_rect(r: [i32; 4], n: i32) -> [i32; 4] {
    [
        r[0].saturating_add(n),
        r[1].saturating_add(n),
        r[2].saturating_sub(n),
        r[3].saturating_sub(n),
    ]
}

/// Paint a Static control into `hdc` (after `WM_CTLCOLORSTATIC` produced `hbrush`).
// Wine: dlls/user32/static.c STATIC_PaintOwnerDrawfn, STATIC_PaintTextfn, STATIC_PaintRectfn,
// STATIC_PaintBitmapfn, STATIC_PaintEtchedfn
fn static_paint_dc(
    ctx: &mut Context,
    hwnd: u32,
    hdc: crate::gdi32::HDC,
    full_style: u32,
    hbrush: u32,
) {
    let h = HWND::from_raw(hwnd);
    let (cw, ch) = controls::client(hwnd);
    let style = full_style & SS_TYPEMASK;
    let font = with_static(hwnd, |st| st.font);

    match style {
        SS_OWNERDRAW => {
            let old_font = (font != 0).then(|| {
                crate::gdi32::SelectObject(ctx, hdc, crate::gdi32::HGDIOBJ::from_raw(font))
            });
            let parent = super::GetParent(ctx, h).to_raw();
            if parent != 0 {
                let id = controls::window_info(hwnd).2;
                let state = if super::IsWindowEnabled(ctx, h) {
                    0
                } else {
                    ODS_DISABLED
                };
                let dis = [
                    ODT_STATIC,
                    id,
                    0,
                    ODA_DRAWENTIRE,
                    state,
                    hwnd,
                    hdc.to_raw(),
                    0,
                    0,
                    cw as u32,
                    ch as u32,
                    0,
                ];
                send_draw_item(ctx, parent, id, dis);
            }
            if let Some(old) = old_font {
                crate::gdi32::SelectObject(ctx, hdc, old);
            }
        }
        SS_LEFT | SS_CENTER | SS_RIGHT | SS_SIMPLE | SS_LEFTNOWORDWRAP => {
            if cw <= 0 || ch <= 0 {
                return;
            }
            let old_font = (font != 0).then(|| {
                crate::gdi32::SelectObject(ctx, hdc, crate::gdi32::HGDIOBJ::from_raw(font))
            });
            if style != SS_SIMPLE && hbrush != 0 {
                controls::fill(ctx, hdc, [0, 0, cw, ch], hbrush);
            }
            let mut format = match style {
                SS_CENTER => DT_CENTER | DT_EXPANDTABS | DT_WORDBREAK,
                SS_RIGHT => DT_RIGHT | DT_EXPANDTABS | DT_WORDBREAK,
                SS_SIMPLE => DT_LEFT | DT_SINGLELINE,
                SS_LEFTNOWORDWRAP => DT_LEFT | DT_EXPANDTABS,
                _ => DT_LEFT | DT_EXPANDTABS | DT_WORDBREAK,
            };
            let ex_style = super::wnd::with_window(h, |w| w.ex_style).unwrap_or(0);
            if ex_style & WS_EX_RIGHT != 0 {
                format = DT_RIGHT | (format & !(DT_LEFT | DT_CENTER));
            }
            if full_style & SS_NOPREFIX != 0 {
                format |= DT_NOPREFIX;
            }
            if style != SS_SIMPLE && full_style & SS_CENTERIMAGE != 0 {
                format |= DT_SINGLELINE | DT_VCENTER;
            }
            let old_color = (!super::IsWindowEnabled(ctx, h)).then(|| {
                let gray = super::GetSysColor(ctx, COLOR_GRAYTEXT);
                crate::gdi32::SetTextColor(ctx, hdc, gray)
            });
            let old_bk =
                (style != SS_SIMPLE).then(|| crate::gdi32::SetBkMode(ctx, hdc, TRANSPARENT));
            draw_window_text(ctx, hdc, hwnd, [0, 0, cw, ch], format);
            if let Some(bk) = old_bk {
                crate::gdi32::SetBkMode(ctx, hdc, bk);
            }
            if let Some(c) = old_color {
                crate::gdi32::SetTextColor(ctx, hdc, c);
            }
            if let Some(old) = old_font {
                crate::gdi32::SelectObject(ctx, hdc, old);
            }
        }
        SS_BLACKRECT | SS_GRAYRECT | SS_WHITERECT => {
            if cw > 0 && ch > 0 {
                let col = match style {
                    SS_BLACKRECT => COLOR_3DDKSHADOW,
                    SS_GRAYRECT => COLOR_3DSHADOW,
                    _ => COLOR_3DHILIGHT,
                };
                let br = super::GetSysColorBrush(ctx, col);
                controls::fill(ctx, hdc, [0, 0, cw, ch], br);
            }
        }
        SS_BLACKFRAME | SS_GRAYFRAME | SS_WHITEFRAME => {
            if cw > 0 && ch > 0 {
                let col = match style {
                    SS_BLACKFRAME => COLOR_3DDKSHADOW,
                    SS_GRAYFRAME => COLOR_3DSHADOW,
                    _ => COLOR_3DHILIGHT,
                };
                draw_bevel(ctx, hdc, [0, 0, cw, ch], col, col);
            }
        }
        SS_BITMAP => {
            let hbmp = with_static(hwnd, |st| st.image);
            if hbmp != 0
                && crate::gdi32::GetObjectType(ctx, crate::HANDLE::from_raw(hbmp)) == OBJ_BITMAP
            {
                let mem_dc = crate::gdi32::CreateCompatibleDC(ctx, hdc);
                if !mem_dc.is_null() {
                    let (bw, bh) = controls::with_guest_bytes(ctx, &[0u8; 32], |ctx, at| {
                        if crate::gdi32::GetObjectW(ctx, crate::HANDLE::from_raw(hbmp), 32, at) != 0
                        {
                            (
                                ctx.memory.read::<i32>(at.wrapping_add(4)),
                                ctx.memory.read::<i32>(at.wrapping_add(8)),
                            )
                        } else {
                            (0, 0)
                        }
                    });
                    if bw > 0 && bh > 0 && cw > 0 && ch > 0 {
                        let old =
                            crate::gdi32::SelectObject(ctx, mem_dc, crate::HANDLE::from_raw(hbmp));
                        let (dx, dy, dw, dh) = if full_style & SS_CENTERIMAGE != 0 {
                            if hbrush != 0 {
                                controls::fill(ctx, hdc, [0, 0, cw, ch], hbrush);
                            }
                            (
                                cw.saturating_sub(bw) >> 1,
                                ch.saturating_sub(bh) >> 1,
                                bw,
                                bh,
                            )
                        } else {
                            (0, 0, cw, ch)
                        };
                        crate::gdi32::StretchBlt(
                            ctx, hdc, dx, dy, dw, dh, mem_dc, 0, 0, bw, bh, SRCCOPY,
                        );
                        crate::gdi32::SelectObject(ctx, mem_dc, old);
                    }
                    crate::gdi32::DeleteDC(ctx, mem_dc);
                }
            }
        }
        SS_ETCHEDHORZ | SS_ETCHEDVERT | SS_ETCHEDFRAME => {
            if cw > 0 && ch > 0 {
                draw_bevel(ctx, hdc, [0, 0, cw, ch], COLOR_3DSHADOW, COLOR_3DHILIGHT);
                draw_bevel(
                    ctx,
                    hdc,
                    inset_rect([0, 0, cw, ch], 1),
                    COLOR_3DHILIGHT,
                    COLOR_3DSHADOW,
                );
            }
        }
        SS_ICON => {
            if hbrush != 0 && cw > 0 && ch > 0 {
                controls::fill(ctx, hdc, [0, 0, cw, ch], hbrush);
            }
            if with_static(hwnd, |st| st.image) != 0 {
                crate::faked::faked!(
                    "user32",
                    "Static SS_ICON: background filled, icon pixels are not drawn"
                );
            }
        }
        SS_ENHMETAFILE => {
            if hbrush != 0 && cw > 0 && ch > 0 {
                controls::fill(ctx, hdc, [0, 0, cw, ch], hbrush);
            }
            crate::faked::faked!(
                "user32",
                "Static SS_ENHMETAFILE: background filled, metafile is not drawn"
            );
        }
        _ => {}
    }
}

/// Wine: dlls/user32/static.c STATIC_TryPaintFcn.
fn static_try_paint(ctx: &mut Context, hwnd: u32, full_style: u32) {
    if !super::IsWindowVisible(ctx, HWND::from_raw(hwnd)) {
        return;
    }
    if super::dialog_canvas::owns_control(hwnd) {
        super::dialog_canvas::dirty();
        return;
    }
    let (cw, ch) = controls::client(hwnd);
    let hdc = super::GetDC(ctx, HWND::from_raw(hwnd));
    if hdc.is_null() {
        return;
    }
    let hrgn = crate::gdi32::CreateRectRgn(ctx, 0, 0, cw, ch);
    crate::gdi32::SelectClipRgn(ctx, hdc, hrgn);
    let hbrush = send_ctlcolor_static(ctx, hwnd, hdc.to_raw());
    static_paint_dc(ctx, hwnd, hdc, full_style, hbrush);
    crate::gdi32::SelectClipRgn(ctx, hdc, crate::HANDLE::null());
    if !hrgn.is_null() {
        crate::gdi32::DeleteObject(ctx, hrgn);
    }
    super::ReleaseDC(ctx, HWND::from_raw(hwnd), hdc);
}

/// Decode a `\xff<lo><hi>` (ANSI) or `\uffff<id>` (wide) static resource name prefix.
// Wine: dlls/user32/static.c StaticWndProc_common WM_NCCREATE
fn decode_static_res_name(ctx: &Context, name: u32, wide: bool) -> (u32, bool) {
    if name <= 0xffff {
        return (name, true);
    }
    if !wide {
        if let Some(b) = crate::guest::user_bytes(&ctx.memory, name, 3)
            && b.first() == Some(&0xff)
        {
            let lo = b.get(1).copied().unwrap_or(0);
            let hi = b.get(2).copied().unwrap_or(0);
            return (u32::from(u16::from_le_bytes([lo, hi])), true);
        }
    } else if let Some(b) = crate::guest::user_bytes(&ctx.memory, name, 4) {
        let w0 = u16::from_le_bytes([
            b.first().copied().unwrap_or(0),
            b.get(1).copied().unwrap_or(0),
        ]);
        if w0 == 0xffff {
            let w1 = u16::from_le_bytes([
                b.get(2).copied().unwrap_or(0),
                b.get(3).copied().unwrap_or(0),
            ]);
            return (u32::from(w1), true);
        }
    }
    (name, wide)
}

/// Wine: dlls/user32/static.c STATIC_SetIcon.
fn static_set_icon(ctx: &mut Context, hwnd: u32, hicon: u32, full_style: u32) -> u32 {
    let size = if hicon != 0 {
        match super::cursoricon::icon_size(hicon) {
            Some(sz) => Some(sz),
            None => return 0,
        }
    } else {
        None
    };
    let prev = with_static(hwnd, |st| std::mem::replace(&mut st.image, hicon));
    if let Some((cx, cy)) = size
        && full_style & (SS_CENTERIMAGE | SS_REALSIZECONTROL) == 0
    {
        super::SetWindowPos(
            ctx,
            HWND::from_raw(hwnd),
            0,
            0,
            0,
            cx,
            cy,
            SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOZORDER,
        );
    }
    prev
}

/// Wine: dlls/user32/static.c STATIC_SetBitmap.
fn static_set_bitmap(ctx: &mut Context, hwnd: u32, hbmp: u32, full_style: u32) -> u32 {
    if hbmp != 0 && crate::gdi32::GetObjectType(ctx, crate::HANDLE::from_raw(hbmp)) != OBJ_BITMAP {
        return 0;
    }
    let prev = with_static(hwnd, |st| std::mem::replace(&mut st.image, hbmp));
    if hbmp != 0 && full_style & (SS_CENTERIMAGE | SS_REALSIZECONTROL) == 0 {
        let (bw, bh) = controls::with_guest_bytes(ctx, &[0u8; 32], |ctx, at| {
            if crate::gdi32::GetObjectW(ctx, crate::HANDLE::from_raw(hbmp), 32, at) != 0 {
                (
                    ctx.memory.read::<i32>(at.wrapping_add(4)),
                    ctx.memory.read::<i32>(at.wrapping_add(8)),
                )
            } else {
                (0, 0)
            }
        });
        if bw > 0 || bh > 0 {
            super::SetWindowPos(
                ctx,
                HWND::from_raw(hwnd),
                0,
                0,
                0,
                bw,
                bh,
                SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOZORDER,
            );
        }
    }
    prev
}

/// Wine: dlls/user32/static.c STATIC_SetEnhMetaFile.
fn static_set_emf(ctx: &mut Context, hwnd: u32, hemf: u32) -> u32 {
    if hemf != 0
        && crate::gdi32::GetObjectType(ctx, crate::HANDLE::from_raw(hemf)) != OBJ_ENHMETAFILE
    {
        return 0;
    }
    with_static(hwnd, |st| std::mem::replace(&mut st.image, hemf))
}

/// Wine: dlls/user32/static.c STATIC_GetImage.
fn static_get_image(hwnd: u32, wparam: u32, style: u32) -> u32 {
    match style & SS_TYPEMASK {
        SS_ICON if wparam == IMAGE_ICON || wparam == IMAGE_CURSOR => {}
        SS_BITMAP if wparam == IMAGE_BITMAP => {}
        SS_ENHMETAFILE if wparam == IMAGE_ENHMETAFILE => {}
        _ => return 0,
    }
    with_static(hwnd, |st| st.image)
}

/// Wine: dlls/user32/static.c StaticWndProc_common.
pub(crate) fn static_proc(
    ctx: &mut Context,
    hwnd: u32,
    msg: u32,
    w: u32,
    l: u32,
    wide: bool,
) -> u32 {
    let h = HWND::from_raw(hwnd);
    if !super::wnd::is_window(hwnd) {
        return 0;
    }
    // Wine: dlls/user32/static.c StaticWndProc_common NtUserSetWindowFNID reserves the
    // control's internal extra bytes (offset 0..4) against GetWindowLong/SetWindowLong.
    super::wnd::reserve_private_extra(hwnd, 4);
    let full_style = super::wnd::with_window(h, |win| win.style).unwrap_or(0);
    let style = full_style & SS_TYPEMASK;

    match msg {
        WM_CREATE => 0,
        WM_NCDESTROY => {
            forget_static(hwnd);
            if style == SS_ICON {
                0
            } else {
                def(ctx, hwnd, msg, w, l, wide)
            }
        }
        WM_ERASEBKGND => 1,
        WM_PAINT | WM_PRINTCLIENT => {
            let (cw, ch) = controls::client(hwnd);
            if w != 0 {
                let hdc = crate::gdi32::HDC::from_raw(w);
                let old_rgn = crate::gdi32::CreateRectRgn(ctx, 0, 0, 0, 0);
                let had_clip =
                    !old_rgn.is_null() && crate::gdi32::GetClipRgn(ctx, hdc, old_rgn) == 1;
                let hrgn = crate::gdi32::CreateRectRgn(ctx, 0, 0, cw, ch);
                crate::gdi32::SelectClipRgn(ctx, hdc, hrgn);
                let hbrush = send_ctlcolor_static(ctx, hwnd, w);
                static_paint_dc(ctx, hwnd, hdc, full_style, hbrush);
                crate::gdi32::SelectClipRgn(
                    ctx,
                    hdc,
                    if had_clip {
                        old_rgn
                    } else {
                        crate::HANDLE::null()
                    },
                );
                if !hrgn.is_null() {
                    crate::gdi32::DeleteObject(ctx, hrgn);
                }
                if !old_rgn.is_null() {
                    crate::gdi32::DeleteObject(ctx, old_rgn);
                }
            } else if super::dialog_canvas::owns_control(hwnd) {
                super::dialog_canvas::dirty();
                super::paint::forget(hwnd);
            } else {
                controls::with_guest_bytes(ctx, &[0u8; 64], |ctx, ps| {
                    let hdc = super::BeginPaint(ctx, h, Ptr::new(ps));
                    if !hdc.is_null() {
                        let hrgn = crate::gdi32::CreateRectRgn(ctx, 0, 0, cw, ch);
                        crate::gdi32::SelectClipRgn(ctx, hdc, hrgn);
                        let hbrush = send_ctlcolor_static(ctx, hwnd, hdc.to_raw());
                        static_paint_dc(ctx, hwnd, hdc, full_style, hbrush);
                        crate::gdi32::SelectClipRgn(ctx, hdc, crate::HANDLE::null());
                        if !hrgn.is_null() {
                            crate::gdi32::DeleteObject(ctx, hrgn);
                        }
                        super::EndPaint(ctx, h, Ptr::new(ps));
                    }
                });
            }
            0
        }
        WM_ENABLE => {
            static_try_paint(ctx, hwnd, full_style);
            if full_style & SS_NOTIFY != 0 {
                controls::notify(ctx, hwnd, if w != 0 { STN_ENABLE } else { STN_DISABLE });
            }
            0
        }
        WM_SYSCOLORCHANGE => {
            static_try_paint(ctx, hwnd, full_style);
            0
        }
        WM_NCCREATE => {
            if full_style & SS_SUNKEN != 0 || style == SS_ETCHEDHORZ || style == SS_ETCHEDVERT {
                super::wnd::with_window(h, |win| win.ex_style |= WS_EX_STATICEDGE);
            }
            if style == SS_ETCHEDHORZ || style == SS_ETCHEDVERT {
                let ex_style = super::wnd::with_window(h, |win| win.ex_style).unwrap_or(0);
                let (cw, ch) = controls::client(hwnd);
                let mut rc = RECT {
                    left: 0,
                    top: 0,
                    right: if style == SS_ETCHEDVERT { 0 } else { cw },
                    bottom: if style == SS_ETCHEDHORZ { 0 } else { ch },
                };
                let bytes = [rc.left, rc.top, rc.right, rc.bottom]
                    .iter()
                    .flat_map(|v| v.to_le_bytes())
                    .collect::<Vec<u8>>();
                let (w_new, h_new) = controls::with_guest_bytes(ctx, &bytes, |ctx, at| {
                    super::AdjustWindowRectEx(ctx, at, full_style, false, ex_style);
                    rc.left = ctx.memory.read::<i32>(at);
                    rc.top = ctx.memory.read::<i32>(at.wrapping_add(4));
                    rc.right = ctx.memory.read::<i32>(at.wrapping_add(8));
                    rc.bottom = ctx.memory.read::<i32>(at.wrapping_add(12));
                    (
                        rc.right.saturating_sub(rc.left),
                        rc.bottom.saturating_sub(rc.top),
                    )
                });
                super::SetWindowPos(
                    ctx,
                    h,
                    0,
                    0,
                    0,
                    w_new,
                    h_new,
                    SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOZORDER,
                );
            }
            if l != 0 {
                let Some(cs) = super::layout::read_createstruct(ctx, l) else {
                    crate::guest::bad_pointer("StaticWndProc WM_NCCREATE", l);
                    return 0;
                };
                // (hInstance and lpszName; neither is above 4 GB in a CREATESTRUCT of ours.)
                let [_, hinstance, _, _, _, _, _, _, _, raw_name, _, _] = cs;
                let (hinstance, raw_name) = (hinstance as u32, raw_name as u32);
                match style {
                    SS_ICON => {
                        let (name, is_wide) = decode_static_res_name(ctx, raw_name, wide);
                        let mut hicon = 0u32;
                        let is_int = name != 0 && name <= 0xffff;
                        if hinstance > 0xffff {
                            if full_style & SS_REALSIZEIMAGE != 0 {
                                hicon = if is_wide {
                                    super::LoadImageW(
                                        ctx,
                                        hinstance,
                                        Ptr::new(name),
                                        IMAGE_ICON,
                                        0,
                                        0,
                                        LR_SHARED,
                                    )
                                    .to_raw()
                                } else {
                                    super::LoadImageA(
                                        ctx,
                                        hinstance,
                                        Ptr::new(name),
                                        IMAGE_ICON,
                                        0,
                                        0,
                                        LR_SHARED,
                                    )
                                    .to_raw()
                                };
                            } else if is_int {
                                // Only resolve when the resource exists in the module.
                                let found = crate::kernel32::lock()
                                    .find_resource_in(
                                        ctx,
                                        hinstance,
                                        exe::ResourceName::Id(14), // RT_GROUP_ICON
                                        exe::ResourceName::Id(name),
                                    )
                                    .is_some();
                                if found {
                                    hicon = super::LoadIconW(ctx, hinstance, Ptr::new(name));
                                }
                            }
                        }
                        if hicon == 0 && (32512..=32518).contains(&name) {
                            hicon = super::LoadIconW(ctx, 0, Ptr::new(name));
                        }
                        static_set_icon(ctx, hwnd, hicon, full_style);
                    }
                    SS_BITMAP => {
                        if hinstance > 0xffff {
                            let (name, is_wide) = decode_static_res_name(ctx, raw_name, wide);
                            let hbmp = if is_wide {
                                super::LoadBitmapW(ctx, hinstance, name)
                            } else {
                                super::LoadBitmapA(ctx, hinstance, name)
                            };
                            static_set_bitmap(ctx, hwnd, hbmp, full_style);
                        }
                    }
                    _ => {}
                }
            }
            def(ctx, hwnd, msg, w, l, wide)
        }
        WM_SETTEXT => {
            if has_text_style(full_style) {
                let r = def(ctx, hwnd, msg, w, l, wide);
                static_try_paint(ctx, hwnd, full_style);
                r
            } else {
                0
            }
        }
        WM_SETFONT => {
            if has_text_style(full_style) {
                with_static(hwnd, |st| st.font = w);
                if l & 0xffff != 0 {
                    super::InvalidateRect(ctx, h, Ptr::new(0), true);
                }
            }
            0
        }
        WM_GETFONT => with_static(hwnd, |st| st.font),
        WM_NCHITTEST => {
            if full_style & SS_NOTIFY != 0 {
                HTCLIENT
            } else {
                HTTRANSPARENT
            }
        }
        WM_GETDLGCODE => DLGC_STATIC,
        WM_LBUTTONDOWN | WM_NCLBUTTONDOWN => {
            if full_style & SS_NOTIFY != 0 {
                controls::notify(ctx, hwnd, STN_CLICKED);
            }
            0
        }
        WM_LBUTTONDBLCLK | WM_NCLBUTTONDBLCLK => {
            if full_style & SS_NOTIFY != 0 {
                controls::notify(ctx, hwnd, STN_DBLCLK);
            }
            0
        }
        STM_GETIMAGE => static_get_image(hwnd, w, full_style),
        STM_GETICON => static_get_image(hwnd, IMAGE_ICON, full_style),
        STM_SETIMAGE => {
            let res = match w {
                IMAGE_BITMAP => {
                    if style != SS_BITMAP {
                        return 0;
                    }
                    static_set_bitmap(ctx, hwnd, l, full_style)
                }
                IMAGE_ENHMETAFILE => {
                    if style != SS_ENHMETAFILE {
                        return 0;
                    }
                    static_set_emf(ctx, hwnd, l)
                }
                IMAGE_ICON | IMAGE_CURSOR => {
                    if style != SS_ICON {
                        return 0;
                    }
                    static_set_icon(ctx, hwnd, l, full_style)
                }
                _ => 0,
            };
            static_try_paint(ctx, hwnd, full_style);
            res
        }
        STM_SETICON => {
            if style != SS_ICON {
                return 0;
            }
            let res = static_set_icon(ctx, hwnd, w, full_style);
            static_try_paint(ctx, hwnd, full_style);
            res
        }
        _ => def(ctx, hwnd, msg, w, l, wide),
    }
}

fn max_check_state(btn_type: u32) -> u32 {
    match btn_type {
        BS_CHECKBOX | BS_AUTOCHECKBOX | BS_RADIOBUTTON | BS_AUTORADIOBUTTON => 1,
        BS_3STATE | BS_AUTO3STATE => 2,
        _ => 0,
    }
}

/// Check `hwnd` and uncheck every other radio button in its `WS_GROUP` group.
// Wine: dlls/user32/button.c BUTTON_CheckAutoRadioButton
fn check_auto_radio_button(ctx: &mut Context, hwnd: u32) {
    let parent = super::GetParent(ctx, HWND::from_raw(hwnd));
    let mut visited = std::collections::BTreeSet::new();
    let mut sibling = hwnd;
    for _ in 0..4096 {
        if sibling == 0 || !visited.insert(sibling) {
            break;
        }
        if super::wnd::send_message(ctx, sibling, WM_GETDLGCODE, 0, 0)
            == (DLGC_BUTTON | DLGC_RADIOBUTTON)
        {
            super::wnd::send_message(
                ctx,
                sibling,
                BM_SETCHECK,
                if sibling == hwnd { BST_CHECKED } else { 0 },
                0,
            );
        }
        if parent.is_null() {
            break;
        }
        sibling = super::GetNextDlgGroupItem(ctx, parent, HWND::from_raw(sibling), false).to_raw();
    }
}

/// Paint a Button control into `hdc`.
// Wine: dlls/user32/button.c PB_Paint, CB_Paint, GB_Paint, OB_Paint
fn button_paint_dc(ctx: &mut Context, hwnd: u32, hdc: crate::gdi32::HDC, style: u32, action: u32) {
    let h = HWND::from_raw(hwnd);
    let (cw, ch) = controls::client(hwnd);
    let btn_type = style & BS_TYPEMASK;
    let (state, font, image) = with_button(hwnd, |b| (b.state, b.font, b.image));
    let enabled = super::IsWindowEnabled(ctx, h);
    let parent = super::GetParent(ctx, h).to_raw();
    let target = if parent != 0 { parent } else { hwnd };

    let old_font = (font != 0)
        .then(|| crate::gdi32::SelectObject(ctx, hdc, crate::gdi32::HGDIOBJ::from_raw(font)));

    let old_rgn = crate::gdi32::CreateRectRgn(ctx, 0, 0, 0, 0);
    let had_clip = !old_rgn.is_null() && crate::gdi32::GetClipRgn(ctx, hdc, old_rgn) == 1;
    let clip_rgn = crate::gdi32::CreateRectRgn(ctx, 0, 0, cw, ch);
    crate::gdi32::SelectClipRgn(ctx, hdc, clip_rgn);

    let text_format = |default_center: bool| -> u32 {
        let mut fmt = match style & BS_CENTER {
            BS_LEFT => DT_LEFT,
            BS_RIGHT => DT_RIGHT,
            BS_CENTER => DT_CENTER,
            _ if default_center => DT_CENTER,
            _ => DT_LEFT,
        };
        if style & BS_MULTILINE != 0 {
            fmt |= DT_WORDBREAK;
        } else {
            fmt |= DT_SINGLELINE;
            fmt |= match style & BS_VCENTER {
                BS_TOP => 0,
                BS_BOTTOM => DT_BOTTOM,
                _ => DT_VCENTER,
            };
        }
        fmt
    };

    if btn_type == BS_OWNERDRAW {
        super::wnd::send_message(ctx, target, WM_CTLCOLORBTN, hdc.to_raw(), hwnd);
        if parent != 0 {
            let id = controls::window_info(hwnd).2;
            let item_state = (if state & BST_FOCUS != 0 { ODS_FOCUS } else { 0 })
                | (if state & BST_PUSHED != 0 {
                    ODS_SELECTED
                } else {
                    0
                })
                | (if enabled { 0 } else { ODS_DISABLED });
            let dis = [
                ODT_BUTTON,
                id,
                0,
                action,
                item_state,
                hwnd,
                hdc.to_raw(),
                0,
                0,
                cw as u32,
                ch as u32,
                0,
            ];
            send_draw_item(ctx, parent, id, dis);
        }
    } else if matches!(btn_type, BS_PUSHBUTTON | BS_DEFPUSHBUTTON | BS_USERBUTTON)
        || (style & BS_PUSHLIKE != 0
            && matches!(
                btn_type,
                BS_CHECKBOX
                    | BS_AUTOCHECKBOX
                    | BS_RADIOBUTTON
                    | BS_3STATE
                    | BS_AUTO3STATE
                    | BS_AUTORADIOBUTTON
            ))
    {
        super::wnd::send_message(ctx, target, WM_CTLCOLORBTN, hdc.to_raw(), hwnd);
        if cw > 0 && ch > 0 {
            let mut rc = [0, 0, cw, ch];
            let face = super::GetSysColorBrush(ctx, COLOR_3DFACE);
            controls::fill(ctx, hdc, rc, face);
            if btn_type == BS_DEFPUSHBUTTON {
                draw_bevel(ctx, hdc, rc, COLOR_WINDOWFRAME, COLOR_WINDOWFRAME);
                rc = inset_rect(rc, 1);
            }
            let pushed = state & (BST_PUSHED | BST_CHECKED) != 0;
            if pushed {
                draw_bevel(ctx, hdc, rc, COLOR_3DSHADOW, COLOR_3DHILIGHT);
            } else {
                draw_bevel(ctx, hdc, rc, COLOR_3DHILIGHT, COLOR_3DDKSHADOW);
                draw_bevel(ctx, hdc, inset_rect(rc, 1), COLOR_3DLIGHT, COLOR_3DSHADOW);
            }
            if style & BS_ICON != 0 {
                crate::faked::faked!(
                    "user32",
                    "Button BS_ICON: button face drawn, icon is not drawn"
                );
            } else if style & BS_BITMAP != 0 && image != 0 {
                let mem_dc = crate::gdi32::CreateCompatibleDC(ctx, hdc);
                if !mem_dc.is_null() {
                    let (bw, bh) = controls::with_guest_bytes(ctx, &[0u8; 32], |ctx, at| {
                        if crate::gdi32::GetObjectW(ctx, crate::HANDLE::from_raw(image), 32, at)
                            != 0
                        {
                            (
                                ctx.memory.read::<i32>(at.wrapping_add(4)),
                                ctx.memory.read::<i32>(at.wrapping_add(8)),
                            )
                        } else {
                            (0, 0)
                        }
                    });
                    if bw > 0 && bh > 0 {
                        let old =
                            crate::gdi32::SelectObject(ctx, mem_dc, crate::HANDLE::from_raw(image));
                        let off = i32::from(pushed);
                        let dx = cw.saturating_sub(bw) >> 1;
                        let dy = ch.saturating_sub(bh) >> 1;
                        crate::gdi32::StretchBlt(
                            ctx,
                            hdc,
                            dx.saturating_add(off),
                            dy.saturating_add(off),
                            bw,
                            bh,
                            mem_dc,
                            0,
                            0,
                            bw,
                            bh,
                            SRCCOPY,
                        );
                        crate::gdi32::SelectObject(ctx, mem_dc, old);
                    }
                    crate::gdi32::DeleteDC(ctx, mem_dc);
                }
            } else {
                let mut tr = inset_rect(rc, 2);
                if pushed {
                    tr = [
                        tr[0].saturating_add(1),
                        tr[1].saturating_add(1),
                        tr[2].saturating_add(1),
                        tr[3].saturating_add(1),
                    ];
                }
                let col = super::GetSysColor(
                    ctx,
                    if enabled {
                        COLOR_BTNTEXT
                    } else {
                        COLOR_GRAYTEXT
                    },
                );
                let old_c = crate::gdi32::SetTextColor(ctx, hdc, col);
                let old_bk = crate::gdi32::SetBkMode(ctx, hdc, TRANSPARENT);
                draw_window_text(ctx, hdc, hwnd, tr, text_format(true));
                crate::gdi32::SetBkMode(ctx, hdc, old_bk);
                crate::gdi32::SetTextColor(ctx, hdc, old_c);
            }
            if state & BST_FOCUS != 0 {
                draw_focus_dots(ctx, hdc, inset_rect(rc, 3));
            }
        }
    } else if matches!(
        btn_type,
        BS_CHECKBOX
            | BS_AUTOCHECKBOX
            | BS_RADIOBUTTON
            | BS_3STATE
            | BS_AUTO3STATE
            | BS_AUTORADIOBUTTON
    ) {
        let mut hbrush = send_ctlcolor_static(ctx, hwnd, hdc.to_raw());
        if hbrush == 0 {
            hbrush = super::GetSysColorBrush(ctx, COLOR_3DFACE);
        }
        if cw > 0 && ch > 0 {
            controls::fill(ctx, hdc, [0, 0, cw, ch], hbrush);
            let box_sz = 13i32;
            let gap = 4i32;
            let by = ch.saturating_sub(box_sz).max(0) >> 1;
            let (rbox, rtext) = if style & BS_LEFTTEXT != 0 {
                let bx = cw.saturating_sub(box_sz).max(0);
                (
                    [bx, by, bx.saturating_add(box_sz), by.saturating_add(box_sz)],
                    [0, 0, bx.saturating_sub(gap).max(0), ch],
                )
            } else {
                (
                    [0, by, box_sz, by.saturating_add(box_sz)],
                    [box_sz.saturating_add(gap), 0, cw, ch],
                )
            };
            let bg_col = if enabled && state & BST_INDETERMINATE == 0 {
                COLOR_WINDOW
            } else {
                COLOR_3DFACE
            };
            let bg_br = super::GetSysColorBrush(ctx, bg_col);
            let mark_br = (state & (BST_CHECKED | BST_INDETERMINATE) != 0).then(|| {
                let mark_col = if enabled && state & BST_INDETERMINATE == 0 {
                    COLOR_BTNTEXT
                } else {
                    COLOR_3DSHADOW
                };
                super::GetSysColorBrush(ctx, mark_col)
            });
            if matches!(btn_type, BS_RADIOBUTTON | BS_AUTORADIOBUTTON) {
                draw_radio_indicator(ctx, hdc, rbox, bg_br, mark_br);
            } else {
                controls::fill(ctx, hdc, rbox, bg_br);
                draw_bevel(ctx, hdc, rbox, COLOR_3DSHADOW, COLOR_3DHILIGHT);
                if let Some(mark) = mark_br {
                    controls::fill(ctx, hdc, inset_rect(rbox, 3), mark);
                }
            }
            let col = super::GetSysColor(
                ctx,
                if enabled {
                    COLOR_BTNTEXT
                } else {
                    COLOR_GRAYTEXT
                },
            );
            let old_c = crate::gdi32::SetTextColor(ctx, hdc, col);
            let old_bk = crate::gdi32::SetBkMode(ctx, hdc, TRANSPARENT);
            draw_window_text(ctx, hdc, hwnd, rtext, text_format(false));
            crate::gdi32::SetBkMode(ctx, hdc, old_bk);
            crate::gdi32::SetTextColor(ctx, hdc, old_c);
            if state & BST_FOCUS != 0 {
                draw_focus_dots(ctx, hdc, rtext);
            }
        }
    } else if btn_type == BS_GROUPBOX {
        let mut hbrush = send_ctlcolor_static(ctx, hwnd, hdc.to_raw());
        if hbrush == 0 {
            hbrush = super::GetSysColorBrush(ctx, COLOR_3DFACE);
        }
        if cw > 0 && ch > 0 {
            let tm_h = crate::gdi32::dc_text_metrics(hdc).map_or(14, |tm| tm.height);
            let top = (tm_h >> 1).saturating_sub(1).max(0);
            let frame = [0, top, cw, ch];
            draw_bevel(ctx, hdc, frame, COLOR_3DSHADOW, COLOR_3DHILIGHT);
            draw_bevel(
                ctx,
                hdc,
                inset_rect(frame, 1),
                COLOR_3DHILIGHT,
                COLOR_3DSHADOW,
            );
            let label_rc = [7, 0, cw.saturating_sub(7).max(7), ch];
            let fmt = DT_LEFT | DT_SINGLELINE;
            if let Some(m) = measure_window_text(ctx, hdc, hwnd, label_rc, fmt) {
                controls::fill(
                    ctx,
                    hdc,
                    [
                        m[0].saturating_sub(1),
                        m[1],
                        m[2].saturating_add(1),
                        m[3].saturating_add(1),
                    ],
                    hbrush,
                );
                let col = super::GetSysColor(
                    ctx,
                    if enabled {
                        COLOR_BTNTEXT
                    } else {
                        COLOR_GRAYTEXT
                    },
                );
                let old_c = crate::gdi32::SetTextColor(ctx, hdc, col);
                let old_bk = crate::gdi32::SetBkMode(ctx, hdc, TRANSPARENT);
                draw_window_text(ctx, hdc, hwnd, m, fmt);
                crate::gdi32::SetBkMode(ctx, hdc, old_bk);
                crate::gdi32::SetTextColor(ctx, hdc, old_c);
            }
        }
    } else {
        crate::faked::faked!(
            "user32",
            "Button WM_PAINT: unsupported button style is not drawn"
        );
    }

    crate::gdi32::SelectClipRgn(
        ctx,
        hdc,
        if had_clip {
            old_rgn
        } else {
            crate::HANDLE::null()
        },
    );
    if !clip_rgn.is_null() {
        crate::gdi32::DeleteObject(ctx, clip_rgn);
    }
    if !old_rgn.is_null() {
        crate::gdi32::DeleteObject(ctx, old_rgn);
    }
    if let Some(old) = old_font {
        crate::gdi32::SelectObject(ctx, hdc, old);
    }
}

/// Repaint a visible button immediately (Wine: dlls/user32/button.c paint_button) and mark its
/// client area invalid so pending paint loops also observe the update.
fn button_paint_now(ctx: &mut Context, hwnd: u32, style: u32, action: u32) {
    let h = HWND::from_raw(hwnd);
    if super::IsWindowVisible(ctx, h) {
        if super::dialog_canvas::owns_control(hwnd) {
            super::dialog_canvas::dirty();
            return;
        }
        let hdc = super::GetDC(ctx, h);
        if !hdc.is_null() {
            button_paint_dc(ctx, hwnd, hdc, style, action);
            super::ReleaseDC(ctx, h, hdc);
        }
        super::InvalidateRect(ctx, h, Ptr::new(0), false);
    }
}

/// Wine: dlls/user32/button.c ButtonWndProc_common.
pub(crate) fn button_proc(
    ctx: &mut Context,
    hwnd: u32,
    msg: u32,
    w: u32,
    l: u32,
    wide: bool,
) -> u32 {
    let h = HWND::from_raw(hwnd);
    if !super::wnd::is_window(hwnd) {
        return 0;
    }
    let style = super::wnd::with_window(h, |win| win.style).unwrap_or(0);
    let btn_type = style & BS_TYPEMASK;

    // Keep modal dialog canvas push-button interaction identical to dialog_canvas::button_proc.
    if matches!(
        msg,
        WM_LBUTTONDOWN | WM_LBUTTONUP | WM_CAPTURECHANGED | WM_KEYDOWN | WM_KEYUP
    ) && let Some(r) = super::dialog_canvas::button_proc(ctx, hwnd, msg, w, l)
    {
        return r;
    }

    match msg {
        WM_GETDLGCODE => match btn_type {
            BS_USERBUTTON | BS_PUSHBUTTON => DLGC_BUTTON | DLGC_UNDEFPUSHBUTTON,
            BS_DEFPUSHBUTTON => DLGC_BUTTON | DLGC_DEFPUSHBUTTON,
            BS_RADIOBUTTON | BS_AUTORADIOBUTTON => DLGC_BUTTON | DLGC_RADIOBUTTON,
            BS_GROUPBOX => DLGC_STATIC,
            _ => DLGC_BUTTON,
        },
        WM_CREATE => {
            if btn_type == BS_USERBUTTON {
                super::wnd::with_window(h, |win| {
                    win.style = (win.style & !BS_TYPEMASK) | BS_PUSHBUTTON;
                });
            }
            with_button(hwnd, |b| b.state = 0);
            0
        }
        WM_NCDESTROY => {
            forget_button(hwnd);
            def(ctx, hwnd, msg, w, l, wide)
        }
        WM_ERASEBKGND => {
            if btn_type == BS_OWNERDRAW && w != 0 {
                let parent = super::GetParent(ctx, h).to_raw();
                let target = if parent != 0 { parent } else { hwnd };
                let mut hbrush = super::wnd::send_message(ctx, target, WM_CTLCOLORBTN, w, hwnd);
                if hbrush == 0 {
                    hbrush = super::DefWindowProcW(
                        ctx,
                        HWND::from_raw(target),
                        WM_CTLCOLORBTN.try_into(),
                        w,
                        hwnd,
                    );
                }
                let (cw, ch) = controls::client(hwnd);
                if hbrush != 0 && cw > 0 && ch > 0 {
                    controls::fill(ctx, crate::gdi32::HDC::from_raw(w), [0, 0, cw, ch], hbrush);
                }
            }
            1
        }
        WM_PAINT | WM_PRINTCLIENT => {
            if w != 0 {
                button_paint_dc(
                    ctx,
                    hwnd,
                    crate::gdi32::HDC::from_raw(w),
                    style,
                    ODA_DRAWENTIRE,
                );
            } else if super::dialog_canvas::owns_control(hwnd) {
                super::dialog_canvas::dirty();
                super::paint::forget(hwnd);
            } else {
                controls::with_guest_bytes(ctx, &[0u8; 64], |ctx, ps| {
                    let hdc = super::BeginPaint(ctx, h, Ptr::new(ps));
                    if !hdc.is_null() {
                        button_paint_dc(ctx, hwnd, hdc, style, ODA_DRAWENTIRE);
                        super::EndPaint(ctx, h, Ptr::new(ps));
                    }
                });
            }
            0
        }
        WM_ENABLE => {
            button_paint_now(ctx, hwnd, style, ODA_DRAWENTIRE);
            0
        }
        WM_SETTEXT => {
            let r = def(ctx, hwnd, msg, w, l, wide);
            if btn_type == BS_GROUPBOX {
                super::InvalidateRect(ctx, h, Ptr::new(0), true);
            } else {
                button_paint_now(ctx, hwnd, style, ODA_DRAWENTIRE);
            }
            r
        }
        WM_SETFONT => {
            with_button(hwnd, |b| b.font = w);
            if l != 0 {
                super::InvalidateRect(ctx, h, Ptr::new(0), true);
            }
            0
        }
        WM_GETFONT => with_button(hwnd, |b| b.font),
        WM_SETFOCUS => {
            let st = with_button(hwnd, |b| {
                b.state |= BST_FOCUS;
                b.state
            });
            button_paint_now(ctx, hwnd, style, ODA_FOCUS);
            if style & BS_NOTIFY != 0 {
                controls::notify(ctx, hwnd, BN_SETFOCUS);
            }
            if (btn_type == BS_RADIOBUTTON || btn_type == BS_AUTORADIOBUTTON)
                && (st & (BST_CHECKED | BUTTON_BTNPRESSED)) == 0
            {
                controls::notify(ctx, hwnd, BN_CLICKED);
            }
            0
        }
        WM_KILLFOCUS => {
            let st = with_button(hwnd, |b| {
                let prev = b.state;
                b.state &= !BST_FOCUS;
                prev
            });
            button_paint_now(ctx, hwnd, style, ODA_FOCUS);
            if (st & BUTTON_BTNPRESSED != 0) && super::GetCapture(ctx).to_raw() == hwnd {
                super::ReleaseCapture(ctx);
            }
            if style & BS_NOTIFY != 0 {
                controls::notify(ctx, hwnd, BN_KILLFOCUS);
            }
            super::InvalidateRect(ctx, h, Ptr::new(0), false);
            0
        }
        WM_MOUSEMOVE => {
            if (w & MK_LBUTTON != 0) && super::GetCapture(ctx).to_raw() == hwnd {
                let (cw, ch) = controls::client(hwnd);
                let x = (l & 0xffff) as u16 as i16 as i32;
                let y = (l >> 16) as u16 as i16 as i32;
                let inside = x >= 0 && y >= 0 && x < cw && y < ch;
                super::wnd::send_message(ctx, hwnd, BM_SETSTATE, u32::from(inside), 0);
            }
            0
        }
        WM_LBUTTONDBLCLK => {
            if style & BS_NOTIFY != 0
                || matches!(btn_type, BS_RADIOBUTTON | BS_USERBUTTON | BS_OWNERDRAW)
            {
                controls::notify(ctx, hwnd, BN_DOUBLECLICKED);
                return 0;
            }
            super::SetCapture(ctx, h);
            with_button(hwnd, |b| b.state |= BUTTON_BTNPRESSED);
            super::SetFocus(ctx, h);
            super::wnd::send_message(ctx, hwnd, BM_SETSTATE, 1, 0);
            0
        }
        WM_LBUTTONDOWN => {
            super::SetCapture(ctx, h);
            with_button(hwnd, |b| b.state |= BUTTON_BTNPRESSED);
            super::SetFocus(ctx, h);
            super::wnd::send_message(ctx, hwnd, BM_SETSTATE, 1, 0);
            0
        }
        WM_KEYDOWN => {
            if w == VK_SPACE {
                super::SetCapture(ctx, h);
                super::wnd::send_message(ctx, hwnd, BM_SETSTATE, 1, 0);
                with_button(hwnd, |b| b.state |= BUTTON_BTNPRESSED);
            }
            0
        }
        WM_KEYUP | WM_LBUTTONUP => {
            if msg == WM_KEYUP && w != VK_SPACE {
                return 0;
            }
            let prev = with_button(hwnd, |b| {
                let st = b.state;
                if st & BUTTON_BTNPRESSED != 0 {
                    b.state = st & BUTTON_NSTATES;
                }
                st
            });
            if prev & BUTTON_BTNPRESSED == 0 {
                return 0;
            }
            if prev & BST_PUSHED == 0 {
                super::ReleaseCapture(ctx);
                return 0;
            }
            super::wnd::send_message(ctx, hwnd, BM_SETSTATE, 0, 0);
            let (cw, ch) = controls::client(hwnd);
            let x = (l & 0xffff) as u16 as i16 as i32;
            let y = (l >> 16) as u16 as i16 as i32;
            let inside = msg == WM_KEYUP || (x >= 0 && y >= 0 && x < cw && y < ch);
            if inside {
                let st = with_button(hwnd, |b| b.state);
                match btn_type {
                    BS_AUTOCHECKBOX => {
                        super::wnd::send_message(
                            ctx,
                            hwnd,
                            BM_SETCHECK,
                            u32::from(st & BST_CHECKED == 0),
                            0,
                        );
                    }
                    BS_AUTORADIOBUTTON => {
                        check_auto_radio_button(ctx, hwnd);
                    }
                    BS_AUTO3STATE => {
                        let next = if st & BST_INDETERMINATE != 0 {
                            0
                        } else {
                            (st & 3).wrapping_add(1)
                        };
                        super::wnd::send_message(ctx, hwnd, BM_SETCHECK, next, 0);
                    }
                    _ => {}
                }
                super::ReleaseCapture(ctx);
                controls::notify(ctx, hwnd, BN_CLICKED);
            } else {
                super::ReleaseCapture(ctx);
            }
            0
        }
        WM_CAPTURECHANGED => {
            if l != hwnd {
                let pushed = with_button(hwnd, |b| {
                    if b.state & BUTTON_BTNPRESSED != 0 {
                        b.state &= BUTTON_NSTATES;
                        b.state & BST_PUSHED != 0
                    } else {
                        false
                    }
                });
                if pushed {
                    super::wnd::send_message(ctx, hwnd, BM_SETSTATE, 0, 0);
                }
            }
            0
        }
        BM_SETSTYLE => {
            let new_type = w & BS_TYPEMASK;
            super::wnd::with_window(h, |win| {
                win.style = (win.style & !BS_TYPEMASK) | new_type;
            });
            if l != 0 {
                super::InvalidateRect(ctx, h, Ptr::new(0), true);
            }
            0
        }
        BM_CLICK => {
            super::wnd::send_message(ctx, hwnd, WM_LBUTTONDOWN, 0, 0);
            super::wnd::send_message(ctx, hwnd, WM_LBUTTONUP, 0, 0);
            0
        }
        BM_SETIMAGE => {
            match style & (BS_BITMAP | BS_ICON) {
                BS_BITMAP if w == IMAGE_BITMAP => {}
                BS_ICON if w == IMAGE_ICON => {}
                _ => return 0,
            }
            let old = with_button(hwnd, |b| std::mem::replace(&mut b.image, l));
            super::InvalidateRect(ctx, h, Ptr::new(0), false);
            old
        }
        BM_GETIMAGE => with_button(hwnd, |b| b.image),
        BM_GETCHECK => with_button(hwnd, |b| b.state & 3),
        BM_SETCHECK => {
            let max = max_check_state(btn_type);
            let val = w.min(max);
            if btn_type == BS_RADIOBUTTON || btn_type == BS_AUTORADIOBUTTON {
                super::wnd::with_window(h, |win| {
                    if val != 0 {
                        win.style |= WS_TABSTOP;
                    } else {
                        win.style &= !WS_TABSTOP;
                    }
                });
            }
            let changed = with_button(hwnd, |b| {
                let prev = b.state & 3;
                b.state = (b.state & !3) | val;
                prev != val
            });
            if changed {
                button_paint_now(ctx, hwnd, style, ODA_SELECT);
            }
            0
        }
        BM_GETSTATE => with_button(hwnd, |b| b.state),
        BM_SETSTATE => {
            let changed = with_button(hwnd, |b| {
                let was = b.state & BST_PUSHED != 0;
                if w != 0 {
                    b.state |= BST_PUSHED;
                } else {
                    b.state &= !BST_PUSHED;
                }
                was != (w != 0)
            });
            if changed {
                button_paint_now(ctx, hwnd, style, ODA_SELECT);
            }
            0
        }
        WM_NCHITTEST => {
            if btn_type == BS_GROUPBOX {
                HTTRANSPARENT
            } else {
                def(ctx, hwnd, msg, w, l, wide)
            }
        }
        WM_SYSCOLORCHANGE => {
            super::InvalidateRect(ctx, h, Ptr::new(0), true);
            0
        }
        _ => def(ctx, hwnd, msg, w, l, wide),
    }
}

/// Silence unused constant warnings if not all DLGC flags are referenced.
const _: u32 = DLGC_WANTARROWS | SWP_NOSIZE;

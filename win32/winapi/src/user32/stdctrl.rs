//! Builtin Static and Button window procedures (Wine: dlls/user32/static.c StaticWndProc_common,
//! dlls/user32/button.c ButtonWndProc_common).
// provenance-file: wine-informed dlls/user32/static.c, dlls/user32/button.c

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

/// Call the underlying `DefWindowProcA/W` directly (bypassing `maybe_dispatch`) so nested
/// messages dispatched while `DefWindowProc` runs (e.g. `WM_CLOSE` -> `DestroyWindow` ->
/// `WM_NCDESTROY`) still route through `static_proc`/`button_proc` without leaking state.
fn def(ctx: &mut Context, hwnd: u32, msg: u32, w: u32, l: u32, wide: bool) -> u32 {
    let h = HWND::from_raw(hwnd);
    if wide {
        super::window::def_window_proc_w_inner(ctx, h, msg.try_into(), w, l)
    } else {
        super::window::def_window_proc_a_inner(ctx, h, msg.try_into(), w, l)
    }
}

/// Dispatch `DefWindowProcA/W` to `static_proc` or `button_proc` when `hwnd` is a builtin
/// `"Static"` or `"Button"` window (keeping the class's `lpfnWndProc` at the guest-callable
/// `DefWindowProc` address so direct guest calls and subclassing work without reserved thunks).
pub(crate) fn maybe_dispatch(
    ctx: &mut Context,
    hwnd: u32,
    msg: u32,
    w: u32,
    l: u32,
    wide: bool,
) -> Option<u32> {
    let class = super::wnd::class_name_of(hwnd)?;
    if class.eq_ignore_ascii_case("static") {
        return Some(static_proc(ctx, hwnd, msg, w, l, wide));
    }
    if class.eq_ignore_ascii_case("button") {
        return Some(button_proc(ctx, hwnd, msg, w, l, wide));
    }
    None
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
const WM_LBUTTONDOWN: u32 = 0x0201;
const WM_LBUTTONUP: u32 = 0x0202;
const WM_LBUTTONDBLCLK: u32 = 0x0203;
const WM_CAPTURECHANGED: u32 = 0x0215;
const WM_PRINTCLIENT: u32 = 0x0318;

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
const SS_SIMPLE: u32 = 0x0b;
const SS_LEFTNOWORDWRAP: u32 = 0x0c;
const SS_OWNERDRAW: u32 = 0x0d;
const SS_BITMAP: u32 = 0x0e;
const SS_ENHMETAFILE: u32 = 0x0f;
const SS_ETCHEDHORZ: u32 = 0x10;
const SS_ETCHEDVERT: u32 = 0x11;
const SS_TYPEMASK: u32 = 0x1f;
const SS_NOTIFY: u32 = 0x0100;
const SS_CENTERIMAGE: u32 = 0x0200;
const SS_REALSIZECONTROL: u32 = 0x0040;
const SS_REALSIZEIMAGE: u32 = 0x0800;
const SS_SUNKEN: u32 = 0x1000;

const STN_CLICKED: u32 = 0;
const STN_DBLCLK: u32 = 1;
const STN_ENABLE: u32 = 2;
const STN_DISABLE: u32 = 3;

const WS_EX_STATICEDGE: u32 = 0x0002_0000;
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

/// Wine: dlls/user32/static.c STATIC_TryPaintFcn.
fn static_try_paint(ctx: &mut Context, hwnd: u32, full_style: u32) {
    if !super::IsWindowVisible(ctx, HWND::from_raw(hwnd)) {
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
    let style = full_style & SS_TYPEMASK;
    if has_text_style(full_style) && style != SS_OWNERDRAW && hbrush != 0 && cw > 0 && ch > 0 {
        controls::fill(ctx, hdc, [0, 0, cw, ch], hbrush);
    } else if style == SS_BITMAP {
        let _ = hbrush;
    }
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
        let (bw, bh) = controls::with_guest_bytes(ctx, &[0u8; 24], |ctx, at| {
            if crate::gdi32::GetObjectW(ctx, crate::HANDLE::from_raw(hbmp), 24, at) != 0 {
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
                if has_text_style(full_style)
                    && style != SS_OWNERDRAW
                    && hbrush != 0
                    && cw > 0
                    && ch > 0
                {
                    controls::fill(ctx, hdc, [0, 0, cw, ch], hbrush);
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
                if !hrgn.is_null() {
                    crate::gdi32::DeleteObject(ctx, hrgn);
                }
                if !old_rgn.is_null() {
                    crate::gdi32::DeleteObject(ctx, old_rgn);
                }
            } else {
                controls::with_guest_bytes(ctx, &[0u8; 64], |ctx, ps| {
                    let hdc = super::BeginPaint(ctx, h, Ptr::new(ps));
                    if !hdc.is_null() {
                        let hrgn = crate::gdi32::CreateRectRgn(ctx, 0, 0, cw, ch);
                        crate::gdi32::SelectClipRgn(ctx, hdc, hrgn);
                        let hbrush = send_ctlcolor_static(ctx, hwnd, hdc.to_raw());
                        if has_text_style(full_style)
                            && style != SS_OWNERDRAW
                            && hbrush != 0
                            && cw > 0
                            && ch > 0
                        {
                            controls::fill(ctx, hdc, [0, 0, cw, ch], hbrush);
                        }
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
                let Some(hinst_b) = crate::guest::user_bytes(&ctx.memory, l.wrapping_add(4), 4)
                    .and_then(|b| <[u8; 4]>::try_from(b).ok())
                else {
                    crate::guest::bad_pointer("StaticWndProc WM_NCCREATE", l);
                    return 0;
                };
                let Some(name_b) = crate::guest::user_bytes(&ctx.memory, l.wrapping_add(36), 4)
                    .and_then(|b| <[u8; 4]>::try_from(b).ok())
                else {
                    crate::guest::bad_pointer("StaticWndProc WM_NCCREATE", l);
                    return 0;
                };
                let hinstance = u32::from_le_bytes(hinst_b);
                let raw_name = u32::from_le_bytes(name_b);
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
            if w == 0 {
                controls::with_guest_bytes(ctx, &[0u8; 64], |ctx, ps| {
                    let hdc = super::BeginPaint(ctx, h, Ptr::new(ps));
                    if !hdc.is_null() {
                        super::EndPaint(ctx, h, Ptr::new(ps));
                    }
                });
            }
            0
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
            if (st & BUTTON_BTNPRESSED != 0) && super::GetCapture(ctx).to_raw() == hwnd {
                super::ReleaseCapture(ctx);
            }
            if style & BS_NOTIFY != 0 {
                controls::notify(ctx, hwnd, BN_KILLFOCUS);
            }
            super::InvalidateRect(ctx, h, Ptr::new(0), false);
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
            with_button(hwnd, |b| {
                b.state = (b.state & !3) | val;
            });
            0
        }
        BM_GETSTATE => with_button(hwnd, |b| b.state),
        BM_SETSTATE => {
            with_button(hwnd, |b| {
                if w != 0 {
                    b.state |= BST_PUSHED;
                } else {
                    b.state &= !BST_PUSHED;
                }
            });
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

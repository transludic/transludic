// provenance: clean (the recorded rows of ticket 3625, probe doom30.c)
//! DrawStateA: a text, icon, bitmap or the program's own drawing, as it is or in the disabled,
//! one-colour or dithered look. For those looks the object is first drawn into a monochrome
//! bitmap; what is not white there (the "ink") is then painted onto the program's DC.

#![allow(non_snake_case)]

use runtime::Context;

use crate::Uptr;
use crate::gdi32::{self, COLORREF, HDC};
use crate::{HANDLE, POINT};

const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_INVALID_PARAMETER: u32 = 87;

const DST_COMPLEX: u32 = 0;
const DST_TEXT: u32 = 1;
const DST_PREFIXTEXT: u32 = 2;
const DST_ICON: u32 = 3;
const DST_BITMAP: u32 = 4;
const DSS_UNION: u32 = 0x10;
const DSS_DISABLED: u32 = 0x20;
const DSS_DEFAULT: u32 = 0x40;
const DSS_MONO: u32 = 0x80;
const DSS_HIDEPREFIX: u32 = 0x200;
const DSS_PREFIXONLY: u32 = 0x400;
const DSS_RIGHT: u32 = 0x8000;

const DT_NOCLIP: u32 = 0x100;
const DT_CALCRECT: u32 = 0x400;
const DT_NOPREFIX: u32 = 0x800;
const DT_HIDEPREFIX: u32 = 0x10_0000;
const DT_PREFIXONLY: u32 = 0x20_0000;

const SRCCOPY: u32 = 0x00cc_0020;
const WHITENESS: u32 = 0x00ff_0062;
const DI_NORMAL: u32 = 3;
const R2_COPYPEN: u32 = 13;
const COLOR_BTNSHADOW: i32 = 16;
const COLOR_BTNHIGHLIGHT: i32 = 20;
/// The largest monochrome picture we build.
const MAX_SIDE: i32 = 4096;

/// What is to be drawn.
#[derive(Clone, Copy)]
enum Object {
    Complex { f: u32, data: u64, wdata: u64 },
    Text { at: u32, len: i32, format: u32 },
    Icon(u32),
    Bitmap(HANDLE),
}

/// Draws a text (DST_TEXT, DST_PREFIXTEXT), icon, bitmap or, through the program's callback,
/// anything (DST_COMPLEX), normally or with DSS_DISABLED, DSS_MONO or DSS_UNION. The result is
/// the callback's, a text's height, or TRUE; in those three looks a text gives TRUE too, nothing
/// is painted after a failure, and without a DC the callback isn't called. An icon has its own
/// size. DSS_UNION, alone or with the others, keeps every other pixel.
///
/// Windows dithers colours that are neither black nor white on their way into the monochrome
/// picture; our monochrome drawing doesn't, so those looks of a coloured DST_COMPLEX object
/// have more ink than the recording's.
///
/// Wine: the recorded rows "DrawState ...".
#[win32_derive::dllexport(nolock)]
pub fn DrawStateA(
    ctx: &mut Context,
    hdc: HDC,
    hbrFore: HANDLE,
    lpOutputFunc: u32,
    lData: Uptr,
    wData: Uptr,
    x: i32,
    y: i32,
    cx: i32,
    cy: i32,
    uFlags: u32,
) -> u32 {
    let object = match uFlags & 0xf {
        DST_COMPLEX => Object::Complex {
            f: lpOutputFunc,
            data: lData.0,
            wdata: wData.0,
        },
        kind @ (DST_TEXT | DST_PREFIXTEXT) => {
            let Some(at) = u32::try_from(lData.0).ok().filter(|&a| a != 0) else {
                return 0;
            };
            let mut len = wData.low() as i32;
            if len <= 0 {
                let Some(text) = crate::guest::cstr(&ctx.memory, at) else {
                    crate::guest::bad_pointer("DrawStateA", at);
                    return 0;
                };
                len = i32::try_from(text.len()).unwrap_or(i32::MAX);
            }
            if len == 0 {
                crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
                return 0;
            }
            let mut format = DT_NOCLIP;
            if kind == DST_TEXT {
                format |= DT_NOPREFIX;
            }
            if uFlags & DSS_HIDEPREFIX != 0 {
                format |= DT_HIDEPREFIX;
            }
            if uFlags & DSS_PREFIXONLY != 0 {
                format |= DT_PREFIXONLY;
            }
            Object::Text { at, len, format }
        }
        DST_ICON => Object::Icon(lData.low()),
        DST_BITMAP => Object::Bitmap(HANDLE::from_raw(lData.low())),
        _ => return 0,
    };
    if uFlags & (DSS_DEFAULT | DSS_RIGHT) != 0 {
        crate::faked::faked!(kind: "flag", "user32", "DrawStateA: DSS_DEFAULT and DSS_RIGHT are ignored");
    }
    if let Object::Complex { f: 0, .. } = object {
        return 0;
    }
    let org = gdi32::lock().dcs.get(hdc).map(|dc| dc.mapping.vport_org);
    let special = uFlags & (DSS_DISABLED | DSS_MONO | DSS_UNION) != 0;
    let Some(origin) = org else {
        // In its own look a callback is still called, with no DC; the error is set after it.
        let result = match object {
            _ if special => 0,
            Object::Complex { f, data, wdata } => complex(ctx, f, HDC::null(), data, wdata, cx, cy),
            _ => 0,
        };
        crate::kernel32::set_last_error(ERROR_INVALID_HANDLE);
        return result;
    };
    let (w, h) = match object {
        Object::Complex { .. } => (cx, cy),
        Object::Text { at, len, format } => {
            if cx > 0 && cy > 0 {
                (cx, cy)
            } else {
                let (tw, th) = measure(ctx, hdc, at, len, format);
                (if cx > 0 { cx } else { tw }, if cy > 0 { cy } else { th })
            }
        }
        // Its own size, whatever cx and cy say.
        Object::Icon(icon) => match super::cursoricon::icon_size(icon) {
            Some(size) => size,
            None => return 0,
        },
        Object::Bitmap(bitmap) => {
            let Some((bw, bh)) = bitmap_size(bitmap) else {
                return 0;
            };
            (if cx > 0 { cx } else { bw }, if cy > 0 { cy } else { bh })
        }
    };
    if !special {
        return match object {
            Object::Complex { f, data, wdata } => {
                if w <= 0 || h <= 0 {
                    return 0;
                }
                gdi32::SetViewportOrgEx(
                    ctx,
                    hdc,
                    origin.0.saturating_add(x),
                    origin.1.saturating_add(y),
                    0,
                );
                let result = complex(ctx, f, hdc, data, wdata, w, h);
                gdi32::SetViewportOrgEx(ctx, hdc, origin.0, origin.1, 0);
                result
            }
            Object::Text { at, len, format } => draw_text(ctx, hdc, at, len, (x, y, w, h), format),
            Object::Icon(icon) => u32::from(crate::user32::DrawIconEx(
                ctx, hdc, x, y, icon, w, h, 0, 0, DI_NORMAL,
            )),
            Object::Bitmap(bitmap) => u32::from(with_bitmap(ctx, hdc, bitmap, |ctx, source| {
                gdi32::BitBlt(ctx, hdc, x, y, w, h, source, 0, 0, SRCCOPY)
            })),
        };
    }

    // The monochrome picture.
    if let Object::Complex { .. } = object {
        crate::faked::faked!(
            kind: "differs",
            "user32",
            "DrawStateA: the program's drawing isn't dithered into the monochrome picture"
        );
    }
    if w <= 0 || h <= 0 {
        return 0;
    }
    if w > MAX_SIDE || h > MAX_SIDE {
        crate::faked::faked!(
            kind: "refuses",
            "user32",
            "DrawStateA: a disabled, mono or union picture over 4096 pixels a side isn't drawn"
        );
        return 0;
    }
    let font = gdi32::lock().dcs.get(hdc).map(|dc| dc.font);
    let mono = gdi32::CreateCompatibleDC(ctx, HDC::null());
    let bits = gdi32::CreateBitmap(ctx, w, h, 1, 1, 0);
    let old = gdi32::SelectObject(ctx, mono, bits);
    gdi32::PatBlt(ctx, mono, 0, 0, w, h, WHITENESS);
    let result = match object {
        Object::Complex { f, data, wdata } => complex(ctx, f, mono, data, wdata, w, h),
        Object::Text { at, len, format } => {
            if let Some(font) = font.filter(|f| !f.is_null()) {
                gdi32::SelectObject(ctx, mono, font);
            }
            draw_text(ctx, mono, at, len, (0, 0, w, h), format)
        }
        Object::Icon(icon) => u32::from(crate::user32::DrawIconEx(
            ctx, mono, 0, 0, icon, w, h, 0, 0, DI_NORMAL,
        )),
        Object::Bitmap(bitmap) => u32::from(with_bitmap(ctx, mono, bitmap, |ctx, source| {
            gdi32::BitBlt(ctx, mono, 0, 0, w, h, source, 0, 0, SRCCOPY)
        })),
    };
    let mut ink = ink_runs(ctx, mono, w, h);
    gdi32::SelectObject(ctx, mono, old);
    gdi32::DeleteObject(ctx, bits);
    gdi32::DeleteDC(ctx, mono);
    // Nothing is painted when the drawing failed.
    if result == 0 {
        return 0;
    }
    // A text gives TRUE here, not its height.
    let result = 1;

    let Some(at) = gdi32::lock()
        .dcs
        .get(hdc)
        .map(|dc| dc.mapping.lp_to_dp(POINT { x, y }))
    else {
        return result;
    };
    if uFlags & DSS_UNION != 0 {
        ink = dithered(&ink, (at.x, at.y));
    }
    if uFlags & DSS_DISABLED != 0 {
        // The highlight one pixel right and down, the shadow over it.
        for (color, shift) in [(COLOR_BTNHIGHLIGHT, 1), (COLOR_BTNSHADOW, 0)] {
            let c = crate::user32::GetSysColor(ctx, color);
            let rgb = COLORREF::from_rgb(c as u8, (c >> 8) as u8, (c >> 16) as u8);
            let brush = gdi32::CreateSolidBrush(ctx, rgb);
            let origin = (at.x.saturating_add(shift), at.y.saturating_add(shift));
            paint(ctx, hdc, &ink, origin, |_, _| brush);
            gdi32::DeleteObject(ctx, brush);
        }
    } else if uFlags & DSS_MONO != 0 && !hbrFore.is_null() {
        paint(ctx, hdc, &ink, (at.x, at.y), |_, _| hbrFore);
    } else {
        let black = gdi32::CreateSolidBrush(ctx, COLORREF::from_rgb(0, 0, 0));
        paint(ctx, hdc, &ink, (at.x, at.y), |_, _| black);
        gdi32::DeleteObject(ctx, black);
    }
    result
}

/// The program's DRAWSTATEPROC(hdc, lData, wData, cx, cy).
fn complex(ctx: &mut Context, f: u32, hdc: HDC, data: u64, wdata: u64, cx: i32, cy: i32) -> u32 {
    if f == 0 {
        return 0;
    }
    let Some(f) = ctx.try_indirect32(f) else {
        return 0;
    };
    #[cfg(feature = "x64")]
    if ctx.cpu.long_mode() {
        let args = [
            u64::from(hdc.to_raw()),
            data,
            wdata,
            u64::from(cx as u32),
            u64::from(cy as u32),
        ];
        ctx.call_x64(f, &args);
        return u32::from(ctx.cpu64.regs.rax as u32 != 0);
    }
    let args = [
        hdc.to_raw(),
        data as u32,
        wdata as u32,
        cx as u32,
        cy as u32,
    ];
    u32::from(ctx.call_guest(f, &args) != 0)
}

/// Where a RECT of ours for DrawTextA goes: below the program's stack pointer.
fn scratch_rect(ctx: &mut Context, (x, y, w, h): (i32, i32, i32, i32)) -> Option<u32> {
    #[cfg(feature = "x64")]
    let top = if ctx.cpu.long_mode() {
        u32::try_from(ctx.cpu64.regs.rsp).ok()?
    } else {
        ctx.cpu.regs.esp
    };
    #[cfg(not(feature = "x64"))]
    let top = ctx.cpu.regs.esp;
    let at = top.checked_sub(64)? & !15;
    let rect = [x, y, x.saturating_add(w), y.saturating_add(h)];
    for (i, v) in (0u32..).zip(rect) {
        if !crate::guest::write_bytes(&mut ctx.memory, at + 4 * i, &v.to_le_bytes()) {
            return None;
        }
    }
    Some(at)
}

/// DrawTextA in the rectangle (x, y, width, height); the text's height.
fn draw_text(
    ctx: &mut Context,
    hdc: HDC,
    at: u32,
    len: i32,
    rect: (i32, i32, i32, i32),
    format: u32,
) -> u32 {
    let Some(r) = scratch_rect(ctx, rect) else {
        return 0;
    };
    u32::try_from(crate::user32::DrawTextA(ctx, hdc, at, len, r, format)).unwrap_or(0)
}

/// The text's width and height in `hdc`'s font.
fn measure(ctx: &mut Context, hdc: HDC, at: u32, len: i32, format: u32) -> (i32, i32) {
    let Some(r) = scratch_rect(ctx, (0, 0, 0, 0)) else {
        return (0, 0);
    };
    let height = crate::user32::DrawTextA(ctx, hdc, at, len, r, format | DT_CALCRECT);
    (ctx.memory.read::<i32>(r + 8), height)
}

fn bitmap_size(bitmap: HANDLE) -> Option<(i32, i32)> {
    match gdi32::lock().objects.get(bitmap) {
        Some(gdi32::Object::Bitmap(b)) => {
            Some((i32::try_from(b.width).ok()?, i32::try_from(b.height).ok()?))
        }
        _ => None,
    }
}

/// Runs `draw` with a memory DC that has `bitmap` selected.
fn with_bitmap(
    ctx: &mut Context,
    hdc: HDC,
    bitmap: HANDLE,
    draw: impl FnOnce(&mut Context, HDC) -> bool,
) -> bool {
    let source = gdi32::CreateCompatibleDC(ctx, hdc);
    let old = gdi32::SelectObject(ctx, source, bitmap);
    let ok = !old.is_null() && draw(ctx, source);
    if !old.is_null() {
        gdi32::SelectObject(ctx, source, old);
    }
    gdi32::DeleteDC(ctx, source);
    ok
}

/// The runs (row, first column, one past the last) of pixels of `mono` that aren't white.
fn ink_runs(ctx: &mut Context, mono: HDC, w: i32, h: i32) -> Vec<(i32, i32, i32)> {
    let mut runs = Vec::new();
    for y in 0..h {
        let mut start = None;
        for x in 0..=w {
            let ink = x < w && gdi32::GetPixel(ctx, mono, x, y) == 0;
            match (ink, start) {
                (true, None) => start = Some(x),
                (false, Some(s)) => {
                    runs.push((y, s, x));
                    start = None;
                }
                _ => {}
            }
        }
    }
    runs
}

/// DSS_UNION's dither: of the ink drawn at `origin`, the pixels whose device x + y is odd; the
/// others keep the background.
fn dithered(runs: &[(i32, i32, i32)], origin: (i32, i32)) -> Vec<(i32, i32, i32)> {
    let odd = |x: i32, y: i32| {
        x.wrapping_add(origin.0)
            .wrapping_add(y)
            .wrapping_add(origin.1)
            & 1
            != 0
    };
    runs.iter()
        .flat_map(|&(y, from, to)| {
            (from..to)
                .filter(move |&x| odd(x, y))
                .map(move |x| (y, x, x.saturating_add(1)))
        })
        .collect()
}

/// Paints the runs at device `origin`, each pixel with the brush `brush` picks for its place.
fn paint(
    ctx: &mut Context,
    hdc: HDC,
    runs: &[(i32, i32, i32)],
    origin: (i32, i32),
    brush: impl Fn(i32, i32) -> HANDLE,
) {
    for &(row, from, to) in runs {
        let y = origin.1.saturating_add(row);
        let mut x = origin.0.saturating_add(from);
        let end = origin.0.saturating_add(to);
        while x < end {
            let b = brush(x, y);
            let mut next = x + 1;
            while next < end && brush(next, y) == b {
                next += 1;
            }
            gdi32::fill::fill_rect_with(
                &mut ctx.memory,
                hdc,
                b,
                (x, y, next, y.saturating_add(1)),
                R2_COPYPEN,
            );
            x = next;
        }
    }
}

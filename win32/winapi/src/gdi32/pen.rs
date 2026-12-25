// SPDX-License-Identifier: LGPL-2.1-or-later
//! Pens' logical descriptions, ported from Wine (contained here so it can be replaced as a
//! unit): create_pen's LOGPEN rules (PS_NULL is width 1 colour 0, the width's absolute value),
//! NtGdiExtCreatePen's validation of extended pens, and PEN_GetObject's LOGPEN / EXTLOGPEN
//! answers. Drawing still uses only the pen's colour (dc.rs LineTo; faked! where a pen is made).
//! dlls/win32u/pen.c create_pen, NtGdiCreatePen, NtGdiExtCreatePen, PEN_GetObject;
//! dlls/gdi32/objects.c CreatePenIndirect, ExtCreatePen; dlls/win32u/brush.c
//! store_brush_pattern (the LOGBRUSH rules). Copyright the Wine project authors;
//! LGPL-2.1-or-later.
// provenance-file: wine-port dlls/win32u/pen.c create_pen, NtGdiCreatePen, NtGdiExtCreatePen, PEN_GetObject; dlls/gdi32/objects.c CreatePenIndirect, ExtCreatePen; dlls/win32u/brush.c store_brush_pattern (LGPL-2.1-or-later)

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use runtime::Context;

use super::object::{Object, Pen};
use crate::gdi32::{self, COLORREF, HGDIOBJ, HPEN};

const ERROR_INVALID_PARAMETER: u32 = 87;

pub(crate) const PS_SOLID: u32 = 0;
pub(crate) const PS_NULL: u32 = 5;
const PS_INSIDEFRAME: u32 = 6;
const PS_USERSTYLE: u32 = 7;
pub(crate) const PS_ALTERNATE: u32 = 8;
pub(crate) const PS_STYLE_MASK: u32 = 0x0000_000f;
const PS_TYPE_MASK: u32 = 0x000f_0000;
const PS_GEOMETRIC: u32 = 0x0001_0000;

const BS_SOLID: u32 = 0;
const BS_NULL: u32 = 1;
const BS_HATCHED: u32 = 2;
const BS_PATTERN: u32 = 3;
const BS_DIBPATTERN: u32 = 5;
const BS_DIBPATTERNPT: u32 = 6;
const BS_PATTERN8X8: u32 = 7;
const HS_DIAGCROSS: u32 = 5;
const HS_API_MAX: u32 = 12;

/// sizeof(LOGPEN): lopnStyle, lopnWidth (POINT), lopnColor.
pub(crate) const LOGPEN_SIZE: u32 = 16;
/// offsetof(EXTLOGPEN, elpStyleEntry) on a 32-bit guest: elpPenStyle, elpWidth, elpBrushStyle,
/// elpColor, elpHatch (ULONG_PTR, 4 bytes), elpNumEntries.
const EXTLOGPEN_HEAD: u32 = 24;
/// sizeof(EXTLOGPEN): the head and one style entry.
const EXTLOGPEN_SIZE: u32 = EXTLOGPEN_HEAD + 4;

/// A pen's EXTLOGPEN, as Wine's PENOBJ keeps it (`ext`: made by ExtCreatePen, OBJ_EXTPEN).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PenLog {
    pub style: u32,
    pub width: u32,
    pub brush_style: u32,
    pub color: u32,
    pub hatch: u32,
    pub entries: Vec<u32>,
    pub ext: bool,
}

impl PenLog {
    /// Wine: create_pen's logpen (the caller has checked the style).
    fn cosmetic(style: u32, width: i32, color: COLORREF) -> Self {
        let (width, color) = if style == PS_NULL {
            (1, 0)
        } else {
            (width.unsigned_abs(), color.0)
        };
        PenLog {
            style,
            width,
            brush_style: BS_SOLID,
            color,
            hatch: 0,
            entries: Vec::new(),
            ext: false,
        }
    }
}

/// Each pen's EXTLOGPEN by handle (stock pens' too); a pen without one is a solid cosmetic pen
/// of width 0 in its colour.
static LOGPENS: Mutex<BTreeMap<u32, PenLog>> = Mutex::new(BTreeMap::new());

fn logpens() -> MutexGuard<'static, BTreeMap<u32, PenLog>> {
    LOGPENS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Forgets a deleted object's EXTLOGPEN (DeleteObject).
pub(crate) fn forget_logpen(h: HGDIOBJ) {
    logpens().remove(&h.to_raw());
}

fn add_pen(log: PenLog) -> HPEN {
    let h = gdi32::lock()
        .objects
        .add(Object::Pen(Pen(COLORREF(log.color))));
    if !h.is_null() {
        logpens().insert(h.to_raw(), log);
    }
    h
}

/// Wine: dlls/win32u/pen.c create_pen, for a style CreatePen has already mapped into
/// PS_SOLID..PS_INSIDEFRAME (PS_NULL included: the stock NULL_PEN is made this way).
pub(crate) fn create_pen(style: u32, width: i32, color: COLORREF) -> HPEN {
    add_pen(PenLog::cosmetic(style, width, color))
}

/// Records a stock pen's EXTLOGPEN (Wine: dlls/win32u/gdiobj.c init_gdi_objects makes them with
/// create_pen).
pub(crate) fn note_stock_pen(h: HGDIOBJ, style: u32, color: COLORREF) {
    if !h.is_null() {
        logpens().insert(h.to_raw(), PenLog::cosmetic(style, 0, color));
    }
}

/// `h`'s EXTLOGPEN, if `h` is a pen.
pub(crate) fn logpen_of(h: HGDIOBJ) -> Option<PenLog> {
    let color = match gdi32::lock().objects.get(h) {
        Some(Object::Pen(Pen(color))) => *color,
        _ => return None,
    };
    Some(
        logpens()
            .get(&h.to_raw())
            .cloned()
            .unwrap_or_else(|| PenLog::cosmetic(PS_SOLID, 0, color)),
    )
}

/// Whether `h` is an extended pen (GetObjectType's OBJ_EXTPEN).
pub(crate) fn is_ext_pen(h: HGDIOBJ) -> bool {
    logpens().get(&h.to_raw()).is_some_and(|l| l.ext)
}

/// Wine: dlls/win32u/pen.c PEN_GetObject: the size and the bytes to write for GetObject of pen
/// `h` with a `count`-byte buffer (`has_buffer` false: GetObject(h, n, NULL), the size only).
/// None when `h` isn't a pen.
pub(crate) fn pen_object(h: HGDIOBJ, count: u32, has_buffer: bool) -> Option<(u32, Vec<u8>)> {
    let log = logpen_of(h)?;
    let words = |w: &[u32]| w.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
    if log.ext {
        let size = EXTLOGPEN_HEAD.saturating_add((log.entries.len() as u32).saturating_mul(4));
        if !has_buffer {
            return Some((size, Vec::new()));
        }
        if count < size {
            return Some((0, Vec::new()));
        }
        let mut v = words(&[
            log.style,
            log.width,
            log.brush_style,
            log.color,
            log.hatch,
            log.entries.len() as u32,
        ]);
        v.extend(words(&log.entries));
        return Some((size, v));
    }
    if !has_buffer {
        return Some((LOGPEN_SIZE, Vec::new()));
    }
    if count < LOGPEN_SIZE {
        return Some((0, Vec::new()));
    }
    if log.style & PS_STYLE_MASK == PS_NULL && count == EXTLOGPEN_SIZE {
        // The whole EXTLOGPEN, its width 0 (gdi32 tests pen.c 160-171).
        let v = words(&[
            log.style,
            0,
            log.brush_style,
            log.color,
            log.hatch,
            log.entries.len() as u32,
            0,
        ]);
        return Some((EXTLOGPEN_SIZE, v));
    }
    Some((LOGPEN_SIZE, words(&[log.style, log.width, 0, log.color])))
}

fn invalid() -> HPEN {
    crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
    HPEN::null()
}

fn stock_null_pen(ctx: &mut Context) -> HPEN {
    gdi32::GetStockObject(ctx, Ok(gdi32::GetStockObjectArg::NULL_PEN))
}

/// Wine: dlls/gdi32/objects.c CreatePenIndirect: CreatePen of the LOGPEN's style, width.x and
/// colour.
#[win32_derive::dllexport]
pub fn CreatePenIndirect(ctx: &mut Context, plpen: u32) -> HPEN {
    let Some(raw) = crate::guest::bytes(&ctx.memory, plpen, LOGPEN_SIZE as usize) else {
        crate::guest::bad_pointer("CreatePenIndirect", plpen);
        return HPEN::null();
    };
    let word = |i: usize| {
        raw.get(i..i.saturating_add(4))
            .and_then(|b| <[u8; 4]>::try_from(b).ok())
            .map_or(0, u32::from_le_bytes)
    };
    let (style, width, color) = (word(0), word(4) as i32, COLORREF(word(12)));
    gdi32::CreatePen(ctx, style, width, color)
}

/// Wine: dlls/gdi32/objects.c ExtCreatePen (a BS_DIBPATTERN brush's global memory locked
/// around the call) and dlls/win32u/pen.c NtGdiExtCreatePen.
#[win32_derive::dllexport]
pub fn ExtCreatePen(
    ctx: &mut Context,
    iPenStyle: u32,
    cWidth: u32,
    plbrush: u32,
    cStyle: u32,
    pstyle: u32,
) -> HPEN {
    let Some(raw) = crate::guest::bytes(&ctx.memory, plbrush, 12) else {
        crate::guest::bad_pointer("ExtCreatePen", plbrush);
        return HPEN::null();
    };
    let word = |i: usize| {
        raw.get(i..i.saturating_add(4))
            .and_then(|b| <[u8; 4]>::try_from(b).ok())
            .map_or(0, u32::from_le_bytes)
    };
    let (brush_style, color, client_hatch) = (word(0), word(4), word(8));
    // Wine locks a BS_DIBPATTERN brush's memory before NtGdiExtCreatePen checks anything: a
    // failed lock is 0 with GlobalLock's own last error.
    let mut hatch = client_hatch;
    let mut nt_brush_style = brush_style;
    if brush_style == BS_DIBPATTERN {
        hatch = crate::kernel32::GlobalLock(ctx, client_hatch);
        if hatch == 0 {
            return HPEN::null();
        }
        nt_brush_style = BS_DIBPATTERNPT;
    }
    let pen = nt_ext_create_pen(
        ctx,
        iPenStyle,
        cWidth,
        nt_brush_style,
        color,
        client_hatch,
        hatch,
        cStyle,
        pstyle,
    );
    if brush_style == BS_DIBPATTERN {
        crate::kernel32::GlobalUnlock(ctx, client_hatch);
    }
    pen
}

/// Wine: dlls/win32u/pen.c NtGdiExtCreatePen (`hatch` is the brush data, `client_hatch` what
/// the caller passed and GetObject answers).
#[allow(clippy::too_many_arguments)]
fn nt_ext_create_pen(
    ctx: &mut Context,
    iPenStyle: u32,
    cWidth: u32,
    brush_style: u32,
    color: u32,
    client_hatch: u32,
    hatch: u32,
    cStyle: u32,
    pstyle: u32,
) -> HPEN {
    let (style, count) = (iPenStyle, cStyle);

    if (count != 0 || pstyle != 0) && style & PS_STYLE_MASK != PS_USERSTYLE {
        return invalid();
    }
    let geometric = style & PS_TYPE_MASK == PS_GEOMETRIC;
    let mut entries = Vec::new();
    match style & PS_STYLE_MASK {
        PS_NULL => return stock_null_pen(ctx),
        0..=4 => {}
        PS_USERSTYLE => {
            if count as i32 <= 0 {
                return HPEN::null();
            }
            if count > 16 || pstyle == 0 {
                return invalid();
            }
            let Some(bits) =
                crate::guest::bytes(&ctx.memory, pstyle, (count as usize).saturating_mul(4))
            else {
                crate::guest::bad_pointer("ExtCreatePen", pstyle);
                return HPEN::null();
            };
            entries = bits
                .chunks(4)
                .filter_map(|c| <[u8; 4]>::try_from(c).ok())
                .map(u32::from_le_bytes)
                .collect();
            if geometric
                && (entries.iter().all(|&e| e == 0) || entries.iter().any(|&e| (e as i32) < 0))
            {
                return invalid();
            }
        }
        PS_INSIDEFRAME if !geometric => return invalid(),
        PS_INSIDEFRAME => {}
        PS_ALTERNATE if geometric => return invalid(),
        PS_ALTERNATE => {}
        _ => return invalid(),
    }
    if geometric {
        if brush_style == BS_NULL {
            return stock_null_pen(ctx);
        }
    } else if cWidth != 1 || brush_style != BS_SOLID {
        return invalid();
    }

    // Wine: dlls/win32u/brush.c store_brush_pattern's LOGBRUSH rules (the pattern itself isn't
    // kept: pens draw in their colour).
    let (brush_style, color) = match brush_style {
        BS_SOLID | BS_NULL => (brush_style, color),
        BS_HATCHED if client_hatch > HS_DIAGCROSS => {
            if client_hatch >= HS_API_MAX {
                return invalid();
            }
            (BS_SOLID, color)
        }
        BS_HATCHED => (BS_HATCHED, color),
        BS_PATTERN | BS_PATTERN8X8 => {
            let h = HGDIOBJ::from_raw(client_hatch);
            if !matches!(gdi32::lock().objects.get(h), Some(Object::Bitmap(_))) {
                return invalid();
            }
            (BS_PATTERN, 0)
        }
        // ExtCreatePen passes BS_DIBPATTERN on as BS_DIBPATTERNPT with its memory locked (see
        // there); NtGdiExtCreatePen stores BS_DIBPATTERNPT.
        BS_DIBPATTERN | BS_DIBPATTERNPT => {
            // Wine: dlls/win32u/dib.c copy_packed_dib -> bitmapinfo_from_user_bitmapinfo:
            // usage past DIB_PAL_INDICES, a header that isn't core/>=40 bytes, or one
            // is_valid_dib_format(allow_compression FALSE) refuses fails the pen (NtGdiExtCreatePen
            // `invalid`: ERROR_INVALID_PARAMETER).
            let valid = hatch != 0
                && crate::guest::bytes(&ctx.memory, hatch, 40).is_some()
                && color <= 2
                && super::extra::dib_header(&ctx.memory, hatch).is_some_and(|h| {
                    h.valid_format(false)
                        && (color != 2 || (h.bit_count == 1 && h.compression == 0))
                })
                && super::pattern::Pattern::of_packed_dib(&ctx.memory, hatch, color).is_some();
            if !valid {
                return invalid();
            }
            (BS_DIBPATTERNPT, 0)
        }
        _ => return invalid(),
    };
    if geometric || style & PS_STYLE_MASK != PS_SOLID || brush_style != BS_SOLID {
        crate::faked::faked!(
            kind: "flag",
            "gdi32",
            "ExtCreatePen geometric, styled or patterned pen: drawn solid, 1 pixel wide, in its colour"
        );
    }
    add_pen(PenLog {
        style,
        width: (cWidth as i32).unsigned_abs(),
        brush_style,
        color,
        hatch: client_hatch,
        entries,
        ext: true,
    })
}

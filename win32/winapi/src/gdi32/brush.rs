//! Logical brushes as Wine keeps them (a LOGBRUSH per brush: CreateBrushIndirect,
//! CreateHatchBrush, GetObject's description), UnrealizeObject, and GetNearestColor (the colour
//! a DC's bitmap can hold). A pattern brush keeps a copy of its pattern (pattern.rs), which
//! fills tile (fill.rs); hatches are drawn by hatch.rs. The Longest Journey's MFC reaches these.
// provenance-default: wine-informed dlls/gdi32/objects.c, dlls/win32u/brush.c, dlls/win32u/gdiobj.c, dlls/win32u/palette.c, dlls/win32u/dibdrv/primitives.c

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use runtime::Context;

use crate::gdi32::{self, Brush, COLORREF, HDC, HGDIOBJ, Object, pattern::Pattern};

/// LOGBRUSH's lbStyle values (wingdi.h).
const BS_SOLID: u32 = 0;
const BS_NULL: u32 = 1;
const BS_HATCHED: u32 = 2;
const BS_PATTERN: u32 = 3;
const BS_DIBPATTERN: u32 = 5;
const BS_DIBPATTERNPT: u32 = 6;
const BS_PATTERN8X8: u32 = 7;
/// The last hatch style that draws a hatch, and the first one CreateHatchBrush refuses.
const HS_DIAGCROSS: u32 = 5;
const HS_API_MAX: u32 = 12;
const CLR_INVALID: u32 = 0xffff_ffff;
/// sizeof(LOGBRUSH): lbStyle, lbColor, lbHatch.
const LOGBRUSH_SIZE: u32 = 12;

/// A brush's LOGBRUSH (Wine: BRUSHOBJ's logbrush, after store_brush_pattern).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LogBrush {
    pub style: u32,
    pub color: u32,
    pub hatch: u32,
}

/// The LOGBRUSH of each brush made with a style other than BS_SOLID, by handle, with a pattern
/// brush's pattern; a brush without one is solid in its colour (CreateSolidBrush's,
/// GetSysColorBrush's).
static LOGBRUSHES: Mutex<BTreeMap<u32, (LogBrush, Option<Arc<Pattern>>)>> =
    Mutex::new(BTreeMap::new());

fn logbrushes() -> MutexGuard<'static, BTreeMap<u32, (LogBrush, Option<Arc<Pattern>>)>> {
    LOGBRUSHES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Records `h`'s LOGBRUSH (GetStockObject's NULL_BRUSH, CreatePatternBrush's).
pub(crate) fn note_logbrush(h: HGDIOBJ, lb: LogBrush) {
    if !h.is_null() {
        logbrushes().insert(h.to_raw(), (lb, None));
    }
}

/// Brush `h`'s pattern, if it is a pattern brush whose pattern could be read.
pub(crate) fn brush_pattern(h: HGDIOBJ) -> Option<Arc<Pattern>> {
    logbrushes().get(&h.to_raw()).and_then(|(_, p)| p.clone())
}

/// Forgets a deleted object's LOGBRUSH (DeleteObject).
pub(crate) fn forget_logbrush(h: HGDIOBJ) {
    logbrushes().remove(&h.to_raw());
}

/// `h`'s LOGBRUSH, if `h` is a brush.
pub(crate) fn logbrush_of(h: HGDIOBJ) -> Option<LogBrush> {
    let color = match gdi32::lock().objects.get(h) {
        Some(Object::Brush(Brush(color))) => *color,
        _ => return None,
    };
    Some(
        logbrushes()
            .get(&h.to_raw())
            .map(|e| e.0)
            .unwrap_or(LogBrush {
                style: BS_SOLID,
                color: color.0,
                hatch: 0,
            }),
    )
}

/// Wine: dlls/win32u/brush.c BRUSH_GetObject: the LOGBRUSH, `count` bytes of it at most (all
/// 12 when `out` is NULL); 0 for a handle that isn't a brush.
pub(crate) fn brush_object(h: HGDIOBJ, count: u32) -> Option<(u32, Vec<u8>)> {
    let lb = logbrush_of(h)?;
    let mut v = Vec::with_capacity(LOGBRUSH_SIZE as usize);
    for x in [lb.style, lb.color, lb.hatch] {
        v.extend_from_slice(&x.to_le_bytes());
    }
    let n = count.min(LOGBRUSH_SIZE);
    v.truncate(n as usize);
    Some((n, v))
}

/// A new brush painting `color`, described by `lb`.
fn add_brush(color: COLORREF, lb: LogBrush) -> HGDIOBJ {
    let h = gdi32::lock().objects.add(Object::Brush(Brush(color)));
    if lb.style != BS_SOLID {
        note_logbrush(h, lb);
    }
    h
}

/// A new pattern brush described by `lb`, with its pattern. Its colour (all a window class's
/// background takes of it) is mid-grey.
fn add_pattern_brush(lb: LogBrush, pattern: Option<Pattern>) -> HGDIOBJ {
    if pattern.is_none() {
        crate::faked::faked!(
            "gdi32",
            "pattern brush whose bitmap or DIB bits couldn't be read: its fills draw nothing"
        );
    }
    let h = gdi32::lock()
        .objects
        .add(Object::Brush(Brush(COLORREF::from_rgb(0x80, 0x80, 0x80))));
    if !h.is_null() {
        logbrushes().insert(h.to_raw(), (lb, pattern.map(Arc::new)));
    }
    h
}

/// Wine: dlls/win32u/brush.c store_brush_pattern for BS_PATTERN (copy_bitmap: NULL for a
/// handle that isn't a bitmap; else the bitmap's image copied, so the brush outlives it;
/// lbColor 0).
pub(crate) fn pattern_brush(ctx: &mut Context, hbm: HGDIOBJ) -> HGDIOBJ {
    let Some(pattern) = bitmap_pattern(ctx, hbm) else {
        return HGDIOBJ::null();
    };
    add_pattern_brush(
        LogBrush {
            style: BS_PATTERN,
            color: 0,
            hatch: hbm.to_raw(),
        },
        pattern,
    )
}

/// The pattern of bitmap `hbm` (None inside: its bits can't be read); None for a handle that
/// isn't a bitmap's. Its pixels are pinned while they are read: another thread may delete it.
pub(super) fn bitmap_pattern(ctx: &mut Context, hbm: HGDIOBJ) -> Option<Option<Pattern>> {
    let (bitmap, pin) = {
        let mut state = gdi32::lock();
        let bitmap = match state.objects.get(hbm) {
            Some(Object::Bitmap(b)) => b.clone(),
            _ => return None,
        };
        let pin = state.pin_pixels(&[bitmap.pixels]);
        (bitmap, pin)
    };
    #[cfg(test)]
    {
        let hook = TEST_PATTERN_BITMAP
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(hook) = hook {
            hook();
        }
    }
    let pattern = Pattern::of_bitmap(&ctx.memory, &bitmap);
    pin.release(ctx);
    Some(pattern)
}

/// Run once, when a pattern's bitmap has been found and its pixels aren't read yet.
#[cfg(test)]
pub(super) static TEST_PATTERN_BITMAP: std::sync::Mutex<Option<Box<dyn FnOnce() + Send>>> =
    std::sync::Mutex::new(None);

/// Wine: dlls/gdi32/objects.c CreateDIBPatternBrushPt -> dlls/win32u/brush.c
/// NtGdiCreateDIBBrush and store_brush_pattern: NULL for a NULL DIB or one copy_packed_dib
/// refuses (dib.c bitmapinfo_from_user_bitmapinfo: a usage past DIB_PAL_INDICES, an invalid
/// uncompressed format, DIB_PAL_INDICES other than 1-bit BI_RGB); else a BS_DIBPATTERN brush,
/// lbColor 0, lbHatch the caller's DIB (brush.c test_pattern_brush). The DIB is copied
/// (copy_packed_dib); DIB_PAL_COLORS indices are resolved through the DC's palette at fill time.
#[win32_derive::dllexport(nolock)]
pub fn CreateDIBPatternBrushPt(ctx: &mut Context, lpPackedDIB: u32, iUsage: u32) -> HGDIOBJ {
    const DIB_PAL_INDICES: u32 = 2;
    if lpPackedDIB == 0 || iUsage > DIB_PAL_INDICES {
        return HGDIOBJ::null();
    }
    let Some(h) = super::extra::dib_header(&ctx.memory, lpPackedDIB) else {
        return HGDIOBJ::null();
    };
    if !h.valid_format(false)
        || (iUsage == DIB_PAL_INDICES && (h.bit_count != 1 || h.compression != 0))
    {
        return HGDIOBJ::null();
    }
    let pattern = Pattern::of_packed_dib(&ctx.memory, lpPackedDIB, iUsage);
    add_pattern_brush(
        LogBrush {
            style: BS_DIBPATTERN,
            color: 0,
            hatch: lpPackedDIB,
        },
        pattern,
    )
}

/// Wine: dlls/gdi32/objects.c CreateHatchBrush -> dlls/win32u/brush.c
/// NtGdiCreateHatchBrushInternal and store_brush_pattern: a style past HS_DIAGCROSS is a solid
/// brush (style BS_SOLID, hatch 0), one from HS_API_MAX on is refused (NULL, last error left
/// alone). hatch.rs draws the six hatches.
#[win32_derive::dllexport(nolock)]
pub fn CreateHatchBrush(_ctx: &mut Context, iHatch: u32, color: COLORREF) -> HGDIOBJ {
    if iHatch >= HS_API_MAX {
        return HGDIOBJ::null();
    }
    if iHatch > HS_DIAGCROSS {
        return add_brush(
            color,
            LogBrush {
                style: BS_SOLID,
                color: color.0,
                hatch: 0,
            },
        );
    }
    add_brush(
        color,
        LogBrush {
            style: BS_HATCHED,
            color: color.0,
            hatch: iHatch,
        },
    )
}

/// Wine: dlls/gdi32/objects.c CreateBrushIndirect: by lbStyle, BS_NULL (BS_HOLLOW) the stock
/// NULL_BRUSH, BS_SOLID CreateSolidBrush, BS_HATCHED CreateHatchBrush, BS_PATTERN and
/// BS_PATTERN8X8 CreatePatternBrush, BS_DIBPATTERNPT CreateDIBPatternBrushPt (lbColor the
/// usage), BS_DIBPATTERN the same with lbHatch's global memory locked; any other
/// style NULL. A LOGBRUSH it can't read: NULL (Windows faults).
#[win32_derive::dllexport(nolock)]
pub fn CreateBrushIndirect(ctx: &mut Context, plbrush: u32) -> HGDIOBJ {
    // A 64-bit program's LOGBRUSH is 16 bytes: lbHatch, a ULONG_PTR, is 8 of them.
    let wide = ctx.cpu.long_mode();
    let size = if wide { 16 } else { LOGBRUSH_SIZE };
    let Some(raw) = crate::guest::bytes(&ctx.memory, plbrush, size as usize) else {
        crate::guest::bad_pointer("CreateBrushIndirect", plbrush);
        return HGDIOBJ::null();
    };
    let word = |i: usize| {
        raw.get(i..i.saturating_add(4))
            .and_then(|b| <[u8; 4]>::try_from(b).ok())
            .map_or(0, u32::from_le_bytes)
    };
    let (style, color, hatch) = (word(0), COLORREF(word(4)), word(8));
    // Where lbHatch is an address or global memory, one above 4 GB is none of ours. A
    // bitmap's handle is taken by its low half.
    let address = matches!(style, BS_DIBPATTERN | BS_DIBPATTERNPT);
    if wide && address && word(12) != 0 {
        return HGDIOBJ::null();
    }
    match style {
        BS_NULL => gdi32::GetStockObject(ctx, Ok(gdi32::GetStockObjectArg::NULL_BRUSH)),
        BS_SOLID => gdi32::CreateSolidBrush(ctx, color),
        BS_HATCHED => CreateHatchBrush(ctx, hatch, color),
        BS_PATTERN | BS_PATTERN8X8 => pattern_brush(ctx, HGDIOBJ::from_raw(hatch)),
        // Wine: dlls/gdi32/objects.c CreateBrushIndirect: lbColor is the DIB's colour usage.
        BS_DIBPATTERNPT => CreateDIBPatternBrushPt(ctx, hatch, color.0),
        // ... and BS_DIBPATTERN's lbHatch a global memory handle, locked around the call.
        BS_DIBPATTERN => {
            let dib = crate::kernel32::GlobalLock(ctx, hatch);
            let brush = CreateDIBPatternBrushPt(ctx, dib, color.0);
            crate::kernel32::GlobalUnlock(ctx, hatch);
            brush
        }
        _ => HGDIOBJ::null(),
    }
}

/// Wine: dlls/gdi32/dc.c FixBrushOrgEx: since Windows 2000 this is a no-op returning FALSE
/// without modifying `*lppt` or the DC's brush origin.
#[win32_derive::dllexport(nolock)]
pub fn FixBrushOrgEx(_ctx: &mut Context, _hdc: HDC, _x: i32, _y: i32, _lppt: u32) -> bool {
    crate::wine_noop!("dlls/gdi32/dc.c FixBrushOrgEx");
    false
}

/// Wine: dlls/win32u/gdiobj.c NtGdiUnrealizeObject: TRUE for any GDI object (brushes and the
/// others have nothing to reset here: Wine's brush funcs have no pUnrealizeObject), FALSE for
/// an unknown handle, NULL included, with the last error left alone. A palette's mapping is
/// reset in Wine (PALETTE_UnrealizeObject); palettes here keep none.
#[win32_derive::dllexport(nolock)]
pub fn UnrealizeObject(_ctx: &mut Context, h: HGDIOBJ) -> bool {
    if h.is_null() {
        return false;
    }
    let state = gdi32::lock();
    state.objects.get(h).is_some() || state.dcs.get(h).is_some()
}

/// The 8-bit value of a `mask` field set from `v`'s top bits, read back: as Wine's
/// dibdrv/primitives.c put_field then get_field (crate::bitmap_format::field).
fn through_field(v: u8, mask: u32) -> u8 {
    if mask == 0 {
        return 0;
    }
    let shift = mask.trailing_zeros();
    let len = mask.wrapping_shr(shift).trailing_ones();
    // put_field: the top `len` bits of v (all 8 when the field is wider), at the field's top.
    let pixel = if len >= 8 {
        u32::from(v)
            .checked_shl(shift.saturating_add(len).saturating_sub(8))
            .unwrap_or(0)
    } else {
        u32::from(v)
            .checked_shr(8u32.saturating_sub(len))
            .unwrap_or(0)
            .checked_shl(shift)
            .unwrap_or(0)
    };
    crate::bitmap_format::field(pixel & mask, mask)
}

/// Wine: dlls/win32u/dibdrv/primitives.c rgb_to_pixel_colortable: the first entry nearest by
/// squared distance (an exact match ends the search).
fn nearest_entry(table: &[COLORREF], [r, g, b]: [u8; 3]) -> COLORREF {
    let mut best = (u32::MAX, COLORREF(0));
    for e in table {
        let [er, eg, eb] = e.to_rgb();
        let d = |x: u8, y: u8| u32::from(x.abs_diff(y)).pow(2);
        let diff = d(r, er).saturating_add(d(g, eg)).saturating_add(d(b, eb));
        if diff == 0 {
            return COLORREF::from_rgb(er, eg, eb);
        }
        if diff < best.0 {
            best = (diff, COLORREF::from_rgb(er, eg, eb));
        }
    }
    best.1
}

/// Wine: dlls/win32u/palette.c NtGdiGetNearestColor (CLR_INVALID for an unknown DC) and
/// dlls/win32u/dibdrv/graphics.c dibdrv_GetNearestColor: the colour turned into a pixel of the
/// DC's bitmap (get_pixel_color) and back (pixel_to_colorref).
/// - The colour (make_rgb_colorref): PALETTEINDEX (bit 24) is that entry of the DC's palette
///   (entry 0 past its end); DIBINDEX (0x10ffnnnn) is colour table entry n (past 1 << bpp:
///   pixel 0, entry 0; black past the entries, or above 8 bits); otherwise its low 24 bits.
/// - The pixel and back: 24 and 32 bits keep the colour; 16 bits and BI_BITFIELDS keep each
///   field's top bits, widened again (5-5-5: 0x08 stays, 0x07 is 0); 8 bits and fewer give
///   the nearest colour table entry (a device bitmap of 1 bit: black or white).
#[win32_derive::dllexport(nolock)]
pub fn GetNearestColor(_ctx: &mut Context, hdc: HDC, color: COLORREF) -> u32 {
    let bitmap = {
        let state = gdi32::lock();
        let Some(dc) = state.dcs.get(hdc) else {
            return CLR_INVALID;
        };
        dc.bitmap.1.clone()
    };
    let mono_ddb = bitmap.bit_count == 1 && !bitmap.dib;
    let table: Vec<COLORREF> = if mono_ddb {
        vec![
            COLORREF::from_rgb(0, 0, 0),
            COLORREF::from_rgb(0xff, 0xff, 0xff),
        ]
    } else {
        bitmap.palette.to_vec()
    };
    if color.0 >> 16 == 0x10ff {
        let index = usize::from(color.0 as u16);
        let size = 1usize.checked_shl(bitmap.bit_count.into()).unwrap_or(0);
        if bitmap.bit_count > 8 {
            return 0;
        }
        // Past the table's size: pixel 0 (make_rgb_colorref's got_pixel, pixel 0), whose colour
        // is entry 0 (gdi32 tests bitmap.c 600, 721: DIBINDEX(2) of a 1-bit DIB is colour 0).
        let index = if index >= size { 0 } else { index };
        return table.get(index).map_or(0, |c| {
            let [r, g, b] = c.to_rgb();
            COLORREF::from_rgb(r, g, b).0
        });
    }
    let rgb = if color.0 & (1 << 24) != 0 {
        COLORREF(gdi32::dc_palette_rgb(hdc, color.0 as u16)).to_rgb()
    } else {
        color.to_rgb()
    };
    let [r, g, b] = rgb;
    let near = match bitmap.bit_count {
        24 => COLORREF::from_rgb(r, g, b),
        32 if !bitmap.bitfields => COLORREF::from_rgb(r, g, b),
        16 | 32 => {
            let [rm, gm, bm] = bitmap.masks;
            COLORREF::from_rgb(
                through_field(r, rm),
                through_field(g, gm),
                through_field(b, bm),
            )
        }
        _ if !table.is_empty() => nearest_entry(&table, rgb),
        _ => {
            crate::faked::faked!(
                "gdi32",
                "GetNearestColor on a bitmap of 8 bits or fewer without a colour table: the colour itself"
            );
            COLORREF::from_rgb(r, g, b)
        }
    };
    near.0
}

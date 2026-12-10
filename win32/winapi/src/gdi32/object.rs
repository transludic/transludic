// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// default_palette, get_object_bitmaps_as_wine restate Wine's test data (found by the provenance
// review, issue 628 follow-up); the rest is this project's. See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/gdi32/objects.c:
//   Copyright 1993 Alexandre Julliard
//   Copyright 2021 Jacek Caban for CodeWeavers
// Wine 12.0-rc1 dlls/gdi32/tests/bitmap.c:
//   Copyright 2004 Huw Davies
//   Copyright 2006 Dmitry Timoshkov
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)
use std::sync::Arc;

use runtime::Context;

use crate::gdi32::{self, Bitmap, COLORREF, HBITMAP, HDC, HGDIOBJ, HPEN};

#[derive(Debug, Clone)]
pub struct Brush(pub COLORREF);

#[derive(Debug, Clone)]
pub struct Pen(pub COLORREF);

// Wine: dlls/gdi32/objects.c CreatePen (a style outside PS_SOLID..PS_INSIDEFRAME is PS_SOLID),
// dlls/win32u/pen.c NtGdiCreatePen (PS_NULL is the stock NULL_PEN). Any style and width make a
// pen; LineTo draws every pen solid and one pixel wide (faked below).
#[win32_derive::dllexport]
pub fn CreatePen(
    _ctx: &mut Context,
    iStyle: u32, /* PEN_STYLE */
    cWidth: i32,
    color: COLORREF,
) -> HPEN {
    const PS_NULL: u32 = 5;
    const PS_INSIDEFRAME: u32 = 6;
    let style = if iStyle as i32 > PS_INSIDEFRAME as i32 || (iStyle as i32) < 0 {
        0
    } else {
        iStyle
    };
    if style == PS_NULL {
        return GetStockObject(_ctx, Ok(GetStockObjectArg::NULL_PEN));
    }
    if style != 0 || cWidth > 1 {
        crate::faked::faked!(
            kind: "flag",
            "gdi32",
            "CreatePen style other than PS_SOLID, or wider than 1: drawn solid, 1 pixel wide"
        );
    }
    let pen = Pen(color);
    gdi32::lock().objects.add(Object::Pen(pen))
}

pub enum Object {
    Bitmap(Arc<Bitmap>),
    Brush(Brush),
    Pen(Pen),
    /// A font: its LOGFONTW (text.rs).
    Font(Box<gdi32::LogFontW>),
    /// A logical palette: its PALETTEENTRYs (red, green, blue, flags; little-endian u32s). It
    /// only holds colors: an 8-bit game's screen palette is DirectDraw's.
    Palette(Vec<u32>),
}

impl Object {
    pub fn unwrap_brush(&self) -> Brush {
        let Object::Brush(brush) = self else { panic!() };
        brush.clone()
    }
}

#[repr(C)]
#[derive(zerocopy::Immutable, zerocopy::IntoBytes)]
pub struct BITMAP {
    bmType: u32,
    bmWidth: u32,
    bmHeight: u32,
    bmWidthBytes: u32,
    bmPlanes: u16,
    bmBitsPixel: u16,
    bmBits: u32,
}

/// A bitmap's GetObject answer: BITMAP (24 bytes), or for a DIB section and a buffer of at
/// least sizeof(DIBSECTION) (84 bytes) the DIBSECTION: BITMAP, BITMAPINFOHEADER,
/// dsBitfields[3], dshSection, dsOffset.
// Wine: dlls/win32u/bitmap.c BITMAP_GetObject (a DDB: bmBits NULL, rows 2-byte aligned) and
// dlls/win32u/dib.c DIB_GetObject (a DIB section: its bits, rows 4-byte aligned, biHeight as
// a positive number). A buffer smaller than a BITMAP gets nothing (0).
pub(crate) fn bitmap_object(
    bitmap: &crate::bitmap_format::Bitmap,
    count: u32,
    out: u32,
) -> (u32, Vec<u8>) {
    const BITMAP_SIZE: u32 = 24;
    const DIBSECTION_SIZE: u32 = 84;
    if out == 0 {
        return (BITMAP_SIZE, Vec::new());
    }
    if count < BITMAP_SIZE {
        return (0, Vec::new());
    }
    let bpp = bitmap.bit_count as u32;
    let row_bits = bitmap.width.saturating_mul(bpp);
    let stride = if bitmap.dib {
        (row_bits.saturating_add(31) >> 5).saturating_mul(4)
    } else {
        (row_bits.saturating_add(15) >> 4).saturating_mul(2)
    };
    let mut v = Vec::with_capacity(DIBSECTION_SIZE as usize);
    let put = |v: &mut Vec<u8>, x: u32| v.extend_from_slice(&x.to_le_bytes());
    put(&mut v, 0); // bmType
    put(&mut v, bitmap.width);
    put(&mut v, bitmap.height);
    put(&mut v, stride);
    v.extend_from_slice(&1u16.to_le_bytes()); // bmPlanes
    v.extend_from_slice(&(bpp as u16).to_le_bytes());
    put(&mut v, if bitmap.dib { bitmap.pixels } else { 0 });
    if !bitmap.dib || count < DIBSECTION_SIZE {
        return (BITMAP_SIZE, v);
    }
    // BITMAPINFOHEADER
    put(&mut v, 40);
    put(&mut v, bitmap.width);
    put(&mut v, bitmap.height);
    v.extend_from_slice(&1u16.to_le_bytes());
    v.extend_from_slice(&(bpp as u16).to_le_bytes());
    let bitfields = bpp == 16 && bitmap.masks != crate::bitmap_format::MASKS_555;
    put(&mut v, if bitfields { 3 } else { 0 }); // biCompression: BI_BITFIELDS or BI_RGB
    put(&mut v, stride.saturating_mul(bitmap.height)); // biSizeImage
    put(&mut v, 0);
    put(&mut v, 0);
    put(&mut v, bitmap.palette.len() as u32); // biClrUsed
    put(&mut v, 0);
    for m in if bitfields { bitmap.masks } else { [0; 3] } {
        put(&mut v, m);
    }
    put(&mut v, 0); // dshSection: not from a file mapping
    put(&mut v, 0); // dsOffset
    (DIBSECTION_SIZE, v)
}

fn get_object(ctx: &mut Context, handle: HGDIOBJ, count: u32, out: u32, ansi: bool) -> u32 {
    let state = gdi32::lock();
    // Bitmaps and fonts are described; other objects aren't yet (0, as for an invalid handle).
    let (ret, bytes) = match state.objects.get(handle) {
        Some(Object::Bitmap(bitmap)) => bitmap_object(bitmap, count, out),
        Some(Object::Font(raw)) => gdi32::font_object(raw, count, out, ansi),
        _ => {
            crate::faked::faked!("gdi32", "GetObject of a pen, brush or palette: 0");
            return 0;
        }
    };
    drop(state);
    if !bytes.is_empty() && !crate::guest::write_bytes(&mut ctx.memory, out, &bytes) {
        return 0;
    }
    ret
}

// Wine: dlls/gdi32/objects.c GetObjectA (as GetObjectW but for fonts' LOGFONTA)
#[win32_derive::dllexport]
pub fn GetObjectA(ctx: &mut Context, handle: HGDIOBJ, c: i32, pv: u32) -> u32 {
    get_object(ctx, handle, c.max(0) as u32, pv, true)
}

// Wine: dlls/gdi32/objects.c GetObjectW
#[win32_derive::dllexport]
pub fn GetObjectW(ctx: &mut Context, handle: HGDIOBJ, c: i32, pv: u32) -> u32 {
    get_object(ctx, handle, c.max(0) as u32, pv, false)
}

#[derive(Debug, Clone, Copy, win32_derive::ABIEnum)]
pub enum GetStockObjectArg {
    WHITE_BRUSH = 0,
    LTGRAY_BRUSH = 1,
    GRAY_BRUSH = 2,
    DKGRAY_BRUSH = 3,
    BLACK_BRUSH = 4,
    NULL_BRUSH = 5,
    WHITE_PEN = 6,
    BLACK_PEN = 7,
    NULL_PEN = 8,
    OEM_FIXED_FONT = 10,
    ANSI_FIXED_FONT = 11,
    ANSI_VAR_FONT = 12,
    SYSTEM_FONT = 13,
    DEVICE_DEFAULT_FONT = 14,
    DEFAULT_PALETTE = 15,
    SYSTEM_FIXED_FONT = 16,
    DEFAULT_GUI_FONT = 17,
    DC_BRUSH = 18,
    DC_PEN = 19,
}

/// The stock objects' handles (GetStockObject's): system objects, which DeleteObject keeps
/// (Wine: dlls/win32u/gdiobj.c make_gdi_object_system).
static STOCK: std::sync::Mutex<std::collections::BTreeSet<u32>> =
    std::sync::Mutex::new(std::collections::BTreeSet::new());

fn stock() -> std::sync::MutexGuard<'static, std::collections::BTreeSet<u32>> {
    STOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Make `h` a system object, which DeleteObject keeps (Wine: dlls/win32u/gdiobj.c
/// make_gdi_object_system): user32's GetSysColorBrush brushes.
pub(crate) fn make_stock(h: HGDIOBJ) {
    stock().insert(h.to_raw());
}

/// Bitmaps whose pixels are a block of the process heap (CreateBitmap, CreateCompatibleBitmap,
/// CreateDIBitmap): (handle, block), freed with the bitmap (issue 1007: DeleteObject freed only a
/// DIB section's bits, so each deleted bitmap leaked its pixels).
static HEAP_PIXELS: std::sync::Mutex<Vec<(u32, u32)>> = std::sync::Mutex::new(Vec::new());

pub(crate) fn note_heap_pixels(h: HBITMAP, pixels: u32) {
    HEAP_PIXELS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push((h.to_raw(), pixels));
}

/// The heap block of `h`'s pixels, if note_heap_pixels recorded one; forgotten.
fn take_heap_pixels(h: HGDIOBJ) -> Option<u32> {
    let mut list = HEAP_PIXELS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let raw = h.to_raw();
    let mut found = None;
    list.retain(|&(b, p)| {
        let this = found.is_none() && b == raw;
        if this {
            found = Some(p);
        }
        !this
    });
    found
}

/// The default bitmap (Wine's stock object STOCK_LAST + 1, DEFAULT_BITMAP: 1x1 monochrome),
/// one handle, a stock object.
pub(crate) fn default_bitmap() -> HGDIOBJ {
    static DEFAULT: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    let raw = *DEFAULT.get_or_init(|| {
        let bitmap = Bitmap {
            width: 1,
            height: 1,
            is_bottom_up: false,
            bit_count: 1,
            palette: Box::new([COLORREF::default()]),
            pixels: 0,
            bgrx: false,
            masks: crate::bitmap_format::MASKS_555,
            dib: false,
        };
        let h = gdi32::lock().new_bitmap_handle(bitmap).0;
        stock().insert(h.to_raw());
        h.to_raw()
    });
    HGDIOBJ::from_raw(raw)
}

/// Wine: dlls/win32u/gdiobj.c NtGdiDeleteObjectApp: an unknown handle is FALSE (no last error);
/// a stock object is kept (TRUE); one selected into a DC is deleted when deselected (TRUE: here
/// it is kept, faked); a DIB section's bits are released (dib.c dib_DeleteObject's
/// NtFreeVirtualMemory). A DC handle is deleted as DeleteDC deletes it.
#[win32_derive::dllexport]
pub fn DeleteObject(ctx: &mut Context, ho: HGDIOBJ) -> bool {
    if ho.is_null() {
        return false;
    }
    if stock().contains(&ho.to_raw()) {
        return true;
    }
    let mut state = gdi32::lock();
    if state.objects.get(ho).is_none() {
        if state.dcs.get(ho).is_some() {
            drop(state);
            return gdi32::DeleteDC(ctx, ho);
        }
        return false;
    }
    let selected = state
        .dcs
        .iter()
        .any(|(_, dc)| dc.bitmap.0 == ho || dc.pen.0 == ho || dc.font == ho)
        || SELECTED_PALETTES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .any(|&(_, p)| p == ho);
    if selected {
        crate::faked::faked!(
            "gdi32",
            "DeleteObject of an object selected into a DC: kept, not deleted on deselection"
        );
        return true;
    }
    let dib_bits = match state.objects.remove(ho) {
        Some(Object::Bitmap(b)) if b.dib && b.pixels != 0 => Some(b.pixels),
        _ => None,
    };
    drop(state);
    if let Some(bits) = dib_bits {
        const MEM_RELEASE: u32 = 0x8000;
        crate::kernel32::VirtualFree(ctx, crate::Ptr::new(bits), 0, MEM_RELEASE);
    }
    // A device bitmap's pixels (Wine: dlls/win32u/bitmap.c BITMAP_DeleteObject frees bmBits).
    if let Some(block) = take_heap_pixels(ho) {
        crate::kernel32::lock()
            .process_heap
            .free(&mut ctx.memory, block);
    }
    true
}

#[win32_derive::dllexport]
pub fn GetStockObject(ctx: &mut Context, i: Result<GetStockObjectArg, u32>) -> HGDIOBJ {
    // Wine: dlls/gdi32/objects.c GetStockObject: the system objects, which DeleteObject keeps
    // (win32u gdiobj.c make_gdi_object_system).
    // One handle per stock object, made on first use (issue 1004: each call made a new brush or
    // pen, a leak per frame for programs that ask every frame).
    static MADE: std::sync::Mutex<[u32; 20]> = std::sync::Mutex::new([0; 20]);
    let slot = i.as_ref().ok().map(|&i| i as usize);
    let mut made = MADE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(&h) = slot.and_then(|s| made.get(s)).filter(|&&h| h != 0) {
        return HGDIOBJ::from_raw(h);
    }
    let h = stock_object(ctx, i);
    if !h.is_null() {
        stock().insert(h.to_raw());
        if let Some(m) = slot.and_then(|s| made.get_mut(s)) {
            *m = h.to_raw();
        }
    }
    h
}

// Wine: dlls/win32u/gdiobj.c GetStockObject (the objects init_gdi_objects makes).
fn stock_object(_ctx: &mut Context, i: Result<GetStockObjectArg, u32>) -> HGDIOBJ {
    use GetStockObjectArg::*;
    // No such stock object: NULL, as Windows answers.
    let Ok(i) = i else {
        log::warn!("GetStockObject({i:?}): no such object");
        return HGDIOBJ::null();
    };
    let object = match i {
        WHITE_BRUSH | NULL_BRUSH | DC_BRUSH => {
            Object::Brush(Brush(COLORREF::from_rgb(0xff, 0xff, 0xff)))
        }
        LTGRAY_BRUSH => Object::Brush(Brush(COLORREF::from_rgb(0xc0, 0xc0, 0xc0))),
        GRAY_BRUSH => Object::Brush(Brush(COLORREF::from_rgb(0x80, 0x80, 0x80))),
        DKGRAY_BRUSH => Object::Brush(Brush(COLORREF::from_rgb(0x40, 0x40, 0x40))),
        BLACK_BRUSH => Object::Brush(Brush(COLORREF::from_rgb(0x00, 0x00, 0x00))),
        WHITE_PEN => Object::Pen(Pen(COLORREF::from_rgb(0xff, 0xff, 0xff))),
        BLACK_PEN | NULL_PEN | DC_PEN => Object::Pen(Pen(COLORREF::from_rgb(0, 0, 0))),
        DEFAULT_PALETTE => return default_palette(),
        // The fonts: the same handle each time. Wine: dlls/win32u/gdiobj.c init_gdi_objects
        OEM_FIXED_FONT | ANSI_FIXED_FONT | ANSI_VAR_FONT | SYSTEM_FONT | DEVICE_DEFAULT_FONT
        | SYSTEM_FIXED_FONT | DEFAULT_GUI_FONT => {
            return gdi32::stock_font(&mut gdi32::lock(), i as u32);
        }
    };
    gdi32::lock().objects.add(object)
}

#[win32_derive::dllexport]
pub fn SelectObject(_ctx: &mut Context, hdc: HDC, h: HGDIOBJ) -> HGDIOBJ {
    // Wine: dlls/gdi32/objects.c SelectObject: an unknown DC is NULL with ERROR_INVALID_HANDLE
    // (gdi32/dc.c get_dc_attr); an unknown object selects nothing (NULL).
    let state = &mut *gdi32::lock();
    if state.dcs.get(hdc).is_none() {
        crate::kernel32::set_last_error(6); // ERROR_INVALID_HANDLE
        return HGDIOBJ::null();
    }
    if h.is_null_or_invalid() {
        log::warn!("SelectObject: ignoring null select, likely from a prior stub");
        return HGDIOBJ::null();
    }
    if let Some(Object::Font(_)) = state.objects.get(h) {
        return gdi32::select_font(state, hdc, h);
    }
    let (Some(dc), Some(object)) = (state.dcs.get_mut(hdc), state.objects.get(h)) else {
        return HGDIOBJ::null();
    };
    match object {
        Object::Bitmap(bitmap) => {
            let prev = dc.bitmap.0;
            dc.bitmap = (h, bitmap.clone());
            prev
        }
        Object::Pen(pen) => {
            let prev = dc.pen.0;
            dc.pen = (h, pen.clone());
            prev
        }
        // Brushes don't affect anything drawn here.
        Object::Brush(_) => HGDIOBJ::null(),
        Object::Font(_) => HGDIOBJ::null(), // select_font, above
        // SelectPalette selects palettes.
        Object::Palette(_) => HGDIOBJ::null(),
    }
}

/// The palette each DC has selected (SelectPalette), by DC handle; the default palette when none.
static SELECTED_PALETTES: std::sync::Mutex<Vec<(HDC, HGDIOBJ)>> = std::sync::Mutex::new(Vec::new());

// provenance: wine-data/fact dlls/gdi32/objects.c (default palette entries, ~lines 770-790) (borderline: see plans/PROVENANCE_INVENTORY.md)
/// DEFAULT_PALETTE: the 20 static colors.
pub(crate) fn default_palette() -> HGDIOBJ {
    static DEFAULT: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    let raw = *DEFAULT.get_or_init(|| {
        const STATIC: [u32; 20] = [
            0x000000, 0x000080, 0x008000, 0x008080, 0x800000, 0x800080, 0x808000, 0xc0c0c0,
            0xc0dcc0, 0xf0caa6, 0xf0fbff, 0xa4a0a0, 0x808080, 0x0000ff, 0x00ff00, 0x00ffff,
            0xff0000, 0xff00ff, 0xffff00, 0xffffff,
        ];
        gdi32::lock()
            .objects
            .add(Object::Palette(STATIC.to_vec()))
            .to_raw()
    });
    HGDIOBJ::from_raw(raw)
}

/// LOGPALETTE: palVersion (0x300), palNumEntries, then the entries.
#[win32_derive::dllexport]
pub fn CreatePalette(ctx: &mut Context, plpal: u32) -> HGDIOBJ {
    let n = ctx.memory.read::<u16>(plpal + 2) as u32;
    let entries = (0..n)
        .map(|i| ctx.memory.read::<u32>(plpal + 4 + i * 4))
        .collect();
    gdi32::lock().objects.add(Object::Palette(entries))
}

/// Entries `iStart..iStart + cEntries` into `pPalEntries`; with a null buffer, how many the
/// palette has. 0 on failure.
#[win32_derive::dllexport]
pub fn GetPaletteEntries(
    ctx: &mut Context,
    hpal: HGDIOBJ,
    iStart: u32,
    cEntries: u32,
    pPalEntries: u32,
) -> u32 {
    let state = gdi32::lock();
    let Some(Object::Palette(entries)) = state.objects.get(hpal) else {
        return 0;
    };
    if pPalEntries == 0 {
        return entries.len() as u32;
    }
    let got = entries.iter().skip(iStart as usize).take(cEntries as usize);
    let mut n = 0;
    for (i, e) in got.enumerate() {
        ctx.memory.write::<u32>(pPalEntries + i as u32 * 4, *e);
        n += 1;
    }
    n
}

#[win32_derive::dllexport]
pub fn SetPaletteEntries(
    ctx: &mut Context,
    hpal: HGDIOBJ,
    iStart: u32,
    cEntries: u32,
    pPalEntries: u32,
) -> u32 {
    let mut state = gdi32::lock();
    let Some(Object::Palette(entries)) = state.objects.get_mut(hpal) else {
        return 0;
    };
    let mut n = 0;
    for i in 0..cEntries {
        let Some(e) = entries.get_mut((iStart + i) as usize) else {
            break;
        };
        *e = ctx.memory.read::<u32>(pPalEntries + i * 4);
        n += 1;
    }
    n
}

/// The DC's previous palette (the default palette at first), or null if `hpal` isn't one.
#[win32_derive::dllexport]
pub fn SelectPalette(_ctx: &mut Context, hdc: HDC, hpal: HGDIOBJ, _bForceBkgd: bool) -> HGDIOBJ {
    if !matches!(gdi32::lock().objects.get(hpal), Some(Object::Palette(_))) {
        return HGDIOBJ::null();
    }
    let default = default_palette();
    let mut selected = SELECTED_PALETTES.lock().unwrap();
    let prev = match selected.iter_mut().find(|(dc, _)| *dc == hdc) {
        Some((_, p)) => std::mem::replace(p, hpal),
        None => {
            selected.push((hdc, hpal));
            default
        }
    };
    prev
}

/// How many entries of the selected palette changed the system palette: none (the screen's
/// colors are DirectDraw's palette, or true color).
#[win32_derive::dllexport]
pub fn RealizePalette(_ctx: &mut Context, _hdc: HDC) -> u32 {
    0
}

#[cfg(test)]
mod tests {
    use super::bitmap_object;
    use crate::bitmap_format::Bitmap;

    fn u32_at(v: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(v[at..at + 4].try_into().unwrap())
    }

    // provenance: wine-data dlls/gdi32/tests/bitmap.c test_dib_info (lines 259-330) (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
    /// Wine's gdi32 bitmap.c test_dib_info: a DIB section's BITMAP has its bits and 4-byte
    /// rows; a DDB's has no bits and 2-byte rows; a DIBSECTION for an 84-byte buffer.
    #[test]
    fn get_object_bitmaps_as_wine() {
        let mut dib = Bitmap::new_simple(3, 5, 0x1000);
        dib.bit_count = 24;
        dib.dib = true;
        let (n, v) = bitmap_object(&dib, 24, 0x2000);
        assert_eq!((n, v.len()), (24, 24));
        assert_eq!((u32_at(&v, 4), u32_at(&v, 8), u32_at(&v, 12)), (3, 5, 12));
        assert_eq!(u32_at(&v, 20), 0x1000);
        let (n, v) = bitmap_object(&dib, 84, 0x2000);
        assert_eq!((n, v.len()), (84, 84));
        assert_eq!((u32_at(&v, 24), u32_at(&v, 32)), (40, 5));
        assert_eq!(u32_at(&v, 44), 60); // biSizeImage
        let ddb = Bitmap::new_simple(3, 5, 0x1000);
        let (n, v) = bitmap_object(&ddb, 84, 0x2000);
        assert_eq!((n, u32_at(&v, 12), u32_at(&v, 20)), (24, 12, 0));
        assert_eq!(bitmap_object(&ddb, 23, 0x2000).0, 0);
        assert_eq!(bitmap_object(&ddb, 0, 0).0, 24);
    }
}

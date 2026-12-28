// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// select_object follows Wine's dlls/win32u/bitmap.c; the rest is this project's.
// See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/win32u/bitmap.c:
//   Copyright 1993 Alexandre Julliard
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
// default_palette, get_object_bitmaps_as_wine restate Wine's test data (found by the provenance
// review, issue 628 follow-up); the rest is this project's.
// Wine 12.0-rc1 dlls/gdi32/objects.c:
//   Copyright 1993 Alexandre Julliard
//   Copyright 2021 Jacek Caban for CodeWeavers
// Wine 12.0-rc1 dlls/gdi32/tests/bitmap.c:
//   Copyright 2004 Huw Davies
//   Copyright 2006 Dmitry Timoshkov
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)
use std::sync::Arc;

use runtime::Context;

use crate::gdi32::{self, Bitmap, COLORREF, HBITMAP, HDC, HGDIOBJ, HPEN};

#[derive(Debug, Clone)]
pub struct Brush(pub COLORREF);

#[derive(Debug, Clone)]
pub struct Pen(pub COLORREF);

// Wine: dlls/gdi32/objects.c CreatePen (a style outside PS_SOLID..PS_INSIDEFRAME is PS_SOLID),
// dlls/win32u/pen.c NtGdiCreatePen (PS_NULL is the stock NULL_PEN). stroke.rs draws the styles
// and widths.
#[win32_derive::dllexport(nolock)]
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
    // Its LOGPEN as Wine's create_pen keeps it (pen.rs).
    gdi32::create_pen(style, cWidth, color)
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
    /// A region (regions.rs).
    Region(crate::region::Region),
    /// A closed metafile, WMF or EMF (metafile.rs).
    Metafile(std::sync::Arc<super::metafile::MetafileBits>),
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
    // A DirectDraw surface's DC: its pitch (Wine: dlls/win32u/dib.c
    // NtGdiDdDDICreateDCFromMemory, bmWidthBytes = desc->Pitch; issue 1330).
    let stride = if let Some(pitch) = bitmap.pitch {
        pitch
    } else if bitmap.dib {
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
    // A DirectDraw surface's DC: every 16-bit format is BI_BITFIELDS with its masks (Wine:
    // dlls/win32u/dib.c NtGdiDdDDICreateDCFromMemory's format table, X1R5G5B5 included;
    // ddraw1.c test_getdc:11660). A CreateDIBSection one: only masks other than 5-5-5.
    let bitfields =
        bpp == 16 && (bitmap.foreign_bits || bitmap.masks != crate::bitmap_format::MASKS_555);
    put(&mut v, if bitfields { 3 } else { 0 }); // biCompression: BI_BITFIELDS or BI_RGB
    // biSizeImage: a DirectDraw surface's DC (bits it doesn't own) reports 0, as Wine's
    // ddraw7.c test_getdc (14369) has it; a CreateDIBSection one its bits' size.
    put(
        &mut v,
        if bitmap.foreign_bits {
            0
        } else {
            stride.saturating_mul(bitmap.height)
        },
    );
    put(&mut v, 0);
    put(&mut v, 0);
    put(&mut v, bitmap.palette.len() as u32); // biClrUsed
    // biClrImportant: a DirectDraw surface's DC has its palette's size there too (Wine:
    // NtGdiDdDDICreateDCFromMemory, 256 for P8; 0 for the formats test_getdc checks).
    put(
        &mut v,
        if bitmap.foreign_bits {
            bitmap.palette.len() as u32
        } else {
            0
        },
    );
    for m in if bitfields { bitmap.masks } else { [0; 3] } {
        put(&mut v, m);
    }
    put(&mut v, 0); // dshSection: not from a file mapping
    put(&mut v, 0); // dsOffset
    (DIBSECTION_SIZE, v)
}

/// The bytes of `v` from `at` to `end`, appended to `to`.
fn append(to: &mut Vec<u8>, v: &[u8], at: usize, end: usize) {
    to.extend_from_slice(v.get(at..end).unwrap_or_default());
}

/// GetObject of a bitmap for a 64-bit program: BITMAP is 32 bytes (bmBits, 8 bytes, at +24)
/// and DIBSECTION 104 (dsBmih at +32, dsBitfields at +72, dshSection, 8 bytes, at +88,
/// dsOffset at +96). Recording: testdata/layouts3.w64.wine.txt, "BITMAP", "DIBSECTION".
fn bitmap_object64(bitmap: &crate::bitmap_format::Bitmap, count: u32, out: u32) -> (u32, Vec<u8>) {
    // The count that stands for the same amount of the 32-bit layout.
    let count32 = if count >= 104 {
        84
    } else if count >= 32 {
        24
    } else {
        0
    };
    let (n, v) = bitmap_object(bitmap, count32, out);
    let (n, size) = match n {
        24 => (32, 32),
        84 => (104, 104),
        _ => return (n, v),
    };
    if v.is_empty() {
        return (n, v);
    }
    let mut wide = Vec::with_capacity(size);
    append(&mut wide, &v, 0, 20); // bmType .. bmBitsPixel
    wide.resize(24, 0);
    append(&mut wide, &v, 20, 24); // bmBits
    wide.resize(32, 0);
    if n == 104 {
        append(&mut wide, &v, 24, 76); // dsBmih, dsBitfields
        wide.resize(88, 0);
        append(&mut wide, &v, 76, 80); // dshSection
        wide.resize(96, 0);
        append(&mut wide, &v, 80, 84); // dsOffset
        wide.resize(104, 0);
    }
    (n, wide)
}

/// GetObject of a brush for a 64-bit program: LOGBRUSH is 16 bytes, lbHatch 8 of them.
fn brush_object64(handle: HGDIOBJ, count: u32) -> Option<(u32, Vec<u8>)> {
    let (_, mut v) = gdi32::brush_object(handle, u32::MAX)?;
    v.resize(16, 0);
    let n = count.min(16);
    v.truncate(n as usize);
    Some((n, v))
}

/// GetObject of a pen for a 64-bit program. LOGPEN is the same; an EXTLOGPEN is 4 bytes longer
/// (elpHatch is 8 bytes, so the entries start at +28). Wine: dlls/gdi32/tests/pen.c, the
/// sizes are offsetof(EXTLOGPEN, elpStyleEntry[n]).
fn pen_object64(handle: HGDIOBJ, count: u32, has_buffer: bool) -> Option<(u32, Vec<u8>)> {
    // An EXTLOGPEN without entries, 32-bit: what is at least this long is one.
    const EXTLOGPEN32: u32 = 24;
    // sizeof(EXTLOGPEN) for a 64-bit program.
    const EXTLOGPEN64: u32 = 32;
    // A plain pen is described as an EXTLOGPEN (PS_NULL only) at exactly that size; at every
    // other one, the 32-bit struct's sizes too, as a LOGPEN.
    let plain = gdi32::pen_object(handle, 0, false)?.0 < EXTLOGPEN32;
    if plain && count != EXTLOGPEN64 {
        let (n, v) = gdi32::pen_object(handle, count, has_buffer)?;
        if n >= EXTLOGPEN32 {
            return gdi32::pen_object(handle, 16, has_buffer);
        }
        return Some((n, v));
    }
    let (n, v) = gdi32::pen_object(handle, count.saturating_sub(4), has_buffer)?;
    if n >= EXTLOGPEN32 {
        let mut wide = Vec::with_capacity(v.len().saturating_add(4));
        if !v.is_empty() {
            append(&mut wide, &v, 0, 20); // .. elpHatch
            wide.resize(24, 0);
            append(&mut wide, &v, 20, v.len()); // elpNumEntries, elpStyleEntry
        }
        return Some((n.saturating_add(4), wide));
    }
    let (n, v) = gdi32::pen_object(handle, count, has_buffer)?;
    if n >= EXTLOGPEN32 {
        // The buffer holds the 32-bit EXTLOGPEN and not this one.
        return Some((0, Vec::new()));
    }
    Some((n, v))
}

fn get_object(ctx: &mut Context, handle: HGDIOBJ, count: u32, out: u32, ansi: bool) -> u32 {
    let wide = ctx.cpu.long_mode();
    // Wine: dlls/win32u/brush.c BRUSH_GetObject (the whole LOGBRUSH's size for a NULL buffer).
    let brush_count = if out == 0 { u32::MAX } else { count };
    let brush = if wide {
        brush_object64(handle, brush_count)
    } else {
        gdi32::brush_object(handle, brush_count)
    };
    if let Some((n, bytes)) = brush {
        if out != 0 && !bytes.is_empty() && !crate::guest::write_bytes(&mut ctx.memory, out, &bytes)
        {
            return 0;
        }
        return n;
    }
    // Wine: dlls/win32u/pen.c PEN_GetObject (pen.rs). A buffer the program can't have (the
    // null page) is 0, ERROR_NOACCESS (gdi32 tests gdiobj.c 87-91).
    let pen = if wide {
        pen_object64(handle, count, out != 0)
    } else {
        gdi32::pen_object(handle, count, out != 0)
    };
    if let Some((n, bytes)) = pen {
        if out != 0 && !bytes.is_empty() && !crate::guest::write_user(&mut ctx.memory, out, &bytes)
        {
            crate::kernel32::set_last_error(998); // ERROR_NOACCESS
            return 0;
        }
        return n;
    }
    let state = gdi32::lock();
    // Bitmaps, fonts, brushes and pens are described; other objects aren't yet (0, as for an
    // invalid handle).
    let (ret, bytes) = match state.objects.get(handle) {
        Some(Object::Bitmap(bitmap)) if wide => bitmap_object64(bitmap, count, out),
        Some(Object::Bitmap(bitmap)) => bitmap_object(bitmap, count, out),
        Some(Object::Font(raw)) => gdi32::font_object(raw, count, out, ansi),
        _ => {
            crate::faked::faked!("gdi32", "GetObject of a palette or region: 0");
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
#[win32_derive::dllexport(nolock)]
pub fn GetObjectA(ctx: &mut Context, handle: HGDIOBJ, c: i32, pv: u32) -> u32 {
    get_object(ctx, handle, c.max(0) as u32, pv, true)
}

// Wine: dlls/gdi32/objects.c GetObjectW
#[win32_derive::dllexport(nolock)]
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

/// Creates the stock 1x1 monochrome default bitmap (Wine's STOCK_LAST + 1, DEFAULT_BITMAP)
/// during gdi32 State initialization so every memory DC and 0-size bitmap call shares it.
pub(crate) fn init_default_bitmap(objects: &mut crate::handle::Handles<Object>) -> HBITMAP {
    let bitmap = Bitmap {
        width: 1,
        height: 1,
        is_bottom_up: false,
        bit_count: 1,
        palette: Box::new([COLORREF::default()]),
        pixels: 0,
        bgrx: false,
        masks: crate::bitmap_format::MASKS_555,
        bitfields: false,
        dib: false,
        foreign_bits: false,
        pitch: None,
    };
    let h = objects.add(Object::Bitmap(Arc::new(bitmap)));
    stock().insert(h.to_raw());
    h
}

/// The default bitmap (Wine's stock object STOCK_LAST + 1, DEFAULT_BITMAP: 1x1 monochrome),
/// one handle, a stock object.
pub(crate) fn default_bitmap() -> HGDIOBJ {
    gdi32::lock().default_bitmap
}

/// Wine: dlls/win32u/gdiobj.c NtGdiDeleteObjectApp: an unknown handle is FALSE (no last error);
/// a stock object is kept (TRUE); one selected into a DC (a released cache DC included) answers
/// TRUE and is deleted when the last DC deselects it or goes (a palette too, though Wine deletes
/// a selected palette at once: faked!); one selected only into a WMF DC is deleted at once, as
/// Wine's client-side metafile DC takes no selcount; HMETAFILE/HENHMETAFILE answer TRUE and stay;
/// a DIB section's bits are released (dib.c dib_DeleteObject's NtFreeVirtualMemory). A DC handle
/// is deleted as DeleteDC deletes it.
#[win32_derive::dllexport(nolock)]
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
    // Wine: HMETAFILE and HENHMETAFILE are client objects (gdi32 metafile.c/enhmetafile.c
    // NtGdiCreateClientObj) with no gdi_obj_funcs, so win32u gdiobj.c NtGdiDeleteObjectApp
    // answers TRUE and frees nothing: the handle stays valid and a disk metafile's file stays
    // held until DeleteMetaFile/DeleteEnhMetaFile.
    if let Some(Object::Metafile(_)) = state.objects.get(ho) {
        return true;
    }
    super::metafile::forget_object(&mut state, ho);
    // Wine: win32u gdiobj.c NtGdiDeleteObjectApp: an object selected into a DC (selcount) is
    // marked deleted and answers TRUE; it stays valid, and usable, until no DC has it selected
    // (GDI_dec_ref_count then deletes it: reap_deferred_deletes).
    if is_selected(&state, ho) {
        if matches!(state.objects.get(ho), Some(Object::Palette(_))) {
            crate::faked::faked!(
                "gdi32",
                "DeleteObject of a selected palette: kept until deselected (Wine deletes it at once)"
            );
        }
        let mut pending = PENDING_DELETE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !pending.contains(&ho) {
            pending.push(ho);
        }
        return true;
    }
    // A DIB over memory it doesn't own (a DirectDraw surface's DC: Wine's
    // NtGdiDdDDICreateDCFromMemory bitmap, whose memory_dib_DeleteObject frees only the handle)
    // keeps its pixels; a DIB section's are released (Wine: dlls/win32u/dib.c DIB_DeleteObject).
    gdi32::forget_logbrush(ho);
    gdi32::forget_logpen(ho);
    gdi32::forget_pen_pattern(ho);
    let dib_bits = match state.objects.remove(ho) {
        Some(Object::Bitmap(b)) if b.dib && !b.foreign_bits && b.pixels != 0 => Some(b.pixels),
        _ => None,
    };
    let heap_bits = take_heap_pixels(ho);
    let mut to_free = state.take_unpinned_retired();
    if let Some(bits) = dib_bits
        && state.retire_pixels(bits, gdi32::RetiredPixels::VirtualAlloc)
    {
        to_free.push((bits, gdi32::RetiredPixels::VirtualAlloc));
    }
    if let Some(block) = heap_bits
        && state.retire_pixels(block, gdi32::RetiredPixels::ProcessHeap)
    {
        to_free.push((block, gdi32::RetiredPixels::ProcessHeap));
    }
    drop(state);
    gdi32::free_retired_pixels(ctx, to_free);
    true
}

#[win32_derive::dllexport(nolock)]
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
    let null_brush = matches!(i, Ok(GetStockObjectArg::NULL_BRUSH));
    let h = stock_object(ctx, i);
    if !h.is_null() {
        stock().insert(h.to_raw());
        // The stock pens' LOGPENs (Wine: dlls/win32u/gdiobj.c init_gdi_objects create_pen).
        let white = COLORREF::from_rgb(0xff, 0xff, 0xff);
        match i {
            Ok(GetStockObjectArg::WHITE_PEN) => gdi32::note_stock_pen(h, gdi32::PS_SOLID, white),
            Ok(GetStockObjectArg::BLACK_PEN | GetStockObjectArg::DC_PEN) => {
                gdi32::note_stock_pen(h, gdi32::PS_SOLID, COLORREF::default())
            }
            Ok(GetStockObjectArg::NULL_PEN) => {
                gdi32::note_stock_pen(h, gdi32::PS_NULL, COLORREF::default())
            }
            _ => {}
        }
        if null_brush {
            // Wine: dlls/win32u/gdiobj.c init_gdi_objects (NULL_BRUSH: BS_NULL, colour 0).
            gdi32::note_logbrush(
                h,
                gdi32::LogBrush {
                    style: 1,
                    color: 0,
                    hatch: 0,
                },
            );
        }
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

/// Objects DeleteObject deferred because a DC had them selected.
static PENDING_DELETE: std::sync::Mutex<Vec<HGDIOBJ>> = std::sync::Mutex::new(Vec::new());

/// What the released (disabled) cache DCs still have selected. user32 takes such a DC out of
/// gdi32's table (DCHF_DISABLEDC), but Wine keeps the DC and its selcount, so an object it holds
/// stays alive (DCX_NORESETATTRS keeps the selections) until the DC is got again and deselects it.
static PARKED: std::sync::Mutex<Vec<(HDC, [HGDIOBJ; 4])>> = std::sync::Mutex::new(Vec::new());

/// user32 disabled `hdc` (a released cache DC): remember what it holds. Lock order: gdi32, then
/// PARKED (as is_selected).
pub(crate) fn park_selections(hdc: HDC, dc: &gdi32::DC) {
    let held = [
        HGDIOBJ::from_raw(dc.bitmap.0.to_raw()),
        dc.pen.0,
        dc.font,
        dc.brush,
    ];
    let mut parked = PARKED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    parked.retain(|&(h, _)| h != hdc);
    parked.push((hdc, held));
}

/// user32 enabled `hdc` again: it is back in gdi32's table, which is_selected looks at.
pub(crate) fn unpark_selections(hdc: HDC) {
    PARKED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .retain(|&(h, _)| h != hdc);
}

/// Whether a DC has `h` selected (its bitmap, pen, brush, font or palette), a released cache
/// DC included. A WMF DC doesn't count: Wine's METADC_SelectObject is client side and takes no
/// selcount, so DeleteObject frees the object at once (metadc.c METADC_DeleteObject keeps only
/// its record slot).
fn is_selected(state: &gdi32::State, h: HGDIOBJ) -> bool {
    state.dcs.iter().any(|(_, dc)| {
        !matches!(
            dc.meta.as_deref(),
            Some(super::metafile::Recorder::Wmf { .. })
        ) && (dc.bitmap.0 == h || dc.pen.0 == h || dc.font == h || dc.brush == h)
    }) || PARKED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .any(|(_, held)| held.contains(&h))
        || SELECTED_PALETTES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .any(|&(_, p)| p == h)
}

/// Wine: win32u gdiobj.c GDI_dec_ref_count: a deferred DeleteObject runs once no DC has the
/// object selected any more (after a selection replaces it or its DC goes).
pub(crate) fn reap_deferred_deletes(ctx: &mut Context) {
    let due: Vec<HGDIOBJ> = {
        let state = gdi32::lock();
        let mut pending = PENDING_DELETE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if pending.is_empty() {
            return;
        }
        let (due, kept): (Vec<HGDIOBJ>, Vec<HGDIOBJ>) =
            pending.iter().partition(|&&h| !is_selected(&state, h));
        *pending = kept;
        due
    };
    for h in due {
        DeleteObject(ctx, h);
    }
}

/// SelectObject: the object selected into the DC, the previous one returned; objects deleted
/// while selected are freed once deselected.
// Wine: dlls/gdi32/objects.c SelectObject; dlls/win32u/gdiobj.c GDI_dec_ref_count (a pending
// delete happens when the last selection goes)
#[win32_derive::dllexport(nolock)]
pub fn SelectObject(ctx: &mut Context, hdc: HDC, h: HGDIOBJ) -> HGDIOBJ {
    let prev = select_object(ctx, hdc, h);
    reap_deferred_deletes(ctx);
    prev
}

// provenance: wine-port dlls/win32u/bitmap.c NtGdiSelectBitmap (LGPL-2.1-or-later)
fn select_object(ctx: &mut Context, hdc: HDC, h: HGDIOBJ) -> HGDIOBJ {
    // Wine: dlls/gdi32/objects.c SelectObject: an unknown DC is NULL with ERROR_INVALID_HANDLE
    // (gdi32/dc.c get_dc_attr); an unknown object selects nothing (NULL).
    // A new DC's brush, handed back by its first brush selection (before the lock: GetStockObject
    // takes it).
    let white = GetStockObject(ctx, Ok(GetStockObjectArg::WHITE_BRUSH));
    // Likewise its pen, the stock BLACK_PEN (Wine: dlls/win32u/dc.c set_initial_dc_state;
    // gdi32 tests gdiobj.c 60-63: the first pen selection answers it).
    let black = GetStockObject(ctx, Ok(GetStockObjectArg::BLACK_PEN));
    super::metafile::note_unrecorded(hdc, true);
    let mut state = gdi32::lock();
    if state.dcs.get(hdc).is_none() {
        crate::kernel32::set_last_error(6); // ERROR_INVALID_HANDLE
        return HGDIOBJ::null();
    }
    if h.is_null_or_invalid() {
        log::warn!("SelectObject: ignoring null select, likely from a prior stub");
        return HGDIOBJ::null();
    }
    // Wine: dlls/gdi32/metadc.c METADC_SelectObject: a WMF DC selects pens, brushes and fonts;
    // anything else is NULL with ERROR_INVALID_FUNCTION.
    if state.dcs.get(hdc).is_some_and(|dc| {
        matches!(
            dc.meta.as_deref(),
            Some(super::metafile::Recorder::Wmf { .. })
        )
    }) && !matches!(
        state.objects.get(h),
        Some(Object::Pen(_) | Object::Brush(_) | Object::Font(_))
    ) {
        crate::kernel32::set_last_error(1); // ERROR_INVALID_FUNCTION
        return HGDIOBJ::null();
    }
    if let Some(Object::Font(_)) = state.objects.get(h) {
        return gdi32::select_font(&mut state, hdc, h);
    }
    if matches!(state.objects.get(h), Some(Object::Bitmap(_))) {
        let (is_non_mem, need_bpp_check) = {
            let (Some(dc), Some(Object::Bitmap(bitmap))) =
                (state.dcs.get(hdc), state.objects.get(h))
            else {
                return HGDIOBJ::null();
            };
            // Wine: dlls/win32u/bitmap.c NtGdiSelectBitmap: bitmaps can only be selected into
            // memory DCs (OBJ_MEMDC), never display, window or metafile DCs (bitmap.c:2667,
            // dc.c:783).
            let non_mem = dc.display || dc.hwnd != 0 || dc.meta.is_some();
            // Only query display BITSPIXEL for non-1bpp/non-32bpp DDBs (avoid hot-path lock).
            let need_bpp = !bitmap.dib && bitmap.bit_count != 1 && bitmap.bit_count != 32;
            (non_mem, need_bpp)
        };
        if is_non_mem {
            return HGDIOBJ::null();
        }
        // Release gdi32::lock() before checking user32 DCEs (e.g. detached CS_CLASSDC) or
        // display caps so lock ordering matches user32::dce.
        drop(state);
        if crate::user32::dce::is_dce(hdc) {
            return HGDIOBJ::null();
        }
        let dc_bpp = if need_bpp_check {
            Some(u8::try_from(gdi32::device_caps(gdi32::GetDeviceCapsArg::BITSPIXEL)).unwrap_or(32))
        } else {
            None
        };
        let mut guard = gdi32::lock();
        let state = &mut *guard;
        let (Some(dc), Some(Object::Bitmap(bitmap))) =
            (state.dcs.get_mut(hdc), state.objects.get(h))
        else {
            return HGDIOBJ::null();
        };
        if dc.display || dc.hwnd != 0 || dc.meta.is_some() {
            return HGDIOBJ::null();
        }
        if h == dc.bitmap.0 {
            return h;
        }
        // Wine: dlls/win32u/bitmap.c NtGdiSelectBitmap: a DDB must be monochrome (1 bpp) or
        // match the DC's color depth (DIB sections of any depth are accepted; bitmap.c:2719).
        // Also accept 32 bpp because CreateCompatibleBitmap builds 32-bit bitmaps even when
        // BITSPIXEL is configured to a lower depth.
        if let Some(dc_bpp) = dc_bpp
            && !bitmap.dib
            && bitmap.bit_count != 1
            && bitmap.bit_count != dc_bpp
            && bitmap.bit_count != 32
        {
            return HGDIOBJ::null();
        }
        let prev = dc.bitmap.0;
        dc.bitmap = (h, bitmap.clone());
        // Wine: NtGdiSelectBitmap sets vis_rect to the bitmap and DC_InitDC updates the
        // transforms (an RTL layout mirrors in the new width).
        dc.mapping.vis_width = i32::try_from(bitmap.width).unwrap_or(i32::MAX);
        return prev;
    }
    let state = &mut *state;
    let (Some(dc), Some(object)) = (state.dcs.get_mut(hdc), state.objects.get(h)) else {
        return HGDIOBJ::null();
    };
    match object {
        Object::Bitmap(_) => HGDIOBJ::null(), // handled above
        Object::Pen(pen) => {
            let prev = dc.pen.0;
            dc.pen = (h, pen.clone());
            if prev.is_null() { black } else { prev }
        }
        // Wine: dlls/win32u/brush.c NtGdiSelectBrush: the previous brush (PatBlt fills with it).
        Object::Brush(_) => {
            let prev = std::mem::replace(&mut dc.brush, h);
            if prev.is_null() { white } else { prev }
        }
        Object::Font(_) => HGDIOBJ::null(), // select_font, above
        // SelectPalette selects palettes.
        Object::Palette(_) => HGDIOBJ::null(),
        Object::Region(r) => {
            let rtl = (dc.mapping.layout & gdi32::LAYOUT_RTL != 0).then_some(dc.mapping.vis_width);
            super::select_region(hdc, r, rtl)
        }
        // A metafile isn't selected (Wine: no select function for OBJ_METAFILE).
        Object::Metafile(_) => HGDIOBJ::null(),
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
        let h = gdi32::lock().objects.add(Object::Palette(STATIC.to_vec()));
        // A stock object from the start, whoever makes it first (GetStockObject, or a DC's
        // palette asked for): DeleteObject keeps it (issue 1861).
        make_stock(h);
        h.to_raw()
    });
    HGDIOBJ::from_raw(raw)
}

/// The PALETTEENTRYs at `addr`, `n` of them; None when they aren't guest memory.
fn guest_entries(ctx: &Context, addr: u32, n: u32) -> Option<Vec<u32>> {
    let len = usize::try_from(n).ok()?.checked_mul(4)?;
    let b = crate::guest::user_bytes(&ctx.memory, addr, len)?;
    Some(
        b.chunks_exact(4)
            .filter_map(|c| <[u8; 4]>::try_from(c).ok())
            .map(u32::from_le_bytes)
            .collect(),
    )
}

/// LOGPALETTE: palVersion (0x300), palNumEntries, then the entries. Wine: dlls/gdi32/objects.c
/// CreatePalette (NULL is NULL) and dlls/win32u/palette.c NtGdiCreatePaletteInternal. An
/// unreadable LOGPALETTE fails (issue 1008: it was read unchecked).
#[win32_derive::dllexport(nolock)]
pub fn CreatePalette(ctx: &mut Context, plpal: u32) -> HGDIOBJ {
    if plpal == 0 {
        return HGDIOBJ::null();
    }
    let entries = crate::guest::user_bytes(&ctx.memory, plpal, 4)
        .and_then(|h| h.get(2..4))
        .and_then(|n| <[u8; 2]>::try_from(n).ok())
        .map(|n| u32::from(u16::from_le_bytes(n)))
        .and_then(|n| guest_entries(ctx, plpal.checked_add(4)?, n));
    let Some(entries) = entries else {
        crate::guest::bad_pointer("CreatePalette", plpal);
        return HGDIOBJ::null();
    };
    gdi32::lock().objects.add(Object::Palette(entries))
}

/// Wine: dlls/win32u/palette.c get_palette_entries: a count of 0 is the palette's size
/// (whatever the buffer); else the count clipped to the palette, copied when there's a buffer
/// (none from a start past the end). Issue 1008: the arithmetic was unchecked.
#[win32_derive::dllexport(nolock)]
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
    let n = u32::try_from(entries.len()).unwrap_or(u32::MAX);
    if cEntries == 0 {
        return n;
    }
    let count = cEntries.min(n.saturating_sub(iStart));
    if pPalEntries == 0 {
        return count;
    }
    let out: Vec<u8> = entries
        .iter()
        .skip(iStart as usize)
        .take(count as usize)
        .flat_map(|e| e.to_le_bytes())
        .collect();
    drop(state);
    if !crate::guest::write_user(&mut ctx.memory, pPalEntries, &out) {
        crate::guest::bad_pointer("GetPaletteEntries", pPalEntries);
        return 0;
    }
    count
}

/// Wine: dlls/win32u/palette.c set_palette_entries: the default palette is 0, a start past the
/// end 0, the count clipped to the palette.
#[win32_derive::dllexport(nolock)]
pub fn SetPaletteEntries(
    ctx: &mut Context,
    hpal: HGDIOBJ,
    iStart: u32,
    cEntries: u32,
    pPalEntries: u32,
) -> u32 {
    if hpal == default_palette() {
        return 0;
    }
    let n = match gdi32::lock().objects.get(hpal) {
        Some(Object::Palette(entries)) => u32::try_from(entries.len()).unwrap_or(u32::MAX),
        _ => return 0,
    };
    if iStart >= n {
        return 0;
    }
    let count = cEntries.min(n.saturating_sub(iStart));
    let Some(new) = guest_entries(ctx, pPalEntries, count) else {
        crate::guest::bad_pointer("SetPaletteEntries", pPalEntries);
        return 0;
    };
    let mut state = gdi32::lock();
    let Some(Object::Palette(entries)) = state.objects.get_mut(hpal) else {
        return 0;
    };
    for (e, v) in entries.iter_mut().skip(iStart as usize).zip(new) {
        *e = v;
    }
    count
}

/// The DC's previous palette (the default palette at first), or null if `hpal` isn't one or
/// `hdc` isn't a DC. Wine: dlls/win32u/palette.c NtUserSelectPalette (issue 1003: an unknown
/// DC took an entry; the entries outlived their DCs).
#[win32_derive::dllexport(nolock)]
pub fn SelectPalette(ctx: &mut Context, hdc: HDC, hpal: HGDIOBJ, _bForceBkgd: bool) -> HGDIOBJ {
    // A metafile DC records it; a WMF DC answers TRUE (metafile.rs).
    if let Some(r) = super::metafile::record_select_palette(hdc, hpal) {
        return HGDIOBJ::from_raw(r);
    }
    {
        let gdi = gdi32::lock();
        if !matches!(gdi.objects.get(hpal), Some(Object::Palette(_))) || gdi.dcs.get(hdc).is_none()
        {
            return HGDIOBJ::null();
        }
    }
    let default = default_palette();
    let mut selected = SELECTED_PALETTES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut prev = default;
    selected.retain(|&(dc, pal)| {
        if dc == hdc {
            prev = pal;
        }
        dc != hdc
    });
    // (The default palette needs no entry: it is what a DC without one has.)
    if hpal != default {
        selected.push((hdc, hpal));
    }
    drop(selected);
    reap_deferred_deletes(ctx);
    prev
}

/// Entry `index` of the palette `hdc` has selected (the default palette when none), entry 0
/// past its end, as RGB. Wine: dlls/win32u/dibdrv/objects.c make_rgb_colorref's PALETTEINDEX
/// case (get_palette_entries of dc->hPalette, then of entry 0).
pub(crate) fn dc_palette_rgb(hdc: HDC, index: u16) -> u32 {
    let hpal = SELECTED_PALETTES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .find(|(dc, _)| *dc == hdc)
        .map(|&(_, p)| p);
    let hpal = hpal.unwrap_or_else(default_palette);
    match gdi32::lock().objects.get(hpal) {
        Some(Object::Palette(e)) => e
            .get(usize::from(index))
            .or(e.first())
            .map_or(0, |&e| e & 0x00ff_ffff),
        _ => 0,
    }
}

/// The palette `hdc` has selected, None for the default palette (or no DC).
pub(crate) fn dc_selected_palette(hdc: HDC) -> Option<HGDIOBJ> {
    SELECTED_PALETTES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .find(|(dc, _)| *dc == hdc)
        .map(|&(_, p)| p)
}

/// DC `hdc` is gone (DeleteDC, ReleaseDC): its palette is no longer selected.
pub(crate) fn forget_dc_palette(hdc: HDC) {
    SELECTED_PALETTES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .retain(|(dc, _)| *dc != hdc);
}

/// How many entries of the selected palette changed the system palette: none (the screen's
/// colors are DirectDraw's palette, or true color).
// Wine: dlls/gdi32/objects.c RealizePalette (METADC_RealizePalette, EMFDC_RealizePalette)
#[win32_derive::dllexport(nolock)]
pub fn RealizePalette(_ctx: &mut Context, hdc: HDC) -> u32 {
    // A metafile DC records it: WMF answers TRUE, EMF 0 (metafile.rs).
    super::metafile::record_realize_palette(hdc).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::bitmap_object;
    use crate::bitmap_format::Bitmap;

    fn u32_at(v: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(v[at..at + 4].try_into().unwrap())
    }

    // provenance: wine-data dlls/gdi32/tests/bitmap.c test_dib_info (lines 259-330) (borderline: see plans/PROVENANCE_INVENTORY.md)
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

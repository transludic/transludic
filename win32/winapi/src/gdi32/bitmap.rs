// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)
use std::sync::Arc;

use runtime::Context;

pub use crate::bitmap_format::Bitmap;
use crate::{
    HANDLE, Ptr,
    gdi32::{self, HDC, Object, State},
    kernel32,
};

impl State {
    pub fn new_bitmap_handle(&mut self, bitmap: Bitmap) -> (HBITMAP, Arc<Bitmap>) {
        let bitmap = Arc::new(bitmap);
        let hbitmap = self.objects.add(Object::Bitmap(bitmap.clone()));
        (hbitmap, bitmap)
    }
}

#[win32_derive::dllexport]
pub fn BitBlt(
    ctx: &mut Context,
    hdc: HDC,
    x: i32,
    y: i32,
    cx: i32,
    cy: i32,
    hdcSrc: HDC,
    x1: i32,
    y1: i32,
    rop: u32, /* ROP_CODE */
) -> bool {
    StretchBlt(ctx, hdc, x, y, cx, cy, hdcSrc, x1, y1, cx, cy, rop)
}

/// SetStretchBltMode's modes (wingdi.h): STRETCH_ANDSCANS, STRETCH_ORSCANS,
/// STRETCH_DELETESCANS (COLORONCOLOR), STRETCH_HALFTONE.
pub const BLACKONWHITE: i32 = 1;
pub const WHITEONBLACK: i32 = 2;
pub const COLORONCOLOR: i32 = 3;
pub const HALFTONE: i32 = 4;

const SRCCOPY: u32 = 0x00cc_0020;

use super::stretch_wine::{fold_pixel, plan, run_rows};

#[win32_derive::dllexport]
pub fn StretchBlt(
    ctx: &mut Context,
    hdcDest: HDC,
    xDest: i32,
    yDest: i32,
    wDest: i32,
    hDest: i32,
    hdcSrc: HDC,
    xSrc: i32,
    ySrc: i32,
    wSrc: i32,
    hSrc: i32,
    rop: u32, /* ROP_CODE */
) -> bool {
    let state = gdi32::lock();
    // Wine: dlls/gdi32/painting.c StretchBlt / win32u bitblt.c NtGdiStretchBlt: an unknown DC
    // is FALSE.
    let (Some(dc_src), Some(dc_dst)) = (state.dcs.get(hdcSrc), state.dcs.get(hdcDest)) else {
        return false;
    };
    let bmp_src = dc_src.bitmap.1.clone();
    let bmp_dst = dc_dst.bitmap.1.clone();
    let mode = dc_dst.stretch_mode;
    drop(state);
    // What is drawn: SRCCOPY into a 32-bit bitmap, from any source depth read_pixels converts.
    // Anything else draws nothing (faked): Wine does it all.
    if rop != SRCCOPY || bmp_dst.bit_count != 32 || !bmp_dst.palette.is_empty() {
        crate::faked::faked!(
            "gdi32",
            "StretchBlt/BitBlt other than SRCCOPY into a 32-bit bitmap: nothing drawn"
        );
        return true;
    }
    // provenance: wine-informed dlls/win32u/bitblt.c NtGdiStretchBlt
    // Wine: dlls/win32u/bitblt.c NtGdiStretchBlt: what is drawn where, as stretch_wine.rs's
    // port of Wine's visible rectangles, copy-or-stretch choice and stretch walk lays it out.
    let Some(plan) = plan(
        (xDest, yDest, wDest, hDest),
        (xSrc, ySrc, wSrc, hSrc),
        (bmp_dst.width, bmp_dst.height),
        (bmp_src.width, bmp_src.height),
        mode,
    ) else {
        return true;
    };
    if mode == HALFTONE && plan.stretch {
        // Wine: dibdrv/bitblt.c stretch_bitmapinfo hands HALFTONE to the dib's halftone
        // primitive (an averaging filter); here it samples as COLORONCOLOR.
        crate::faked::faked!(
            "gdi32",
            "StretchBlt in HALFTONE mode: sampled as COLORONCOLOR, not filtered"
        );
    }
    let (cols, rows) = (&plan.cols, &plan.rows);
    if cols.is_empty() || rows.is_empty() {
        return true;
    }
    // The source is copied first: it may be the destination bitmap itself (a blit within one
    // DC, or two DCs holding the same bitmap).
    let src_pixels = crate::guest::bytes(&ctx.memory, bmp_src.pixels, bmp_src.pixels_len())
        .map(<[u8]>::to_vec)
        .unwrap_or_default();
    let src_w = usize::try_from(bmp_src.width).unwrap_or(0);
    let mut row = vec![0u8; src_w.saturating_mul(4)];
    let stored = |bmp: &Bitmap, y: u32| {
        if bmp.is_bottom_up {
            bmp.height.saturating_sub(y).saturating_sub(1)
        } else {
            y
        }
    };
    // A 32-bit DIB source keeps its fourth byte: Wine copies whole 32-bit pixels between
    // 32-bit DIBs (convert_to_8888 of a same-format source is a copy), where any other source
    // depth converts with that byte 0.
    let raw32 = bmp_src.bit_count == 32 && bmp_src.bgrx && bmp_src.palette.is_empty();
    let src_stride = usize::try_from(bmp_src.stride()).unwrap_or(0);
    // A source row as RGBA (cached: a stretch reads one row for several destination rows);
    // with raw32, the A slot holds the source's X byte.
    let mut cached: Option<u32> = None;
    let mut read_row = |y: u32, row: &mut Vec<u8>| {
        if cached != Some(y) {
            let at = stored(&bmp_src, y);
            bmp_src.read_pixels(&src_pixels, at, 0, bmp_src.width, row);
            if raw32 {
                let start = usize::try_from(at)
                    .unwrap_or(usize::MAX)
                    .saturating_mul(src_stride);
                let src_row = src_pixels.get(start..).unwrap_or_default();
                for (d, s) in row.chunks_exact_mut(4).zip(src_row.chunks_exact(4)) {
                    if let (Some(a), Some(x)) = (d.get_mut(3), s.get(3)) {
                        *a = *x;
                    }
                }
            }
            cached = Some(y);
        }
    };
    let dst_stride = usize::try_from(bmp_dst.stride()).unwrap_or(0);
    let mut out = vec![0u8; cols.len().saturating_mul(4)];
    for r in rows {
        // The source rows of this destination row, each read and folded in (plan's rules).
        for (n, sy) in run_rows(r, plan.combine).into_iter().enumerate() {
            read_row(sy, &mut row);
            let px = |x: u32| {
                let i = usize::try_from(x).unwrap_or(usize::MAX).saturating_mul(4);
                row.get(i..i.saturating_add(4))
                    .and_then(|b| <[u8; 4]>::try_from(b).ok())
                    .unwrap_or_default()
            };
            for (c, o) in cols.iter().zip(out.chunks_exact_mut(4)) {
                let prev = (n > 0).then(|| <[u8; 4]>::try_from(&o[..]).unwrap_or_default());
                let v = fold_pixel(c, px, plan.combine, prev);
                for (d, s) in o.iter_mut().zip(v) {
                    *d = s;
                }
            }
        }
        // Into the destination row, in its byte order (B, G, R, X for a DIB the program
        // describes; R, G, B, A for our own surfaces).
        let at = usize::try_from(stored(&bmp_dst, r.dst))
            .unwrap_or(usize::MAX)
            .saturating_mul(dst_stride);
        let Some(dst_row) = u32::try_from(at)
            .ok()
            .and_then(|at| bmp_dst.pixels.checked_add(at))
            .and_then(|addr| crate::guest::bytes_mut(&mut ctx.memory, addr, dst_stride))
        else {
            continue;
        };
        for (c, v) in cols.iter().zip(out.chunks_exact(4)) {
            let i = usize::try_from(c.dst)
                .unwrap_or(usize::MAX)
                .saturating_mul(4);
            let Ok([r, g, b, a]) = <[u8; 4]>::try_from(v) else {
                continue;
            };
            let px = if bmp_dst.bgrx {
                [b, g, r, if raw32 { a } else { 0 }]
            } else {
                [r, g, b, 0xff]
            };
            if let Some(d) = dst_row.get_mut(i..i.saturating_add(4)) {
                for (d, s) in d.iter_mut().zip(px) {
                    *d = s;
                }
            }
        }
    }
    true
}

pub type HBITMAP = HANDLE;

#[win32_derive::dllexport]
pub fn CreateCompatibleBitmap(ctx: &mut Context, _hdc: HDC, cx: i32, cy: i32) -> HBITMAP {
    // Wine: dlls/gdi32/objects.c CreateCompatibleBitmap: a 0 width or height is the default
    // bitmap; then dlls/win32u/bitmap.c NtGdiCreateCompatibleBitmap -> NtGdiCreateBitmap: past
    // 0x7ffffff is ERROR_INVALID_PARAMETER, a negative size is its magnitude, and a size that
    // overflows is refused (new_bitmap; issue 1005: cx * cy * 4 wrapped here too).
    if cx == 0 || cy == 0 {
        return gdi32::default_bitmap();
    }
    if cx > 0x7ff_ffff || cy > 0x7ff_ffff {
        kernel32::set_last_error(87); // ERROR_INVALID_PARAMETER
        return HBITMAP::null();
    }
    gdi32::new_bitmap(ctx, cx.unsigned_abs(), cy.unsigned_abs())
}

#[win32_derive::dllexport]
pub fn SetDIBitsToDevice(
    ctx: &mut Context,
    hdc: HDC,
    xDest: u32,
    yDest: u32,
    w: u32,
    h: u32,
    xSrc: u32,
    ySrc: u32,
    StartScan: u32,
    cLines: u32,
    lpvBits: Ptr<u8>,
    lpbmi: Ptr<u8>, /* BITMAPINFO */
    ColorUse: u32,  /* DIB_USAGE */
) -> u32 {
    // Wine: dlls/win32u/dib.c NtGdiSetDIBitsToDeviceInternal: NULL bits or info, or an unknown
    // DC, is 0; else the scan lines set.
    if lpvBits.addr == 0 || lpbmi.addr == 0 {
        return 0;
    }
    let header_size = ctx.memory.read::<u32>(lpbmi.addr);
    if header_size != 12 && header_size < 40 {
        return 0;
    }
    // A BITMAPINFO Wine refuses, or one past the end of memory: 0 lines.
    let Some((bmp_src, _)) = ctx
        .memory
        .bytes
        .get(lpbmi.addr as usize..)
        .and_then(Bitmap::parse)
    else {
        return 0;
    };
    let state = gdi32::lock();
    let Some(dc_dst) = state.dcs.get(hdc) else {
        return 0;
    };
    let bmp_dst = dc_dst.bitmap.1.clone();
    drop(state);
    // What is drawn: all of a DIB_RGB_COLORS image from scan 0, rows inside both bitmaps,
    // into a 32-bit top-down bitmap. Anything else draws nothing (faked): Wine does it all.
    let inside = |x: u32, y: u32, w: u32, h: u32, bw: u32, bh: u32| {
        x.checked_add(w).is_some_and(|e| e <= bw) && y.checked_add(h).is_some_and(|e| e <= bh)
    };
    if StartScan != 0
        || ColorUse != 0
        || cLines != h
        || !bmp_dst.is_simple()
        || !inside(xDest, yDest, w, h, bmp_dst.width, bmp_dst.height)
        || !inside(xSrc, ySrc, w, h, bmp_src.width, bmp_src.height)
    {
        crate::faked::faked!(
            "gdi32",
            "SetDIBitsToDevice other than a whole DIB_RGB_COLORS image into a 32-bit top-down bitmap: nothing drawn"
        );
        return cLines;
    }
    let src_len = (bmp_src.height as usize).saturating_mul(bmp_src.stride() as usize);
    let Some(pixels_src) =
        crate::guest::bytes(&ctx.memory, lpvBits.addr, src_len).map(<[u8]>::to_vec)
    else {
        return 0;
    };
    let Some(pixels_dst) = ctx.memory.bytes.get_mut(bmp_dst.pixels_range()) else {
        return 0;
    };
    let stride = bmp_dst.stride() as usize;
    for y in 0..h {
        let at = (yDest.saturating_add(y) as usize)
            .saturating_mul(stride)
            .saturating_add((xDest as usize).saturating_mul(4));
        let Some(dst) = pixels_dst
            .get_mut(at..)
            .and_then(|d| d.get_mut(..(w as usize).saturating_mul(4)))
        else {
            break;
        };
        let row = ySrc.saturating_add(y);
        let row = if bmp_src.is_bottom_up {
            bmp_src.height.saturating_sub(row).saturating_sub(1)
        } else {
            row
        };
        bmp_src.read_pixels(&pixels_src, row, xSrc, xSrc.saturating_add(w), dst);
    }
    cLines
}

#[cfg(test)]
#[path = "stretch_blt_wine_tests.rs"]
mod stretch_blt_wine_tests;

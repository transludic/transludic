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

use super::stretch_wine::{mirror_shift, span_coords, stretch_axis};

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
    // Wine: dlls/win32u/bitblt.c nulldrv_StretchBlt stretches (stretch_bitmapinfo) when the
    // signed sizes differ: a mirror of the same size is a stretch too.
    let stretched = wDest != wSrc || hDest != hSrc;
    if mode == HALFTONE && stretched {
        // Wine: dibdrv/bitblt.c stretch_bitmapinfo hands HALFTONE to the dib's halftone
        // primitive (an averaging filter); here it samples as COLORONCOLOR.
        crate::faked::faked!(
            "gdi32",
            "StretchBlt in HALFTONE mode: sampled as COLORONCOLOR, not filtered"
        );
    }
    // Wine: dlls/win32u/bitblt.c NtGdiStretchBlt -> dibdrv/bitblt.c stretch_bitmapinfo. The
    // destination rectangle, clipped to the destination bitmap and to where the source bitmap
    // reaches; each axis as calc_1d_stretch_params maps it (Span). Pixels are converted to the
    // destination's format first (read_pixels), as Wine converts the source before stretching.
    // intersect_vis_rectangles moves the destination of a mirrored stretch whose source sticks
    // out of its bitmap (mirror_shift); dibdrv_StretchBlt then drops a source column (row) when
    // the destination is 1 wide (high) (dlls/win32u/dibdrv/bitblt.c dibdrv_StretchBlt).
    let (x_dst, y_dst) = if stretched {
        (
            mirror_shift(xDest, wDest, xSrc, wSrc, bmp_src.width),
            mirror_shift(yDest, hDest, ySrc, hSrc, bmp_src.height),
        )
    } else {
        (xDest, yDest)
    };
    let w_src = if wDest == 1 && wSrc > 1 {
        wSrc.saturating_sub(1)
    } else {
        wSrc
    };
    let h_src = if hDest == 1 && hSrc > 1 {
        hSrc.saturating_sub(1)
    } else {
        hSrc
    };
    let cols = stretch_axis(x_dst, wDest, bmp_dst.width, xSrc, w_src, bmp_src.width);
    let rows = stretch_axis(y_dst, hDest, bmp_dst.height, ySrc, h_src, bmp_src.height);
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
    for r in &rows {
        // COLORONCOLOR (and a stretch in any mode): one source row, the first of a shrunk run
        // (stretch_bitmapinfo draws a merged run's first row only). BLACKONWHITE/WHITEONBLACK
        // shrinking: every row of the run ANDed/ORed together (shrink_row's rop codes, with
        // keep_dst for the merged rows).
        let combine = match mode {
            _ if !stretched => None,
            BLACKONWHITE => Some(true),
            WHITEONBLACK => Some(false),
            _ => None,
        };
        let src_rows: Vec<u32> = match combine {
            Some(_) => span_coords(r).collect(),
            None => vec![r.first],
        };
        for (n, &sy) in src_rows.iter().enumerate() {
            read_row(sy, &mut row);
            for (c, o) in cols.iter().zip(out.chunks_exact_mut(4)) {
                // A shrunk run of columns: COLORONCOLOR keeps the last pixel written
                // (shrink_row's *dst_ptr = *src_ptr for each), AND/OR fold them all.
                let px = |x: u32| {
                    let i = usize::try_from(x).unwrap_or(usize::MAX).saturating_mul(4);
                    row.get(i..i.saturating_add(4))
                        .and_then(|b| <[u8; 4]>::try_from(b).ok())
                        .unwrap_or_default()
                };
                let v = match combine {
                    None => px(c.last),
                    Some(and) => {
                        let mut acc = if n == 0 {
                            if and { [0xff; 4] } else { [0; 4] }
                        } else {
                            <[u8; 4]>::try_from(&o[..]).unwrap_or_default()
                        };
                        for x in span_coords(c) {
                            let p = px(x);
                            for (a, b) in acc.iter_mut().zip(p) {
                                *a = if and { *a & b } else { *a | b };
                            }
                        }
                        acc
                    }
                };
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
    let w = cx as u32;
    let h = cy as u32;
    let pixels = kernel32::lock()
        .process_heap
        .alloc(&mut ctx.memory, w * h * 4);
    let bitmap = Bitmap::new_simple(w, h, pixels);
    gdi32::lock().new_bitmap_handle(bitmap).0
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

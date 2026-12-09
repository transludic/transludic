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

// provenance: wine-port dlls/win32u/dibdrv/bitblt.c calc_1d_stretch_params, stretch_bitmapinfo; dlls/win32u/dibdrv/primitives.c stretch_row_*, shrink_row_* (LGPL-2.1-or-later)
/// SetStretchBltMode's modes (wingdi.h): STRETCH_ANDSCANS, STRETCH_ORSCANS,
/// STRETCH_DELETESCANS (COLORONCOLOR), STRETCH_HALFTONE.
pub const BLACKONWHITE: i32 = 1;
pub const WHITEONBLACK: i32 = 2;
pub const COLORONCOLOR: i32 = 3;
pub const HALFTONE: i32 = 4;

const SRCCOPY: u32 = 0x00cc_0020;

/// One axis of a stretch: for each destination coordinate the blit reaches, the source
/// coordinates that land on it, in the order Wine visits them (`first`, `last`: the same
/// pixel when the axis stretches or is 1:1; a run when it shrinks).
#[derive(Debug, Clone, Copy, PartialEq)]
struct Span {
    dst: u32,
    first: u32,
    last: u32,
}

/// The source run for destination step `t` of a shrinking axis: the steps j (0..dx) whose
/// destination step is t, d_j = floor(((2j + 1) dy - 1) / (2 dx)); jf(t) is the first j with
/// d_j >= t.
fn shrink_first(t: i128, dx: i128, dy: i128) -> i128 {
    // ceil((2 dx t + 1 - dy) / (2 dy)), at least 0. (dx, dy, t: below 2^33, so nothing here
    // comes near i128's range; saturating all the same.)
    let a = dx
        .saturating_mul(2)
        .saturating_mul(t)
        .saturating_add(1)
        .saturating_sub(dy);
    let b = dy.saturating_mul(2);
    a.saturating_neg()
        .checked_div_euclid(b)
        .map_or(0, i128::saturating_neg)
        .max(0)
}

/// Wine's 1-d stretch of a blit's axis (dlls/win32u/dibdrv/bitblt.c calc_1d_stretch_params, a
/// Bresenham line from (src, dst) to (src + src_len, dst + dst_len) without its end point,
/// clipped to both bitmaps by clip_line): `dst_start`/`dst_len` and `src_start`/`src_len` as
/// the program passed them (a negative length mirrors), `dst_size`/`src_size` the bitmaps'.
/// The error terms (start 3 dy - 2 dx, then + 2 dy - 2 dx on a step, + 2 dy otherwise) give
/// step k of a stretch the source step floor(((2k + 1) dx - 1) / (2 dy)): computed directly here
/// for the visible coordinates only, so a guest's huge sizes cost nothing.
fn stretch_axis(
    dst_start: i32,
    dst_len: i32,
    dst_size: u32,
    src_start: i32,
    src_len: i32,
    src_size: u32,
) -> Vec<Span> {
    let (d0, s0) = (i128::from(dst_start), i128::from(src_start));
    let (dy, dx) = (i128::from(dst_len).abs(), i128::from(src_len).abs());
    let dinc: i128 = if dst_len < 0 { -1 } else { 1 };
    let sinc: i128 = if src_len < 0 { -1 } else { 1 };
    let (dsize, ssize) = (i128::from(dst_size), i128::from(src_size));
    let mut out = Vec::new();
    if dx == 0 || dy == 0 {
        return out;
    }
    // The destination steps t (0..dy) whose coordinate d0 + t * dinc is inside the bitmap.
    let (t_lo, t_hi) = if dinc > 0 {
        (d0.saturating_neg().max(0), dsize.saturating_sub(d0).min(dy))
    } else {
        (
            d0.saturating_sub(dsize).saturating_add(1).max(0),
            d0.saturating_add(1).min(dy),
        )
    };
    // The source steps j (0..dx) whose coordinate is inside the source bitmap.
    let (j_lo, j_hi) = if sinc > 0 {
        (s0.saturating_neg().max(0), ssize.saturating_sub(s0).min(dx))
    } else {
        (
            s0.saturating_sub(ssize).saturating_add(1).max(0),
            s0.saturating_add(1).min(dx),
        )
    };
    let mut t = t_lo;
    while t < t_hi {
        let (first, last) = if dx <= dy {
            // Stretch (or 1:1): one source step per destination step.
            let j = t
                .saturating_mul(2)
                .saturating_add(1)
                .saturating_mul(dx)
                .saturating_sub(1)
                .checked_div_euclid(dy.saturating_mul(2))
                .unwrap_or(0);
            (j, j)
        } else {
            // Shrink: the run of source steps that land on this one.
            (
                shrink_first(t, dx, dy),
                shrink_first(t.saturating_add(1), dx, dy).saturating_sub(1),
            )
        };
        let (first, last) = (first.max(j_lo), last.min(j_hi.saturating_sub(1)));
        if first <= last {
            let at = |j: i128| u32::try_from(s0.saturating_add(j.saturating_mul(sinc))).ok();
            if let (Ok(dst), Some(first), Some(last)) = (
                u32::try_from(d0.saturating_add(t.saturating_mul(dinc))),
                at(first),
                at(last),
            )
            {
                out.push(Span { dst, first, last });
            }
        }
        t = t.saturating_add(1);
    }
    out
}

/// The source coordinates of a span, from its first to its last.
fn span_coords(s: &Span) -> impl Iterator<Item = u32> {
    let (lo, hi) = if s.first <= s.last {
        (s.first, s.last)
    } else {
        (s.last, s.first)
    };
    lo..=hi
}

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
    let stretched = i64::from(wDest).abs() != i64::from(wSrc).abs()
        || i64::from(hDest).abs() != i64::from(hSrc).abs();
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
    let cols = stretch_axis(xDest, wDest, bmp_dst.width, xSrc, wSrc, bmp_src.width);
    let rows = stretch_axis(yDest, hDest, bmp_dst.height, ySrc, hSrc, bmp_src.height);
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
    // A source row as RGBA (cached: a stretch reads one row for several destination rows).
    let mut cached: Option<u32> = None;
    let mut read_row = |y: u32, row: &mut Vec<u8>| {
        if cached != Some(y) {
            bmp_src.read_pixels(&src_pixels, stored(&bmp_src, y), 0, bmp_src.width, row);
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
            let Ok([r, g, b, _]) = <[u8; 4]>::try_from(v) else {
                continue;
            };
            let px = if bmp_dst.bgrx {
                [b, g, r, 0]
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

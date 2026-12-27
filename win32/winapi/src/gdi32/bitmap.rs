// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// SetDIBitsToDevice, SetDIBits, pal_indices_table, put_rle, decode_rle follow Wine's dlls/win32u/dib.c, dlls/gdi32/dc.c; the rest is this project's.
// See NOTICE and doc/LICENSING.md.
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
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

// Wine: dlls/gdi32/dc.c BitBlt
#[win32_derive::dllexport(nolock)]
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

#[win32_derive::dllexport(nolock)]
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
    // Wine: dlls/win32u/bitblt.c NtGdiStretchBlt: a rop that doesn't read the source is a
    // PatBlt of the destination, whatever hdcSrc is (NULL included; issue 1000).
    if !gdi32::rop_uses_src(rop) {
        return gdi32::PatBlt(ctx, hdcDest, xDest, yDest, wDest, hDest, rop);
    }
    let mut state = gdi32::lock();
    // Wine: dlls/gdi32/painting.c StretchBlt / win32u bitblt.c NtGdiStretchBlt: an unknown DC
    // is FALSE.
    let (Some(dc_src), Some(dc_dst)) = (state.dcs.get(hdcSrc), state.dcs.get(hdcDest)) else {
        return false;
    };
    let bmp_dst = dc_dst.bitmap.1.clone();
    let mono_ddb_dst = super::ddb_bits::is_mono_ddb(&bmp_dst);
    let mono_ddb_src = super::ddb_bits::is_mono_ddb(&dc_src.bitmap.1);
    // Wine: nulldrv_StretchBlt: a 1-bit DDB into a 1-bit DDB is the same format, its bits
    // copied as they are (black and white here: bit 1 is white); any other 1-bit DDB source
    // takes the destination DC's text and background colours (get_mono_dc_colors).
    let bmp_src = if mono_ddb_dst && mono_ddb_src {
        super::ddb_bits::blit_source(dc_src.bitmap.1.clone(), 0, 0x00ff_ffff)
    } else {
        super::ddb_bits::blit_source(dc_src.bitmap.1.clone(), dc_dst.text_color, dc_dst.bk_color)
    };
    let src_bk = dc_src.bk_color;
    let mode = dc_dst.stretch_mode;
    let pin = state.pin_pixels(&[bmp_src.pixels, bmp_dst.pixels]);
    drop(state);
    // Wine: dibdrv_StretchBlt -> dibdrv_PutImage writes only get_clipped_rects of the DC's
    // region; the stretch plan stays the unclipped one, so the pixels left are sampled the same.
    let clip = super::draw_clip::DrawClip::of(hdcDest);
    // Wine: dlls/win32u/bitblt.c NtGdiStretchBlt clears NOMIRRORBITMAP (615-619; it only keeps
    // a mirrored DC's bitmap the right way round: no RTL layouts here), and the dib driver
    // reads the ROP3 index, (rop >> 16) & 0xff, so CAPTUREBLT and the low word don't change what
    // is drawn. What is drawn: any ROP3 (fill.rs rop3) into a 32-, 24-, 16- or 1-bit bitmap,
    // or an 8-bit one with a colour table, from any source depth read_pixels converts; the
    // pattern is the DC's solid brush.
    let code = (rop.wrapping_shr(16) & 0xff) as u8;
    let pat = if rop_uses_pat(rop) {
        match super::fill::solid_brush_pixel(hdcDest, &bmp_dst) {
            Ok(p) => p,
            Err(_) => {
                crate::faked::faked!(
                    "gdi32",
                    "StretchBlt/BitBlt with a ROP that reads the brush, which isn't a solid one: nothing drawn"
                );
                return true;
            }
        }
    } else {
        0
    };
    let rop3 = Rop3 { code, pat };
    let into = if bmp_dst.bit_count == 32 && bmp_dst.palette.is_empty() {
        DstFormat::Rgb32
    } else if bmp_dst.bit_count == 1 && mono_ddb_dst && bmp_dst.pixels == 0 {
        // A new memory DC's 1x1 default bitmap (and a screen DC's) has no pixels here: never
        // written through guest address 0 (issue 1857).
        crate::faked::faked!(
            "gdi32",
            "StretchBlt/BitBlt into a DC's pixel-less 1-bit default bitmap: nothing drawn"
        );
        return true;
    } else if bmp_dst.bit_count == 1 && mono_ddb_dst {
        // Wine: nulldrv_StretchBlt gives a 1-bit DDB destination a one-entry table of the
        // source DC's background colour, and dibdrv/primitives.c convert_to_1 (rgb_to_pixel_mono)
        // makes a source pixel equal to that colour's pixel in the source white, any other
        // black: the colour the source's pixel for the background colour reads as.
        let bg = if mono_ddb_src {
            [0xff; 3]
        } else {
            let px = super::fill::pixel_color(hdcSrc, &bmp_src, src_bk, src_bk, false).unwrap_or(0);
            super::fill::pixel_to_colorref(&bmp_src, px).to_rgb()
        };
        DstFormat::MonoDdb { bg }
    } else if bmp_dst.bit_count == 1 && bmp_dst.dib {
        // Wine: convert_to_1 with the DIB's own two-entry table: the nearest entry.
        DstFormat::Mono1
    } else if matches!(bmp_dst.bit_count, 16 | 24)
        || (bmp_dst.bit_count == 8 && !bmp_dst.palette.is_empty())
    {
        DstFormat::Packed
    } else {
        crate::faked::faked!(
            "gdi32",
            "StretchBlt/BitBlt into a 4-bit bitmap, an 8-bit one without a colour table, a 1-bit device bitmap with a table of its own or a 32-bit one with a table: nothing drawn"
        );
        return true;
    };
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
    if matches!(into, DstFormat::MonoDdb { .. } | DstFormat::Mono1) && plan.combine.is_some() {
        // Wine converts to 1 bit first and then ANDs or ORs the bits; here the colours are
        // combined, then converted.
        crate::faked::faked!(
            "gdi32",
            "StretchBlt shrinking into a 1-bit bitmap in BLACKONWHITE/WHITEONBLACK: colours combined before the 1-bit conversion"
        );
    }
    draw_plan(ctx, &plan, &bmp_src, &bmp_dst, &clip, into, rop3);
    pin.release(ctx);
    true
}

/// Whether a ternary raster operation reads the pattern (the brush). Wine: dlls/win32u/
/// ntgdi_private.h rop_uses_pat.
fn rop_uses_pat(rop: u32) -> bool {
    rop.wrapping_shr(4) & 0x0f_0000 != rop & 0x0f_0000
}

/// A blit's ternary raster operation: its ROP3 index, and the brush's pixel in the destination
/// when it reads the pattern.
#[derive(Clone, Copy)]
pub(super) struct Rop3 {
    pub code: u8,
    pub pat: u32,
}

impl Rop3 {
    pub(super) const SRCCOPY: Rop3 = Rop3 {
        code: (SRCCOPY >> 16) as u8,
        pat: 0,
    };
}

/// The destination formats draw_plan writes.
#[derive(Clone, Copy)]
enum DstFormat {
    /// 32 bits without a colour table.
    Rgb32,
    /// A 1-bit DDB: white where the source colour is `bg`, black elsewhere.
    MonoDdb { bg: [u8; 3] },
    /// A 1-bit DIB: its nearest colour table entry.
    Mono1,
    /// 8 bits with a colour table, 16 or 24 bits: the source is converted to the
    /// destination's pixel values first, and those are what a stretch and a ROP combine.
    Packed,
}

/// Whether a `src` pixel value means the same in `dst`, so that it is copied, not converted.
fn same_format(src: &Bitmap, dst: &Bitmap) -> bool {
    src.bit_count == dst.bit_count
        && match dst.bit_count {
            8 => super::fill::color_table(src)
                .iter()
                .map(|c| c.to_rgb())
                .eq(super::fill::color_table(dst).iter().map(|c| c.to_rgb())),
            16 => src.masks == dst.masks,
            24 => true,
            _ => false,
        }
}

#[cfg(test)]
pub(crate) static TEST_IN_DRAW_PLAN: std::sync::Mutex<Option<Box<dyn Fn() + Send + Sync>>> =
    std::sync::Mutex::new(None);

/// Runs the hook of the test that stops a drawing pass before it touches pixels.
#[cfg(test)]
pub(crate) fn test_in_draw() {
    if let Some(f) = TEST_IN_DRAW_PLAN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
    {
        f();
    }
}

/// Draws `plan` from `bmp_src` (its pixels at its guest address) into `bmp_dst` as `into`
/// says, combining source, destination and pattern pixels under `rop` (whole pixels: a 32-bit
/// one's fourth byte too, as Wine's dibdrv does): StretchBlt's and StretchDIBits' pixel step.
fn draw_plan(
    ctx: &mut Context,
    plan: &super::stretch_wine::Plan,
    bmp_src: &Bitmap,
    bmp_dst: &Bitmap,
    clip: &super::draw_clip::DrawClip,
    into: DstFormat,
    rop: Rop3,
) {
    let copy = rop.code == Rop3::SRCCOPY.code;
    let (cols, rows) = (&plan.cols, &plan.rows);
    if cols.is_empty() || rows.is_empty() {
        return;
    }
    // A screen DC's bitmap (GetDC(NULL), CreateDC("DISPLAY")) and a new memory DC's 1x1 default
    // have no pixels: never write through (or read from) guest address 0.
    if bmp_dst.pixels == 0 {
        crate::faked::faked!(
            "gdi32",
            "blit into a bitmap without pixels (a screen DC's, a new memory DC's 1x1 default): nothing drawn"
        );
        return;
    }
    if bmp_src.pixels == 0 {
        crate::faked::faked!(
            "gdi32",
            "blit from a bitmap without pixels (a screen DC's, a new memory DC's 1x1 default): nothing drawn"
        );
        return;
    }
    #[cfg(test)]
    test_in_draw();
    let stored = |bmp: &Bitmap, y: u32| {
        if bmp.is_bottom_up {
            bmp.height.saturating_sub(y).saturating_sub(1)
        } else {
            y
        }
    };
    // Only the source columns and rows the plan reads are copied and decoded (issue 1006: the
    // whole source bitmap was copied, and full-width rows decoded, at every call).
    let span = |s: &[super::stretch_wine::Span]| {
        let lo = s.iter().map(|c| c.first.min(c.last)).min().unwrap_or(0);
        let hi = s.iter().map(|c| c.first.max(c.last)).max().unwrap_or(0);
        (lo, hi)
    };
    let (x_lo, x_hi) = span(cols);
    let (y_lo, y_hi) = span(rows);
    let x_hi = x_hi.min(bmp_src.width.saturating_sub(1));
    // The stored rows those are (a bottom-up bitmap keeps them in reverse).
    let (s0, s1) = (stored(bmp_src, y_lo), stored(bmp_src, y_hi));
    let (row_lo, row_hi) = (s0.min(s1), s0.max(s1));
    let src_stride = usize::try_from(bmp_src.stride()).unwrap_or(0);
    // The source is copied first: it may be the destination bitmap itself (a blit within one
    // DC, or two DCs holding the same bitmap).
    let first_byte = usize::try_from(row_lo)
        .unwrap_or(usize::MAX)
        .saturating_mul(src_stride);
    let n_rows = usize::try_from(row_hi.saturating_sub(row_lo))
        .unwrap_or(usize::MAX)
        .saturating_add(1);
    let src_pixels = u32::try_from(first_byte)
        .ok()
        .and_then(|off| bmp_src.pixels.checked_add(off))
        .and_then(|at| {
            let len = n_rows
                .saturating_mul(src_stride)
                .min(bmp_src.pixels_len().saturating_sub(first_byte));
            crate::guest::bytes(&ctx.memory, at, len)
        })
        .map(<[u8]>::to_vec)
        .unwrap_or_default();
    let width = usize::try_from(x_hi.saturating_sub(x_lo))
        .unwrap_or(0)
        .saturating_add(1);
    let mut row = vec![0u8; width.saturating_mul(4)];
    // A 32-bit DIB source keeps its fourth byte: Wine copies whole 32-bit pixels between
    // 32-bit DIBs (convert_to_8888 of a same-format source is a copy), where any other source
    // depth converts with that byte 0.
    let raw32 = bmp_src.bit_count == 32 && bmp_src.bgrx && bmp_src.palette.is_empty();
    // A source row's columns x_lo..=x_hi as RGBA (cached: a stretch reads one row for several
    // destination rows); with raw32, the A slot holds the source's X byte.
    // For a Packed destination, the destination's pixel values instead (little-endian).
    let mut cached: Option<u32> = None;
    let packed = matches!(into, DstFormat::Packed);
    let raw_packed = packed && same_format(bmp_src, bmp_dst);
    // The last colour converted and its pixel: a colour table search is per colour change.
    let mut last: Option<([u8; 3], u32)> = None;
    let mut read_row = |y: u32, row: &mut Vec<u8>| {
        if cached != Some(y) {
            let at = stored(bmp_src, y).saturating_sub(row_lo);
            bmp_src.read_pixels(&src_pixels, at, x_lo, x_hi.saturating_add(1), row);
            if raw32 {
                let start = usize::try_from(at)
                    .unwrap_or(usize::MAX)
                    .saturating_mul(src_stride)
                    .saturating_add(
                        usize::try_from(x_lo)
                            .unwrap_or(usize::MAX)
                            .saturating_mul(4),
                    );
                let src_row = src_pixels.get(start..).unwrap_or_default();
                for (d, s) in row.chunks_exact_mut(4).zip(src_row.chunks_exact(4)) {
                    if let (Some(a), Some(x)) = (d.get_mut(3), s.get(3)) {
                        *a = *x;
                    }
                }
            }
            if raw_packed {
                let start = usize::try_from(at)
                    .unwrap_or(usize::MAX)
                    .saturating_mul(src_stride);
                let src_row = src_pixels.get(start..).unwrap_or_default();
                let xs = usize::try_from(x_lo).unwrap_or(usize::MAX)..;
                for (x, d) in xs.zip(row.chunks_exact_mut(4)) {
                    let v = super::fill::get_px(src_row, x, bmp_src.bit_count.into());
                    for (d, s) in d.iter_mut().zip(v.to_le_bytes()) {
                        *d = s;
                    }
                }
            } else if packed {
                for d in row.chunks_exact_mut(4) {
                    let Some(&rgb) = d.first_chunk::<3>() else {
                        continue;
                    };
                    let v = match last {
                        Some((c, v)) if c == rgb => v,
                        _ => super::fill::colorref_to_pixel(bmp_dst, rgb).unwrap_or(0),
                    };
                    last = Some((rgb, v));
                    for (d, s) in d.iter_mut().zip(v.to_le_bytes()) {
                        *d = s;
                    }
                }
            }
            cached = Some(y);
        }
    };
    let dst_stride = usize::try_from(bmp_dst.stride()).unwrap_or(0);
    // The bits of a destination pixel that isn't written 4 bytes at a time.
    let bpp: u32 = if packed { bmp_dst.bit_count.into() } else { 1 };
    let mut out = vec![0u8; cols.len().saturating_mul(4)];
    for r in rows {
        // The source rows of this destination row, each read and folded in (plan's rules).
        for (n, sy) in run_rows(r, plan.combine).into_iter().enumerate() {
            read_row(sy, &mut row);
            let px = |x: u32| {
                let i = usize::try_from(x.wrapping_sub(x_lo))
                    .unwrap_or(usize::MAX)
                    .saturating_mul(4);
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
        let at = usize::try_from(stored(bmp_dst, r.dst))
            .unwrap_or(usize::MAX)
            .saturating_mul(dst_stride);
        let row_clip = clip.row(i32::try_from(r.dst).unwrap_or(i32::MAX));
        let Some(dst_row) = u32::try_from(at)
            .ok()
            .and_then(|at| bmp_dst.pixels.checked_add(at))
            .and_then(|addr| crate::guest::bytes_mut(&mut ctx.memory, addr, dst_stride))
        else {
            continue;
        };
        for (c, v) in cols.iter().zip(out.chunks_exact(4)) {
            if !row_clip.contains(i32::try_from(c.dst).unwrap_or(i32::MAX)) {
                continue;
            }
            let i = usize::try_from(c.dst)
                .unwrap_or(usize::MAX)
                .saturating_mul(4);
            let Ok([r, g, b, a]) = <[u8; 4]>::try_from(v) else {
                continue;
            };
            let value = match into {
                DstFormat::Rgb32 => None,
                DstFormat::Packed => Some(u32::from_le_bytes([r, g, b, a])),
                DstFormat::MonoDdb { bg } => {
                    // Wine: dlls/win32u/dibdrv/primitives.c convert_to_1 (rgb_to_pixel_mono):
                    // for a 32-bit DIB source, the full 32-bit pixel (including the 4th byte)
                    // is compared against the 0x00rrggbb background colour.
                    Some(u32::from((!raw32 || a == 0) && [r, g, b] == bg))
                }
                DstFormat::Mono1 => {
                    Some(super::fill::colorref_to_pixel(bmp_dst, [r, g, b]).unwrap_or(0))
                }
            };
            let x = usize::try_from(c.dst).unwrap_or(usize::MAX);
            if let Some(value) = value {
                let value = if copy {
                    value
                } else {
                    let d = super::fill::get_px(dst_row, x, bpp);
                    super::fill::rop3(rop.code, rop.pat, value, d)
                };
                // (set_px keeps the low `bpp` bits.)
                super::fill::set_px(dst_row, x, bpp, value);
                continue;
            }
            // A BI_BITFIELDS destination packs each colour through its masks (Wine:
            // dlls/win32u/dibdrv/primitives.c convert_to_32's put_field path), the X bits 0.
            let mut px = if bmp_dst.bitfields {
                super::fill::colorref_to_pixel(bmp_dst, [r, g, b])
                    .unwrap_or(0)
                    .to_le_bytes()
            } else if bmp_dst.bgrx {
                [b, g, r, if raw32 { a } else { 0 }]
            } else {
                [r, g, b, 0xff]
            };
            if !copy {
                let d = super::fill::get_px(dst_row, x, 32);
                let v = super::fill::rop3(rop.code, rop.pat, u32::from_le_bytes(px), d);
                // Our own surfaces (R, G, B, A) stay opaque.
                px = if bmp_dst.bgrx { v } else { v | 0xff00_0000 }.to_le_bytes();
            }
            if let Some(d) = dst_row.get_mut(i..i.saturating_add(4)) {
                for (d, s) in d.iter_mut().zip(px) {
                    *d = s;
                }
            }
        }
    }
}

pub type HBITMAP = HANDLE;

#[win32_derive::dllexport(nolock)]
pub fn CreateCompatibleBitmap(ctx: &mut Context, hdc: HDC, cx: i32, cy: i32) -> HBITMAP {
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
    let (w, h) = (cx.unsigned_abs(), cy.unsigned_abs());
    if let Some(like) = selected_dib_section(hdc) {
        return dib_section_like(ctx, &like, w, h);
    }
    if has_monochrome_bitmap(hdc) {
        return super::extra::new_bitmap_of(ctx, w, h, 1);
    }
    gdi32::new_bitmap(ctx, w, h)
}

/// The DIB section selected into the memory DC `hdc`, whose compatible bitmaps are DIB
/// sections like it (Microsoft, "CreateCompatibleBitmap function";
/// tools/wineprobe/gdi32_blit_depths.wine.txt). A DirectDraw surface's bits aren't one.
fn selected_dib_section(hdc: HDC) -> Option<Arc<Bitmap>> {
    let gdi = gdi32::lock();
    let dc = gdi.dcs.get(hdc)?;
    let bitmap = &dc.bitmap.1;
    let memory = !dc.display && dc.hwnd == 0 && dc.meta.is_none();
    (memory && bitmap.dib && !bitmap.foreign_bits).then(|| bitmap.clone())
}

/// A w x h DIB section with `like`'s depth, colour table and masks. Its rows are bottom-up
/// whatever `like`'s are: a choice, no source tells.
fn dib_section_like(ctx: &mut Context, like: &Bitmap, w: u32, h: u32) -> HBITMAP {
    let bitmap = Bitmap {
        width: w,
        height: h,
        is_bottom_up: true,
        bit_count: like.bit_count,
        palette: like.palette.clone(),
        pixels: 0,
        bgrx: like.bgrx,
        masks: like.masks,
        bitfields: like.bitfields,
        dib: true,
        foreign_bits: false,
        pitch: None,
    };
    let Some((hbm, _)) = super::extra::new_dib_section(ctx, bitmap) else {
        kernel32::set_last_error(87); // ERROR_INVALID_PARAMETER
        return HBITMAP::null();
    };
    hbm
}

/// Whether `hdc` is a memory DC with a 1-bit device bitmap selected, a new one's default
/// included: its compatible bitmaps are monochrome (Microsoft, "CreateCompatibleBitmap
/// function"). A screen's or window's DC has the screen's depth, whatever this implementation
/// selects into it.
fn has_monochrome_bitmap(hdc: HDC) -> bool {
    let gdi = gdi32::lock();
    gdi.dcs.get(hdc).is_some_and(|dc| {
        !dc.display
            && dc.hwnd == 0
            && dc.meta.is_none()
            && (dc.bitmap.0 == gdi.default_bitmap || super::ddb_bits::is_mono_ddb(&dc.bitmap.1))
    })
}

/// CreateDiscardableBitmap: Win16 compatibility wrapper around CreateCompatibleBitmap.
// Wine: dlls/gdi32/objects.c CreateDiscardableBitmap
#[win32_derive::dllexport]
pub fn CreateDiscardableBitmap(ctx: &mut Context, hdc: HDC, cx: i32, cy: i32) -> HBITMAP {
    CreateCompatibleBitmap(ctx, hdc, cx, cy)
}

// provenance: wine-port dlls/win32u/dib.c NtGdiSetDIBitsToDeviceInternal, nulldrv_SetDIBitsToDevice (LGPL-2.1-or-later)
/// Wine: dlls/gdi32/dc.c SetDIBitsToDevice (an unknown DC first: 0, ERROR_INVALID_HANDLE) ->
/// dlls/win32u/dib.c NtGdiSetDIBitsToDeviceInternal (NULL bits: 0; a BITMAPINFO
/// bitmapinfo_from_user_bitmapinfo refuses, compression allowed: 0, ERROR_INVALID_PARAMETER) and nulldrv_SetDIBitsToDevice: `cLines` scan lines from `StartScan` (a
/// bottom-up image's cut to its height) are an image `cLines` high; the source rectangle (x,
/// y, w, h) in top-down terms is (xSrc, StartScan + cLines - (ySrc + h)), a bottom-up image's
/// lines above it dropped; it is cut to the image (empty: 0 lines) and copied unstretched to the
/// device point of (xDest, yDest), cut to the bitmap and clipped to the DC's region
/// (dibdrv_PutImage). The answer is the lines (after the cuts). DIB_PAL_COLORS takes the DC
/// palette's colours (none: 0) for an image of up to 8 bits (above: no table); DIB_PAL_INDICES's
/// table is black/white whatever bmiColors holds. The unsigned arithmetic is C's (wrapping).
#[win32_derive::dllexport(nolock)]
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
    const DIB_PAL_COLORS: u32 = 1;
    const BI_RLE8: u32 = 1;
    const BI_RLE4: u32 = 2;
    // dlls/gdi32/dc.c SetDIBitsToDevice: get_dc_attr comes first (an unknown DC:
    // ERROR_INVALID_HANDLE, 0), then NtGdiSetDIBitsToDeviceInternal's bits and header checks.
    let mut state = gdi32::lock();
    let Some(dc) = state.dcs.get(hdc) else {
        drop(state);
        kernel32::set_last_error(6); // ERROR_INVALID_HANDLE
        return 0;
    };
    let bmp_dst = dc.bitmap.1.clone();
    let mode = dc.stretch_mode;
    let mut dst_pt = dc.mapping.lp_to_dp(crate::POINT {
        x: xDest as i32,
        y: yDest as i32,
    });
    // Wine: nulldrv_SetDIBitsToDevice: under LAYOUT_RTL the mirrored point is the right edge
    // (dst.x -= cx - 1); the image itself isn't flipped.
    if dc.mapping.layout & super::LAYOUT_RTL != 0 {
        dst_pt.x = dst_pt.x.wrapping_sub((w as i32).wrapping_sub(1));
    }
    let pin = state.pin_pixels(&[bmp_dst.pixels]);
    drop(state);
    if lpvBits.addr == 0 {
        return 0;
    }
    let header = super::extra::dib_header(&ctx.memory, lpbmi.addr).filter(|h| {
        ColorUse <= DIB_PAL_INDICES
            && h.valid_format(true)
            && (ColorUse != DIB_PAL_INDICES || (h.bit_count == 1 && h.compression == BI_RGB))
    });
    let Some(header) = header else {
        kernel32::set_last_error(87); // ERROR_INVALID_PARAMETER
        return 0;
    };
    let mut lines = cLines;
    if lines == 0 {
        return 0;
    }
    // Above 8 bits there's no table to map (bitmapinfo_from_user_bitmapinfo: biClrUsed 0).
    let pal_table = if ColorUse == DIB_PAL_COLORS && header.bit_count <= 8 {
        let Some(t) = super::extra::pal_colors_table(ctx, hdc, lpbmi.addr, &header) else {
            return 0;
        };
        Some(t)
    } else {
        None
    };
    if header.compression == BI_RLE4 || header.compression == BI_RLE8 {
        let src = (xSrc as i32, ySrc as i32, w as i32, h as i32);
        let at = (lpvBits.addr, lpbmi.addr);
        let r = put_rle(
            ctx,
            hdc,
            &header,
            at,
            src,
            dst_pt,
            pal_table,
            (&bmp_dst, mode),
        );
        pin.release(ctx);
        return r;
    }
    let top_down = header.height < 0;
    let height = header.height.unsigned_abs();
    if StartScan >= height {
        return 0;
    }
    if !top_down && lines > height.wrapping_sub(StartScan) {
        lines = height.wrapping_sub(StartScan);
    }
    // The source rectangle, top-down with StartScan as its origin.
    let (sx, sw, sh) = (xSrc as i32, w as i32, h as i32);
    let mut sy = StartScan
        .wrapping_add(lines)
        .wrapping_sub(ySrc.wrapping_add(h)) as i32;
    if sy > 0 {
        if !top_down {
            // The lines above the rectangle aren't needed.
            if sy as u32 >= lines {
                return 0;
            }
            lines = lines.wrapping_sub(sy as u32);
            sy = 0;
        } else if sy as u32 >= lines {
            return lines;
        }
    }
    let image_h = if top_down { lines.min(height) } else { lines };
    // src.visrect: the rectangle cut to the image.
    let left = sx.max(0);
    let top = sy.max(0);
    let right = sx.wrapping_add(sw).min(header.width);
    let bottom = sy
        .wrapping_add(sh)
        .min(i32::try_from(image_h).unwrap_or(i32::MAX));
    if left >= right || top >= bottom {
        return 0;
    }
    let into = if bmp_dst.bit_count == 32 && bmp_dst.palette.is_empty() {
        DstFormat::Rgb32
    } else if bmp_dst.bit_count == 1 && bmp_dst.dib {
        DstFormat::Mono1
    } else {
        crate::faked::faked!(
            "gdi32",
            "SetDIBitsToDevice into other than a 32-bit or a 1-bit DIB bitmap: nothing drawn (the lines returned)"
        );
        return lines;
    };
    if bmp_dst.pixels == 0 {
        // A screen DC's bitmap: no pixels behind it. Never write through guest address 0.
        crate::faked::faked!(
            "gdi32",
            "SetDIBitsToDevice into a bitmap without pixels (a screen DC's, a new memory DC's 1x1 default): nothing drawn"
        );
        return lines;
    }
    let parsed = usize::try_from(lpbmi.addr)
        .ok()
        .and_then(|at| ctx.memory.bytes.get(at..))
        .and_then(Bitmap::parse);
    let Some((mut bmp_src, _)) = parsed else {
        crate::faked::faked!(
            "gdi32",
            "SetDIBitsToDevice of a BITMAPINFO Bitmap::parse doesn't read: nothing drawn (the lines returned)"
        );
        return lines;
    };
    bmp_src.pixels = lpvBits.addr;
    bmp_src.height = image_h;
    if let Some(t) = pal_table {
        bmp_src.palette = t;
    }
    if ColorUse == DIB_PAL_INDICES {
        bmp_src.palette = pal_indices_table();
    }
    // The device rectangle the cut source lands on (Wine offsets the visible rectangles by the
    // destination point minus the source one).
    let (ox, oy) = (dst_pt.x.wrapping_sub(sx), dst_pt.y.wrapping_sub(sy));
    let dst = (
        left.wrapping_add(ox),
        top.wrapping_add(oy),
        right.wrapping_sub(left),
        bottom.wrapping_sub(top),
    );
    let src = (
        left,
        top,
        right.wrapping_sub(left),
        bottom.wrapping_sub(top),
    );
    let Some(plan) = super::stretch_wine::plan_put(
        dst,
        src,
        (bmp_dst.width, bmp_dst.height),
        (bmp_src.width, bmp_src.height),
        mode,
    ) else {
        return lines;
    };
    let clip = super::draw_clip::DrawClip::of(hdc);
    draw_plan(ctx, &plan, &bmp_src, &bmp_dst, &clip, into, Rop3::SRCCOPY);
    pin.release(ctx);
    lines
}
// provenance: wine-port dlls/win32u/dib.c nulldrv_SetDIBitsToDevice (LGPL-2.1-or-later)
/// SetDIBitsToDevice of an RLE8 or RLE4 image (Wine: nulldrv_SetDIBitsToDevice's RLE branch):
/// StartScan and cLines don't matter (past the cLines == 0 check), the image decodes to
/// x_src + cx by y_src + cy whatever biWidth and biHeight say (decode_rle), the source
/// rectangle is (x_src, 0, cx, cy), and only the pixels the runs drew are put: the runs are a
/// clip on top of the DC's (Wine: dibdrv_PutImage's clip). The answer is the image's biHeight;
/// 0 when that size isn't positive, the decoded image can't be held, or the source rectangle
/// misses it.
#[allow(clippy::too_many_arguments)]
fn put_rle(
    ctx: &mut Context,
    hdc: HDC,
    header: &super::extra::DibHeader,
    (bits, info): (u32, u32),
    (sx, sy, sw, sh): (i32, i32, i32, i32),
    dst_pt: crate::POINT,
    pal_table: Option<Box<[gdi32::COLORREF]>>,
    (bmp_dst, mode): (&Bitmap, i32),
) -> u32 {
    let lines = header.height.unsigned_abs();
    let (iw, ih) = (sx.wrapping_add(sw), sy.wrapping_add(sh));
    if iw <= 0 || ih <= 0 {
        return 0;
    }
    let (iw, ih) = (iw.unsigned_abs(), ih.unsigned_abs());
    // Wine callocs the decoded image (NULL: 0); one byte per pixel here, capped.
    let Some(len) = iw.checked_mul(ih).filter(|&n| n <= 0x400_0000) else {
        crate::faked::faked!(
            "gdi32",
            "SetDIBitsToDevice of an RLE image larger than 0x4000000 decoded pixels: refused (0), where Wine tries the allocation"
        );
        return 0;
    };
    // src.visrect: (x_src, 0, cx, cy) cut to the decoded image.
    let (left, top) = (sx.max(0), 0);
    let right = sx.wrapping_add(sw).min(iw as i32);
    let bottom = sh.min(ih as i32);
    if left >= right || top >= bottom {
        return 0;
    }
    let into = if bmp_dst.bit_count == 32 && bmp_dst.palette.is_empty() {
        DstFormat::Rgb32
    } else if bmp_dst.bit_count == 1 && bmp_dst.dib {
        DstFormat::Mono1
    } else {
        crate::faked::faked!(
            "gdi32",
            "SetDIBitsToDevice of an RLE image into other than a 32-bit or a 1-bit DIB bitmap: nothing drawn (its height returned)"
        );
        return lines;
    };
    if bmp_dst.pixels == 0 {
        crate::faked::faked!(
            "gdi32",
            "SetDIBitsToDevice of an RLE image into a bitmap without pixels: nothing drawn"
        );
        return lines;
    }
    // The colour table, read as an uncompressed 8- or 4-bit image's.
    let table = 4usize << header.bit_count;
    let head_len = usize::try_from(header.header_size)
        .unwrap_or(usize::MAX)
        .saturating_add(table);
    let mut head = usize::try_from(info)
        .ok()
        .and_then(|at| ctx.memory.bytes.get(at..))
        .map(|b| b.get(..head_len).unwrap_or(b).to_vec())
        .unwrap_or_default();
    if let Some(c) = head.get_mut(16..20) {
        c.fill(0); // BI_RGB
    }
    let Some((mut bmp_src, _)) = Bitmap::parse(&head) else {
        crate::faked::faked!(
            "gdi32",
            "SetDIBitsToDevice of an RLE image whose BITMAPINFO Bitmap::parse doesn't read: nothing drawn"
        );
        return lines;
    };
    let mut image = vec![0u8; len as usize];
    let mem = &ctx.memory;
    let at =
        |i: u32| crate::guest::bytes(mem, bits.wrapping_add(i), 1).and_then(|b| b.first().copied());
    let runs = decode_rle(
        at,
        header.size_image,
        u32::from(header.bit_count),
        iw,
        ih,
        &mut image,
    );
    // The decoded indices as a top-down 8-bit image in guest scratch (draw_plan reads there).
    let stride = iw.div_ceil(4).saturating_mul(4);
    let Some(scratch_len) = stride.checked_mul(ih) else {
        return 0;
    };
    let Some(p) = kernel32::lock()
        .process_heap
        .try_alloc(&mut ctx.memory, scratch_len.max(1))
    else {
        crate::faked::faked!(
            "gdi32",
            "SetDIBitsToDevice of an RLE image: no guest-heap room for the decoded scratch image: refused (0)"
        );
        return 0;
    };
    for y in 0..ih {
        let start = y.wrapping_mul(iw) as usize;
        if let Some(row) = image.get(start..start.saturating_add(iw as usize)) {
            let at = p.wrapping_add(y.wrapping_mul(stride));
            crate::guest::write_bytes(&mut ctx.memory, at, row);
        }
    }
    bmp_src.width = iw;
    bmp_src.height = ih;
    bmp_src.is_bottom_up = false;
    bmp_src.bit_count = 8;
    bmp_src.pixels = p;
    if let Some(t) = pal_table {
        bmp_src.palette = t;
    }
    let (ox, oy) = (dst_pt.x.wrapping_sub(sx), dst_pt.y);
    let dst = (
        left.wrapping_add(ox),
        top.wrapping_add(oy),
        right.wrapping_sub(left),
        bottom.wrapping_sub(top),
    );
    let src = (
        left,
        top,
        right.wrapping_sub(left),
        bottom.wrapping_sub(top),
    );
    if let Some(plan) = super::stretch_wine::plan_put(
        dst,
        src,
        (bmp_dst.width, bmp_dst.height),
        (bmp_src.width, bmp_src.height),
        mode,
    ) {
        let runs = crate::region::Region::from_rects(&runs).offset(ox, oy);
        let clip = super::draw_clip::DrawClip::of(hdc).and(runs);
        draw_plan(ctx, &plan, &bmp_src, bmp_dst, &clip, into, Rop3::SRCCOPY);
    }
    kernel32::lock().process_heap.free(&mut ctx.memory, p);
    lines
}

// provenance: wine-port dlls/win32u/dib.c build_rle_bitmap, nulldrv_SetDIBitsToDevice (LGPL-2.1-or-later)
/// An RLE8 or RLE4 image decoded as Wine's build_rle_bitmap decodes it into a `width` x
/// `height` image: one palette index per pixel, top-down rows (the image is bottom-up: its
/// first line is the last row). Also the rows' runs that were drawn (left, top, right, bottom,
/// image coordinates): the pixels the stream skips (a delta, an early end of line) stay out of
/// that clip. `at(i)` is the stream's byte i (None: unreadable, the stream ends there).
/// Wine's absolute-mode skip is a BYTE, so a 255-pixel absolute run wraps it to 0; here it is
/// the run's bytes rounded up to a word, as MS documents the format (Bitmap Compression).
pub(crate) fn decode_rle(
    at: impl Fn(u32) -> Option<u8>,
    size: u32,
    bpp: u32,
    width: u32,
    height: u32,
    out: &mut [u8],
) -> Vec<crate::RECT> {
    let mut runs = Vec::new();
    let (mut x, mut left, mut right) = (0u32, 0u32, 0u32);
    let Some(mut y) = height.checked_sub(1) else {
        return runs;
    };
    let put = |x: u32, y: u32, v: u8, out: &mut [u8]| {
        let i = u64::from(y)
            .saturating_mul(u64::from(width))
            .saturating_add(u64::from(x));
        if let Some(p) = usize::try_from(i).ok().and_then(|i| out.get_mut(i)) {
            *p = v;
        }
    };
    let mut i = 0u32;
    while i < size.saturating_sub(1) {
        let (Some(num), Some(data)) = (at(i), at(i.wrapping_add(1))) else {
            break;
        };
        i = i.wrapping_add(2);
        if num != 0 {
            let n = u32::from(num).min(width.saturating_sub(x));
            for k in 0..n {
                let v = if bpp == 8 {
                    data
                } else if k % 2 == 0 {
                    data >> 4
                } else {
                    data & 0x0f
                };
                put(x.wrapping_add(k), y, v, out);
            }
            x = x.wrapping_add(n);
            right = x;
            continue;
        }
        if data < 3 {
            if left != right {
                runs.push(crate::RECT {
                    left: left as i32,
                    top: y as i32,
                    right: right as i32,
                    bottom: (y as i32).saturating_add(1),
                });
            }
            match data {
                0 => {
                    (x, left, right) = (0, 0, 0);
                    let Some(up) = y.checked_sub(1) else { break };
                    y = up;
                }
                1 => break,
                _ => {
                    if i >= size.saturating_sub(1) {
                        break;
                    }
                    let (Some(dx), Some(dy)) = (at(i), at(i.wrapping_add(1))) else {
                        break;
                    };
                    x = x.saturating_add(u32::from(dx)).min(width);
                    (left, right) = (x, x);
                    let Some(up) = y.checked_sub(u32::from(dy)) else {
                        break;
                    };
                    y = up;
                    i = i.wrapping_add(2);
                }
            }
            continue;
        }
        // Absolute mode: `data` pixels follow, padded to a word.
        let bytes = u32::from(data).saturating_mul(bpp).div_ceil(8);
        if bytes > size.wrapping_sub(i) {
            break;
        }
        let n = u32::from(data).min(width.saturating_sub(x));
        for k in 0..n {
            let Some(b) = at(i.wrapping_add(if bpp == 8 { k } else { k >> 1 })) else {
                break;
            };
            let v = if bpp == 8 {
                b
            } else if k % 2 == 0 {
                b >> 4
            } else {
                b & 0x0f
            };
            put(x.wrapping_add(k), y, v, out);
        }
        x = x.wrapping_add(n);
        right = x;
        i = i.wrapping_add(bytes.wrapping_add(1) & !1);
    }
    runs
}

// provenance: wine-port dlls/win32u/dib.c set_di_bits (LGPL-2.1-or-later)
/// Wine: dlls/gdi32/dc.c SetDIBits -> dlls/win32u/dib.c NtGdiSetDIBitsToDeviceInternal with the
/// bitmap -> set_di_bits: a BITMAPINFO bitmapinfo_from_user_bitmapinfo refuses (compression
/// allowed), or BI_BITFIELDS with a zero mask: 0, ERROR_INVALID_PARAMETER; DIB_PAL_COLORS takes
/// `hdc`'s palette (none: 0) for an image of up to 8 bits (above: no table); DIB_PAL_INDICES's
/// table is black/white; not a bitmap: 0; DIB_PAL_INDICES into other than a 1-bit bitmap: 0.
/// `cLines` scan lines from `StartScan` (a bottom-up image's cut to the lines above StartScan;
/// a top-down image's not) land `biHeight - cLines - StartScan` rows down the bitmap, cut to it,
/// unclipped. The answer is the lines after that cut. The bits aren't checked (Wine doesn't).
#[win32_derive::dllexport(nolock)]
pub fn SetDIBits(
    ctx: &mut Context,
    hdc: HDC,
    hbm: gdi32::HBITMAP,
    StartScan: u32,
    cLines: u32,
    lpvBits: Ptr<u8>,
    lpbmi: Ptr<u8>, /* BITMAPINFO */
    ColorUse: u32,  /* DIB_USAGE */
) -> u32 {
    const DIB_PAL_COLORS: u32 = 1;
    const BI_RLE8: u32 = 1;
    const BI_RLE4: u32 = 2;
    let header = super::extra::dib_header(&ctx.memory, lpbmi.addr).filter(|h| {
        ColorUse <= DIB_PAL_INDICES
            && h.valid_format(true)
            && (ColorUse != DIB_PAL_INDICES || (h.bit_count == 1 && h.compression == BI_RGB))
    });
    let Some(header) = header else {
        kernel32::set_last_error(87); // ERROR_INVALID_PARAMETER
        return 0;
    };
    if header.compression == BI_BITFIELDS {
        // The masks are at bmiColors (offset 40), whatever the header's size.
        let masks = crate::guest::bytes(&ctx.memory, lpbmi.addr.wrapping_add(40), 12);
        let zero = masks.is_none_or(|m| {
            m.chunks(4)
                .any(|w| w.iter().all(|&b| b == 0) || w.len() != 4)
        });
        if zero {
            kernel32::set_last_error(87); // ERROR_INVALID_PARAMETER
            return 0;
        }
    }
    // Above 8 bits there's no table to map (bitmapinfo_from_user_bitmapinfo: biClrUsed 0).
    let pal_table = if ColorUse == DIB_PAL_COLORS && header.bit_count <= 8 {
        let Some(t) = super::extra::pal_colors_table(ctx, hdc, lpbmi.addr, &header) else {
            return 0;
        };
        Some(t)
    } else {
        None
    };
    let (bmp_dst, pin) = {
        let mut state = gdi32::lock();
        let bmp_dst = match state.objects.get(hbm) {
            Some(Object::Bitmap(b)) => b.clone(),
            _ => return 0,
        };
        let pin = state.pin_pixels(&[bmp_dst.pixels]);
        (bmp_dst, pin)
    };
    if ColorUse == DIB_PAL_INDICES && bmp_dst.bit_count != 1 {
        return 0;
    }
    if header.compression == BI_RLE4 || header.compression == BI_RLE8 {
        if cLines == 0 {
            return 0;
        }
        crate::faked::faked!(
            "gdi32",
            "SetDIBits of an RLE image: nothing written (its height returned)"
        );
        return header.height.unsigned_abs();
    }
    let height = header.height.unsigned_abs();
    // Wine's unsigned arithmetic: a bottom-up image's lines are cut to those above StartScan
    // (StartScan past the height wraps, leaving them uncut); a top-down image's aren't, but only
    // its first |biHeight| rows are read.
    let (lines, rows) = if header.height > 0 {
        let lines = cLines.min(height.wrapping_sub(StartScan));
        (lines, lines)
    } else {
        (cLines, cLines.min(height))
    };
    let off = i64::from(height)
        .saturating_sub(i64::from(lines))
        .saturating_sub(i64::from(StartScan));
    let top = off.max(0);
    let bottom = off
        .saturating_add(i64::from(rows))
        .min(i64::from(bmp_dst.height));
    let right = i64::from(header.width).min(i64::from(bmp_dst.width));
    if top >= bottom || right <= 0 {
        return lines;
    }
    let into = if bmp_dst.bit_count == 32 && bmp_dst.palette.is_empty() {
        DstFormat::Rgb32
    } else if bmp_dst.bit_count == 1 {
        DstFormat::Mono1
    } else {
        crate::faked::faked!(
            "gdi32",
            "SetDIBits into other than a 32-bit or a 1-bit bitmap: nothing written (the lines returned)"
        );
        return lines;
    };
    if bmp_dst.pixels == 0 {
        crate::faked::faked!(
            "gdi32",
            "SetDIBits into a bitmap without pixels: nothing written (the lines returned)"
        );
        return lines;
    }
    let parsed = usize::try_from(lpbmi.addr)
        .ok()
        .and_then(|at| ctx.memory.bytes.get(at..))
        .and_then(Bitmap::parse);
    let Some((mut bmp_src, _)) = parsed else {
        crate::faked::faked!(
            "gdi32",
            "SetDIBits of a BITMAPINFO Bitmap::parse doesn't read: nothing written (the lines returned)"
        );
        return lines;
    };
    if lpvBits.addr == 0 {
        crate::faked::faked!(
            "gdi32",
            "SetDIBits of NULL bits: nothing written (the lines returned)"
        );
        return lines;
    }
    bmp_src.pixels = lpvBits.addr;
    bmp_src.height = rows;
    if let Some(t) = pal_table {
        bmp_src.palette = t;
    }
    if ColorUse == DIB_PAL_INDICES {
        bmp_src.palette = pal_indices_table();
    }
    // Clamped to the bitmap's size above, so these fit an i32.
    let (top, bottom, right) = (top as i32, bottom as i32, right as i32);
    let src_top = i64::from(top).saturating_sub(off) as i32;
    let rect = (0, top, right, bottom.wrapping_sub(top));
    let src = (0, src_top, right, bottom.wrapping_sub(top));
    let Some(plan) = super::stretch_wine::plan_put(
        rect,
        src,
        (bmp_dst.width, bmp_dst.height),
        (bmp_src.width, bmp_src.height),
        super::BLACKONWHITE,
    ) else {
        return lines;
    };
    draw_plan(
        ctx,
        &plan,
        &bmp_src,
        &bmp_dst,
        &super::draw_clip::DrawClip::none(),
        into,
        Rop3::SRCCOPY,
    );
    pin.release(ctx);
    lines
}

// provenance: wine-port dlls/win32u/dib.c bitmapinfo_from_user_bitmapinfo (LGPL-2.1-or-later)
/// DIB_PAL_INDICES: the image's table is black then white, whatever its bmiColors hold.
fn pal_indices_table() -> Box<[gdi32::COLORREF]> {
    Box::new([
        gdi32::COLORREF::from_rgb(0, 0, 0),
        gdi32::COLORREF::from_rgb(0xff, 0xff, 0xff),
    ])
}

/// StretchDIBits' colour uses (wingdi.h) and the rop flag Wine strips.
const DIB_RGB_COLORS: u32 = 0;
const DIB_PAL_INDICES: u32 = 2;
const NOMIRRORBITMAP: u32 = 0x8000_0000;
const BI_RGB: u32 = 0;
const BI_BITFIELDS: u32 = 3;

/// A DIB (header `lpbmi`, pixels `lpBits`) stretched onto the DC. The number of scan lines:
/// |biHeight| for SRCCOPY, biHeight (negative for a top-down image) for any other rop; 0 for an
/// unknown DC (ERROR_INVALID_HANDLE), NULL bits, a BITMAPINFO or colour use Wine refuses
/// (ERROR_INVALID_PARAMETER), or a source rectangle that misses the image. Drawn: a SRCCOPY of an
/// uncompressed DIB_RGB_COLORS image into a 32-bit bitmap; anything else is counted but not
/// drawn (faked).
// Wine: dlls/gdi32/dc.c StretchDIBits (get_dc_attr: an unknown DC is 0, ERROR_INVALID_HANDLE as
// recorded in tools/wineprobe/gdi32_stretchdibits.wine.txt) -> dlls/win32u/dib.c
// NtGdiStretchDIBitsInternal (NULL bits: 0; bitmapinfo_from_user_bitmapinfo with compression
// allowed refuses: ERROR_INVALID_PARAMETER, 0) -> nulldrv_StretchDIBits (the rectangles:
// stretch_wine.rs stretch_dibits_coords; the destination through lp_to_dp; the return value set
// once the source rectangle meets the image, kept when nothing of the destination is visible) ->
// dibdrv_PutImage (copy or stretch: stretch_wine.rs plan_put).
#[win32_derive::dllexport(nolock)]
pub fn StretchDIBits(
    ctx: &mut Context,
    hdc: HDC,
    xDest: i32,
    yDest: i32,
    wDest: i32,
    hDest: i32,
    xSrc: i32,
    ySrc: i32,
    wSrc: i32,
    hSrc: i32,
    lpBits: u32,
    lpbmi: u32,
    iUsage: u32,
    rop: u32,
) -> i32 {
    let mut state = gdi32::lock();
    let Some(dc) = state.dcs.get(hdc) else {
        drop(state);
        kernel32::set_last_error(6); // ERROR_INVALID_HANDLE
        return 0;
    };
    let bmp_dst = dc.bitmap.1.clone();
    let layout = dc.mapping.layout;
    let mode = dc.stretch_mode;
    let p0 = dc.mapping.lp_to_dp(crate::POINT { x: xDest, y: yDest });
    let p1 = dc.mapping.lp_to_dp(crate::POINT {
        x: xDest.saturating_add(wDest),
        y: yDest.saturating_add(hDest),
    });
    let pin = state.pin_pixels(&[bmp_dst.pixels]);
    drop(state);
    if lpBits == 0 {
        return 0;
    }
    let header = super::extra::dib_header(&ctx.memory, lpbmi).filter(|h| {
        iUsage <= DIB_PAL_INDICES
            && h.valid_format(true)
            && (iUsage != DIB_PAL_INDICES || (h.bit_count == 1 && h.compression == BI_RGB))
    });
    let Some(header) = header else {
        kernel32::set_last_error(87); // ERROR_INVALID_PARAMETER
        return 0;
    };
    // Wine: dlls/win32u/dib.c nulldrv_StretchDIBits: under LAYOUT_RTL with NOMIRRORBITMAP the
    // mirrored destination (a negative width) is un-flipped (x += width, width = -width).
    let mut dst = (
        p0.x,
        p0.y,
        p1.x.saturating_sub(p0.x),
        p1.y.saturating_sub(p0.y),
    );
    if layout & super::LAYOUT_RTL != 0 && rop & NOMIRRORBITMAP != 0 {
        dst.0 = dst.0.saturating_add(dst.2);
        dst.2 = dst.2.saturating_neg();
    }
    let rop = rop & !NOMIRRORBITMAP;
    let Some((dst, src)) = super::stretch_wine::stretch_dibits_coords(
        dst,
        (xSrc, ySrc, wSrc, hSrc),
        (header.width, header.height),
        rop == SRCCOPY,
    ) else {
        return 0;
    };
    let lines = if rop == SRCCOPY {
        header.height.saturating_abs()
    } else {
        header.height
    };
    let uncompressed = header.compression == BI_RGB || header.compression == BI_BITFIELDS;
    if iUsage != DIB_RGB_COLORS
        || !uncompressed
        || bmp_dst.bit_count != 32
        || !bmp_dst.palette.is_empty()
    {
        crate::faked::faked!(
            "gdi32",
            "StretchDIBits other than an uncompressed DIB_RGB_COLORS image into a 32-bit bitmap: nothing drawn (the scan lines returned)"
        );
        return lines;
    }
    // Wine: dlls/win32u/dib.c nulldrv_StretchDIBits / dibdrv_PutImage: apply the ROP3 with the
    // DC's brush when the ROP uses the pattern.
    let code = (rop.wrapping_shr(16) & 0xff) as u8;
    let pat = if rop_uses_pat(rop) {
        match super::fill::solid_brush_pixel(hdc, &bmp_dst) {
            Ok(p) => p,
            Err(_) => {
                crate::faked::faked!(
                    "gdi32",
                    "StretchDIBits with a ROP that reads the brush, which isn't a solid one: nothing drawn (the scan lines returned)"
                );
                return lines;
            }
        }
    } else {
        0
    };
    let rop3 = Rop3 { code, pat };
    let parsed = usize::try_from(lpbmi)
        .ok()
        .and_then(|at| ctx.memory.bytes.get(at..))
        .and_then(Bitmap::parse);
    let Some((mut bmp_src, _)) = parsed else {
        // The colour table runs past the end of memory (Wine would fault reading it).
        return 0;
    };
    bmp_src.pixels = lpBits;
    let Some(plan) = super::stretch_wine::plan_put(
        dst,
        src,
        (bmp_dst.width, bmp_dst.height),
        (bmp_src.width, bmp_src.height),
        mode,
    ) else {
        return lines;
    };
    if mode == HALFTONE && plan.stretch {
        // Wine: dibdrv/bitblt.c stretch_bitmapinfo hands HALFTONE to the dib's halftone
        // primitive (an averaging filter); here it samples as COLORONCOLOR.
        crate::faked::faked!(
            "gdi32",
            "StretchDIBits in HALFTONE mode: sampled as COLORONCOLOR, not filtered"
        );
    }
    // Wine: dibdrv_PutImage clips StretchDIBits to the DC's clip region (get_clipped_rects).
    let clip = super::draw_clip::DrawClip::of(hdc);
    draw_plan(
        ctx,
        &plan,
        &bmp_src,
        &bmp_dst,
        &clip,
        DstFormat::Rgb32,
        rop3,
    );
    pin.release(ctx);
    lines
}

#[cfg(test)]
#[path = "tests_stretch_dibits.rs"]
mod tests_stretch_dibits;

#[cfg(test)]
#[path = "stretch_blt_wine_tests.rs"]
mod stretch_blt_wine_tests;

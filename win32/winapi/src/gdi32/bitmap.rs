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
    // Wine: dlls/win32u/bitblt.c NtGdiStretchBlt: a rop that doesn't read the source is a
    // PatBlt of the destination, whatever hdcSrc is (NULL included; issue 1000).
    if !gdi32::rop_uses_src(rop) {
        return gdi32::PatBlt(ctx, hdcDest, xDest, yDest, wDest, hDest, rop);
    }
    let state = gdi32::lock();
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
    drop(state);
    // Wine: dibdrv_StretchBlt -> dibdrv_PutImage writes only get_clipped_rects of the DC's
    // region; the stretch plan stays the unclipped one, so the pixels left are sampled the same.
    let clip = super::draw_clip::DrawClip::of(hdcDest);
    // Wine: dlls/win32u/bitblt.c NtGdiStretchBlt clears NOMIRRORBITMAP (615-619; it only keeps
    // a mirrored DC's bitmap the right way round: no RTL layouts here), and the dib driver
    // reads the ROP3 index, (rop >> 16) & 0xff, so CAPTUREBLT and the low word don't change what
    // is drawn. What is drawn: any ROP3 (fill.rs rop3) into a 32-bit or a 1-bit bitmap, from
    // any source depth read_pixels converts; the pattern is the DC's solid brush.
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
    } else {
        crate::faked::faked!(
            "gdi32",
            "StretchBlt/BitBlt into a bitmap other than a 32-bit or 1-bit one: nothing drawn"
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
    if !matches!(into, DstFormat::Rgb32) && plan.combine.is_some() {
        // Wine converts to 1 bit first and then ANDs or ORs the bits; here the colours are
        // combined, then converted.
        crate::faked::faked!(
            "gdi32",
            "StretchBlt shrinking into a 1-bit bitmap in BLACKONWHITE/WHITEONBLACK: colours combined before the 1-bit conversion"
        );
    }
    draw_plan(ctx, &plan, &bmp_src, &bmp_dst, &clip, into, rop3);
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
    let mut cached: Option<u32> = None;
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
            let bit = match into {
                DstFormat::Rgb32 => None,
                DstFormat::MonoDdb { bg } => Some(u32::from([r, g, b] == bg)),
                DstFormat::Mono1 => {
                    Some(super::fill::colorref_to_pixel(bmp_dst, [r, g, b]).unwrap_or(0))
                }
            };
            let x = usize::try_from(c.dst).unwrap_or(usize::MAX);
            if let Some(bit) = bit {
                let bit = if copy {
                    bit
                } else {
                    let d = super::fill::get_px(dst_row, x, 1);
                    super::fill::rop3(rop.code, rop.pat, bit, d) & 1
                };
                super::fill::set_px(dst_row, x, 1, bit);
                continue;
            }
            let mut px = if bmp_dst.bgrx {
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
    if super::draw_clip::DrawClip::of(hdc).is_set() {
        crate::faked::faked!(
            "gdi32",
            "SetDIBitsToDevice on a DC with a clip region: drawn unclipped (Wine clips to it)"
        );
    }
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
    if bmp_dst.pixels == 0 {
        // A screen DC's bitmap: no pixels behind it. Never write through guest address 0.
        crate::faked::faked!(
            "gdi32",
            "SetDIBitsToDevice into a bitmap without pixels (a screen DC's, a new memory DC's 1x1 default): nothing drawn"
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
        if bmp_dst.bgrx {
            // A DIB section's pixels are B, G, R, X (issue 1001: read_pixels' R, G, B, A went in
            // as they were, red and blue swapped). A 32-bit BI_RGB source's X byte is copied as
            // it is, as StretchBlt does; otherwise it is 0 (Wine's rgb_to_pixel).
            // (read_pixels makes A 0xff: the source's own byte 3 is read here.)
            let raw32 = bmp_src.bit_count == 32 && bmp_src.bgrx && bmp_src.palette.is_empty();
            let src_row = (row as usize)
                .saturating_mul(bmp_src.stride() as usize)
                .saturating_add((xSrc as usize).saturating_mul(4));
            for (i, px) in dst.chunks_exact_mut(4).enumerate() {
                if let [r, _, b, a] = px {
                    std::mem::swap(r, b);
                    *a = if raw32 {
                        pixels_src
                            .get(
                                src_row
                                    .saturating_add(i.saturating_mul(4))
                                    .saturating_add(3),
                            )
                            .copied()
                            .unwrap_or(0)
                    } else {
                        0
                    };
                }
            }
        }
    }
    cLines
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
#[win32_derive::dllexport]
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
    let state = gdi32::lock();
    let Some(dc) = state.dcs.get(hdc) else {
        drop(state);
        kernel32::set_last_error(6); // ERROR_INVALID_HANDLE
        return 0;
    };
    let bmp_dst = dc.bitmap.1.clone();
    let mode = dc.stretch_mode;
    let p0 = dc.mapping.lp_to_dp(crate::POINT { x: xDest, y: yDest });
    let p1 = dc.mapping.lp_to_dp(crate::POINT {
        x: xDest.saturating_add(wDest),
        y: yDest.saturating_add(hDest),
    });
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
    // (No DC here has a right-to-left layout, so NOMIRRORBITMAP has nothing to undo.)
    let rop = rop & !NOMIRRORBITMAP;
    let dst = (
        p0.x,
        p0.y,
        p1.x.saturating_sub(p0.x),
        p1.y.saturating_sub(p0.y),
    );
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
    if rop != SRCCOPY
        || iUsage != DIB_RGB_COLORS
        || !uncompressed
        || bmp_dst.bit_count != 32
        || !bmp_dst.palette.is_empty()
    {
        crate::faked::faked!(
            "gdi32",
            "StretchDIBits other than a SRCCOPY of an uncompressed DIB_RGB_COLORS image into a 32-bit bitmap: nothing drawn (the scan lines returned)"
        );
        return lines;
    }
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
    // Wine clips StretchDIBits to the DC's region too (dibdrv PutImage, get_clipped_rects); here
    // it is drawn unclipped, as before the shared draw_plan, and said so.
    let clip = super::draw_clip::DrawClip::of(hdc);
    if clip.is_set() {
        crate::faked::faked!(
            "gdi32",
            "StretchDIBits on a DC with a clip region: drawn unclipped (Wine clips to it)"
        );
    }
    draw_plan(
        ctx,
        &plan,
        &bmp_src,
        &bmp_dst,
        &super::draw_clip::DrawClip::none(),
        DstFormat::Rgb32,
        Rop3::SRCCOPY,
    );
    lines
}

#[cfg(test)]
#[path = "tests_stretch_dibits.rs"]
mod tests_stretch_dibits;

#[cfg(test)]
#[path = "stretch_blt_wine_tests.rs"]
mod stretch_blt_wine_tests;

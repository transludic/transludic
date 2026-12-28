//! Filling a device rectangle of a DC's bitmap with its brush under a binary raster operation
//! (PatBlt), at every DIB depth: Wine's dibdrv solid fill. A rop2 becomes AND and XOR masks of
//! the brush's pixel (dlls/win32u/dibdrv/dibdrv.h calc_and_xor_masks), and each destination
//! pixel becomes (pixel & and) ^ xor (dlls/win32u/dibdrv/primitives.c solid_rects_*).
//! Pattern brushes tile their pattern (pattern.rs), hatched ones their hatch (hatch.rs).
// provenance-default: wine-informed dlls/win32u/dibdrv/graphics.c dibdrv_PatBlt, dlls/win32u/dibdrv/objects.c get_pixel_color, make_rgb_colorref, solid_brush, dlls/win32u/dibdrv/primitives.c colorref_to_pixel_*, solid_rects_*

use crate::{
    bitmap_format::Bitmap,
    gdi32::{self, COLORREF, HDC, HGDIOBJ, LogBrush},
};

pub(crate) const R2_BLACK: u32 = 1;
pub(crate) const R2_NOT: u32 = 6;
pub(crate) const R2_NOP: u32 = 11;
pub(crate) const R2_WHITE: u32 = 16;
const BS_SOLID: u32 = 0;
const BS_NULL: u32 = 1;
const BS_HATCHED: u32 = 2;
const BS_PATTERN: u32 = 3;
const BS_DIBPATTERN: u32 = 5;

/// The binary rop a ternary one is when the source is ignored. Wine: dlls/win32u/dibdrv/
/// graphics.c get_rop2_from_rop.
pub(crate) fn rop2_from_rop3(rop: u32) -> u32 {
    ((rop.wrapping_shr(18) & 0x0c) | (rop.wrapping_shr(16) & 0x03)).wrapping_add(1)
}

/// The AND and XOR masks of `rop2` (R2_BLACK..=R2_WHITE) with pen or brush pixel `p`: the
/// destination's new value is (d & and) ^ xor. Bit k of rop2 - 1 is the result for
/// (p, d) = (0, 0), (0, 1), (1, 0), (1, 1) at k = 0..3 (the R2_* truth table), so xor is the
/// result where d is 0 and and is where it differs from the result where d is 1. Wine:
/// dlls/win32u/dibdrv/dibdrv.h calc_and_xor_masks (the same masks from its rop code table).
pub(crate) fn rop2_masks(rop2: u32, p: u32) -> (u32, u32) {
    let t = rop2.wrapping_sub(1) & 0xf;
    let m = |bit: u32| if t & bit != 0 { u32::MAX } else { 0 };
    let d0 = (!p & m(1)) | (p & m(4));
    let d1 = (!p & m(2)) | (p & m(8));
    (d0 ^ d1, d0)
}

/// The colour table a bitmap of 8 bits or fewer maps colours with: its own, or black and white
/// for a monochrome device bitmap without both entries (Wine: get_dib_color_table's default
/// for 1 bpp), as a new memory DC's 1x1 default bitmap, whose table here is black alone.
/// Borrowed, not copied: it is looked up on every pixel colour.
pub(super) fn color_table(bmp: &Bitmap) -> &[COLORREF] {
    static MONO: [COLORREF; 2] = [COLORREF(0), COLORREF(0x00ff_ffff)];
    if bmp.bit_count == 1 && !bmp.dib && bmp.palette.len() < 2 {
        &MONO
    } else {
        &bmp.palette
    }
}

/// `v`'s top bits in the field `mask`. Wine: dlls/win32u/dibdrv/primitives.c put_field.
pub(crate) fn put_field(v: u8, mask: u32) -> u32 {
    if mask == 0 {
        return 0;
    }
    let shift = mask.trailing_zeros();
    let len = mask.wrapping_shr(shift).trailing_ones();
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
    pixel & mask
}

/// The index of the first colour table entry nearest `rgb` by squared distance. Wine:
/// dlls/win32u/dibdrv/primitives.c rgb_to_pixel_colortable.
pub(super) fn nearest_index(table: &[COLORREF], [r, g, b]: [u8; 3]) -> u32 {
    let mut best = (u32::MAX, 0u32);
    for (i, e) in (0u32..).zip(table) {
        let [er, eg, eb] = e.to_rgb();
        let d = |x: u8, y: u8| u32::from(x.abs_diff(y)).pow(2);
        let diff = d(r, er).saturating_add(d(g, eg)).saturating_add(d(b, eb));
        if diff == 0 {
            return i;
        }
        if diff < best.0 {
            best = (diff, i);
        }
    }
    best.1
}

/// The pixel value of the colour `rgb` in `bmp`, None for a bitmap of 8 bits or fewer without a
/// colour table. 32 bits: B, G, R bytes of a DIB (R, G, B of a host surface); 24: B, G, R;
/// 16 and BI_BITFIELDS: each colour's top bits in its mask; 8 and fewer: the nearest colour
/// table entry. Wine: dlls/win32u/dibdrv/primitives.c colorref_to_pixel_888, _masks, _555,
/// _colortable.
pub(super) fn colorref_to_pixel(bmp: &Bitmap, [r, g, b]: [u8; 3]) -> Option<u32> {
    let (r32, g32, b32) = (u32::from(r), u32::from(g), u32::from(b));
    match bmp.bit_count {
        32 if !bmp.bitfields && !bmp.bgrx => Some(r32 | g32 << 8 | b32 << 16),
        24 | 32 if !bmp.bitfields => Some(r32 << 16 | g32 << 8 | b32),
        16 | 32 => {
            let [rm, gm, bm] = bmp.masks;
            Some(put_field(r, rm) | put_field(g, gm) | put_field(b, bm))
        }
        1 | 4 | 8 => {
            let table = color_table(bmp);
            (!table.is_empty()).then(|| nearest_index(table, [r, g, b]))
        }
        _ => None,
    }
}

/// The pixel a brush or pen of `color` draws in `bmp`, the DC's background colour `bk`
/// settling monochrome bitmaps. Wine: dlls/win32u/dibdrv/objects.c get_pixel_color
/// (mono_fixup) and make_rgb_colorref: PALETTEINDEX is the DC palette's entry; DIBINDEX is
/// the index itself (0 past the colour table); at 1 bpp an exact colour table match is its
/// entry, else the entry the background colour isn't.
pub(crate) fn pixel_color(
    hdc: HDC,
    bmp: &Bitmap,
    color: u32,
    bk: u32,
    mono_fixup: bool,
) -> Option<u32> {
    let table = color_table(bmp);
    let rgb = if color & (1 << 24) != 0 {
        COLORREF(gdi32::dc_palette_rgb(hdc, color as u16)).to_rgb()
    } else if color >> 16 == 0x10ff {
        let index = color & 0xffff;
        let size = 1u32.checked_shl(bmp.bit_count.into()).unwrap_or(0);
        if bmp.bit_count > 8 || table.is_empty() || index >= size {
            return Some(0);
        }
        return Some(index);
    } else {
        COLORREF(color).to_rgb()
    };
    if bmp.bit_count != 1 || !mono_fixup {
        return colorref_to_pixel(bmp, rgb);
    }
    let [r, g, b] = rgb;
    let quad = COLORREF::from_rgb(r, g, b);
    if let Some(i) = table
        .iter()
        .take(2)
        .position(|e| e.to_rgb() == quad.to_rgb())
    {
        return Some(i as u32);
    }
    let bk_pixel = pixel_color(hdc, bmp, bk, bk, false)?;
    Some(if color == bk {
        bk_pixel
    } else {
        u32::from(bk_pixel == 0)
    })
}

/// The colour pixel value `pixel` of `bmp` stands for: a colour table entry (black past the
/// table), a 16-bit or BI_BITFIELDS pixel's fields scaled up to 8 bits, B, G, R bytes; as
/// GetPixel reads it (the pixel is put into a one-pixel row and read back). Wine: dlls/win32u/
/// dibdrv/primitives.c pixel_to_colorref_*.
pub(crate) fn pixel_to_colorref(bmp: &Bitmap, pixel: u32) -> COLORREF {
    if bmp.bit_count <= 8 {
        // The entry of the table pixels map through (a 1-bit DDB's black and white whatever
        // its own table), black past it.
        let entry = usize::try_from(pixel)
            .ok()
            .and_then(|i| color_table(bmp).get(i).copied())
            .unwrap_or_default();
        let [r, g, b] = entry.to_rgb();
        return COLORREF::from_rgb(r, g, b);
    }
    let mut row = [0u8; 4];
    set_px(&mut row, 0, u32::from(bmp.bit_count), pixel);
    let mut rgba = [0u8; 4];
    bmp.read_pixels(&row, 0, 0, 1, &mut rgba);
    let [r, g, b, _] = rgba;
    COLORREF::from_rgb(r, g, b)
}

/// The selected brush's LOGBRUSH (a null handle: the stock WHITE_BRUSH a new DC has).
fn selected_logbrush(brush: HGDIOBJ) -> Option<LogBrush> {
    if brush.is_null() {
        return Some(LogBrush {
            style: BS_SOLID,
            color: 0x00ff_ffff,
            hatch: 0,
        });
    }
    gdi32::logbrush_of(brush)
}

/// The pixel `hdc`'s selected brush draws in `bmp` when it is a solid brush; Err(what) for one
/// a blit's ternary raster operation can't use here (hatched, pattern or null brush, a deleted
/// one, a palette-less low-depth bitmap). Wine: dlls/win32u/dibdrv/objects.c solid_brush.
pub(crate) fn solid_brush_pixel(hdc: HDC, bmp: &Bitmap) -> Result<u32, &'static str> {
    let Some((brush, bk)) = gdi32::lock().dcs.get(hdc).map(|dc| (dc.brush, dc.bk_color)) else {
        return Err("no DC");
    };
    match selected_logbrush(brush) {
        Some(lb) if lb.style == BS_SOLID => {
            pixel_color(hdc, bmp, lb.color, bk, true).ok_or("a bitmap without a colour table")
        }
        Some(lb) if lb.style == BS_NULL => Err("a null brush"),
        Some(_) => Err("a hatched or pattern brush"),
        None => Err("a deleted brush"),
    }
}

/// A ternary raster operation's result for pattern, source and destination bits `p`, `s`, `d`:
/// bit (p, s, d) = 4p + 2s + d of the ROP3 index `code` is the result there ("Ternary Raster
/// Operations", Microsoft docs: PATCOPY 0xF0 is P, SRCCOPY 0xCC S, DSTINVERT 0x55 ~D), for each
/// bit of the words at once.
pub(crate) fn rop3(code: u8, p: u32, s: u32, d: u32) -> u32 {
    let mut out = 0;
    for i in 0..8u8 {
        if code & (1 << i) != 0 {
            let pick = |v: u32, bit: u8| if i & bit != 0 { v } else { !v };
            out |= pick(p, 4) & pick(s, 2) & pick(d, 1);
        }
    }
    out
}

/// Fills the device rectangle from (x0, y0) to (x1, y1) (either corner first) of `hdc`'s bitmap
/// with its brush under `rop2`, clipped to the bitmap and clip region (draw_clip.rs), as a
/// shape's inside is filled: a hollow brush draws nothing, whatever the mix (recorded:
/// testdata/pen_pictures.wine.txt "a hollow brush under other mixes", PaintRgn's likewise).
pub(crate) fn fill_rect(
    memory: &mut runtime::Memory,
    hdc: HDC,
    rect: (i32, i32, i32, i32),
    rop2: u32,
) {
    fill_with(memory, hdc, None, rect, rop2, false);
}

/// fill_rect with `brush` in place of the DC's selected one (FillRgn, FrameRgn).
pub(crate) fn fill_rect_with(
    memory: &mut runtime::Memory,
    hdc: HDC,
    brush: HGDIOBJ,
    rect: (i32, i32, i32, i32),
    rop2: u32,
) {
    fill_with(memory, hdc, Some(brush), rect, rop2, false);
}

/// PatBlt's fill: as fill_rect, but R2_BLACK, R2_WHITE and R2_NOT (BLACKNESS, WHITENESS,
/// DSTINVERT) don't use the brush, so a hollow one makes no difference to them (recorded:
/// testdata/pen_rules.wine.txt "a hollow brush").
pub(crate) fn pat_blt(
    memory: &mut runtime::Memory,
    hdc: HDC,
    rect: (i32, i32, i32, i32),
    rop2: u32,
) {
    let brushless = matches!(rop2, R2_BLACK | R2_NOT | R2_WHITE);
    fill_with(memory, hdc, None, rect, rop2, brushless);
}

fn fill_with(
    memory: &mut runtime::Memory,
    hdc: HDC,
    given: Option<HGDIOBJ>,
    (x0, y0, x1, y1): (i32, i32, i32, i32),
    rop2: u32,
    brushless: bool,
) {
    let (bmp, brush, bk, text, org, pin) = {
        let mut state = gdi32::lock();
        let Some(dc) = state.dcs.get(hdc) else {
            return;
        };
        let bmp = dc.bitmap.1.clone();
        let brush = given.unwrap_or(dc.brush);
        let (bk, text, org) = (dc.bk_color, dc.text_color, dc.brush_org);
        let pin = state.pin_pixels(&[bmp.pixels]);
        (bmp, brush, bk, text, org, pin)
    };
    if rop2 == R2_NOP {
        return;
    }
    let brush_color = !matches!(rop2, R2_BLACK | R2_NOT | R2_WHITE);
    let pixel = if brushless {
        0
    } else {
        match selected_logbrush(brush) {
            Some(lb) if lb.style == BS_NULL => return,
            _ if !brush_color => 0,
            Some(lb) if lb.style == BS_SOLID => {
                let Some(p) = pixel_color(hdc, &bmp, lb.color, bk, true) else {
                    crate::faked::faked!(
                        "gdi32",
                        "brush fill into a bitmap of 8 bits or fewer without a colour table: nothing drawn"
                    );
                    return;
                };
                p
            }
            Some(lb) if matches!(lb.style, BS_PATTERN | BS_DIBPATTERN) => {
                let Some(pat) = gdi32::brush_pattern(brush) else {
                    crate::faked::faked!(
                        "gdi32",
                        "brush fill with a pattern brush whose pattern couldn't be read: nothing drawn"
                    );
                    return;
                };
                // Wine: dibdrv_PatBlt fills get_clipped_rects with the pattern (pattern_brush).
                let ordered = (x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1));
                let rects = super::draw_clip::DrawClip::of(hdc).rects(ordered);
                super::pattern::pattern_fill(
                    memory,
                    hdc,
                    &bmp,
                    &pat,
                    &rects,
                    rop2,
                    org,
                    (text, bk),
                );
                pin.release_mem(memory);
                return;
            }
            Some(lb) if lb.style == BS_HATCHED => {
                let ordered = (x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1));
                super::hatch::fill_hatched(memory, hdc, &bmp, lb, ordered, rop2);
                pin.release_mem(memory);
                return;
            }
            Some(_) => {
                crate::faked::faked!(
                    "gdi32",
                    "brush fill with a brush of an unknown style: nothing drawn"
                );
                return;
            }
            None => {
                crate::faked::faked!(
                    "gdi32",
                    "brush fill with a selected brush that was deleted: nothing drawn (Wine keeps it until deselected)"
                );
                return;
            }
        }
    };
    let (and, xor) = rop2_masks(rop2, pixel);
    // Wine: dibdrv_PatBlt fills get_clipped_rects of the ordered rectangle and the DC's region.
    let ordered = (x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1));
    for r in super::draw_clip::DrawClip::of(hdc).rects(ordered) {
        solid_rect(memory, &bmp, r, and, xor);
    }
    pin.release_mem(memory);
}

/// Every pixel of the rectangle (normalised, clipped to the bitmap) becomes (pixel & and) ^ xor
/// in its bitmap's depth; a host surface's alpha byte stays opaque. Wine: dlls/win32u/dibdrv/
/// primitives.c solid_rects_32/24/16/8/4/1.
pub(crate) fn solid_rect(
    memory: &mut runtime::Memory,
    bmp: &Bitmap,
    (x0, y0, x1, y1): (i32, i32, i32, i32),
    and: u32,
    xor: u32,
) {
    let (bw, bh) = (i64::from(bmp.width), i64::from(bmp.height));
    let (x0, x1, y0, y1) = (i64::from(x0), i64::from(x1), i64::from(y0), i64::from(y1));
    // max-then-min, not clamp: clamp panics if a bad header leaves the bound below 0.
    let (left, right) = (x0.min(x1).max(0).min(bw), x0.max(x1).max(0).min(bw));
    let (top, bottom) = (y0.min(y1).max(0).min(bh), y0.max(y1).max(0).min(bh));
    if left >= right || top >= bottom {
        return;
    }
    if bmp.pixels == 0 {
        // A screen DC's bitmap (GetDC(NULL), CreateDC("DISPLAY")) or a new memory DC's 1x1
        // default has no pixels here: never written through guest address 0 (issue 1857).
        crate::faked::faked!(
            "gdi32",
            "brush fill into a bitmap without pixels (a screen DC's, a new memory DC's 1x1 default): nothing drawn"
        );
        return;
    }
    let bpp = u32::from(bmp.bit_count);
    if !matches!(bpp, 1 | 4 | 8 | 16 | 24 | 32) {
        crate::faked::faked!(
            "gdi32",
            "brush fill into a bitmap of an unknown depth: nothing drawn"
        );
        return;
    }
    #[cfg(test)]
    super::bitmap::test_in_draw();
    let host32 = bpp == 32 && !bmp.bgrx && !bmp.bitfields;
    let stride = bmp.stride() as usize;
    let Some(pixels) = crate::guest::bytes_mut(memory, bmp.pixels, bmp.pixels_len()) else {
        return;
    };
    for y in top..bottom {
        // (A bottom-up DIB's first row in memory is its last on screen.)
        let row = if bmp.is_bottom_up {
            bh.saturating_sub(y).saturating_sub(1)
        } else {
            y
        };
        let at = usize::try_from(row).unwrap_or(0).saturating_mul(stride);
        let Some(line) = pixels.get_mut(at..at.saturating_add(stride)) else {
            continue;
        };
        for x in left..right {
            let x = usize::try_from(x).unwrap_or(0);
            let v = (get_px(line, x, bpp) & and) ^ xor;
            set_px(line, x, bpp, if host32 { v | 0xff00_0000 } else { v });
        }
    }
}

/// Pixel `x` of a row of `bpp` bits (1 and 4 bits: the high bits are the leftmost pixel).
pub(super) fn get_px(line: &[u8], x: usize, bpp: u32) -> u32 {
    let byte = |i: usize| u32::from(line.get(i).copied().unwrap_or(0));
    match bpp {
        1 => byte(x >> 3).wrapping_shr(7u32.wrapping_sub((x & 7) as u32)) & 1,
        4 => byte(x >> 1).wrapping_shr(if x & 1 == 0 { 4 } else { 0 }) & 0xf,
        8 => byte(x),
        16 => {
            let i = x.saturating_mul(2);
            byte(i) | byte(i.saturating_add(1)) << 8
        }
        24 => {
            let i = x.saturating_mul(3);
            byte(i) | byte(i.saturating_add(1)) << 8 | byte(i.saturating_add(2)) << 16
        }
        _ => {
            let i = x.saturating_mul(4);
            u32::from_le_bytes([0, 1, 2, 3].map(|k| byte(i.saturating_add(k)) as u8))
        }
    }
}

/// Sets pixel `x` of a row of `bpp` bits to `v`'s low `bpp` bits.
pub(super) fn set_px(line: &mut [u8], x: usize, bpp: u32, v: u32) {
    let mut put = |i: usize, keep: u8, b: u8| {
        if let Some(o) = line.get_mut(i) {
            *o = (*o & keep) | (b & !keep);
        }
    };
    match bpp {
        1 => {
            let bit = 0x80u8.wrapping_shr((x & 7) as u32);
            put(x >> 3, !bit, if v & 1 != 0 { bit } else { 0 });
        }
        4 => {
            let (keep, b) = if x & 1 == 0 {
                (0x0f, ((v & 0xf) as u8) << 4)
            } else {
                (0xf0, (v & 0xf) as u8)
            };
            put(x >> 1, keep, b);
        }
        _ => {
            let n = (bpp >> 3) as usize;
            let at = x.saturating_mul(n);
            for (k, b) in v.to_le_bytes().into_iter().take(n).enumerate() {
                put(at.saturating_add(k), 0, b);
            }
        }
    }
}

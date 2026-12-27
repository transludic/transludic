//! Pattern brushes' patterns (CreatePatternBrush, CreateDIBPatternBrushPt, CreateBrushIndirect's
//! BS_PATTERN and BS_DIBPATTERN(PT)): the bitmap or packed DIB is copied when the brush is made
//! (a deleted bitmap's brush still paints it: brush.c test_pattern_brush), and a fill (PatBlt,
//! FillRect) tiles it from the DC's brush origin, each pattern pixel turned into the destination's
//! pixel under the rop2's AND and XOR masks.
//!
//! The pattern's colours: a monochrome device bitmap's pattern (no colour table) is copied as it
//! is into a monochrome device bitmap and is the DC's text colour (0 bits) and background colour
//! (1 bits) anywhere else; a DIB_PAL_COLORS pattern's colour table is the DC's palette at fill
//! time; other patterns have their own colours. Into a monochrome destination, colour patterns
//! are dithered with Wine's 16x16 Bayer matrix. Hatched brushes are hatch.rs's.
// provenance-default: wine-informed dlls/win32u/brush.c store_brush_pattern, copy_bitmap, dlls/win32u/dib.c copy_packed_dib, bitmap_info_size, bitmapinfo_from_user_bitmapinfo, fill_color_table_from_pal_colors, dlls/win32u/dibdrv/objects.c select_pattern_brush, matching_pattern_format, create_pattern_brush_bits, dlls/win32u/dibdrv/primitives.c calc_brush_offset, pattern_rects_*, rgb_to_pixel_mono

use crate::{
    POINT,
    bitmap_format::{Bitmap, MASKS_555},
    gdi32::{self, COLORREF, HDC, Object},
};

use super::fill::{color_table, colorref_to_pixel, get_px, nearest_index, rop2_masks, set_px};

const DIB_PAL_COLORS: u32 = 1;
const DIB_PAL_INDICES: u32 = 2;
const BI_BITFIELDS: u32 = 3;

/// A pattern brush's pattern, copied when the brush was made.
pub(crate) struct Pattern {
    /// Its format and size (`pixels` unused; rows top-down, at the width's DIB stride).
    fmt: Bitmap,
    /// Its rows, the top one first.
    rows: Box<[u8]>,
    /// A monochrome device bitmap's pattern: it has no colour table of its own.
    mono_ddb: bool,
    /// DIB_PAL_COLORS: each colour table entry's index into the DC's palette.
    pal_indices: Option<Box<[u16]>>,
}

/// A monochrome device bitmap: 1 bpp and not a DIB section (Wine's DDBs have no colour table;
/// ours carry a black and white one: CreateBitmap, extra.rs).
fn is_mono_ddb(bmp: &Bitmap) -> bool {
    bmp.bit_count == 1 && !bmp.dib
}

/// `fmt`'s rows from `src` (rows of `src_stride` bytes, the last row first when `bottom_up`),
/// top row first at `fmt`'s stride. None for an empty pattern.
fn copy_rows(fmt: &Bitmap, src: &[u8], src_stride: usize, bottom_up: bool) -> Option<Box<[u8]>> {
    let stride = fmt.stride() as usize;
    let height = fmt.height as usize;
    if stride == 0 || height == 0 {
        return None;
    }
    let mut rows = vec![0u8; stride.checked_mul(height)?];
    for y in 0..height {
        let Some(dst) =
            rows.get_mut(y.saturating_mul(stride)..y.saturating_add(1).saturating_mul(stride))
        else {
            break;
        };
        let row = if bottom_up {
            height.saturating_sub(y).saturating_sub(1)
        } else {
            y
        };
        let at = row.saturating_mul(src_stride);
        let n = stride.min(src_stride);
        if let (Some(s), Some(d)) = (src.get(at..at.saturating_add(n)), dst.get_mut(..n)) {
            for (d, s) in d.iter_mut().zip(s) {
                *d = *s;
            }
        }
    }
    Some(rows.into_boxed_slice())
}

impl Pattern {
    #[cfg(test)]
    pub(super) fn rows(&self) -> &[u8] {
        &self.rows
    }

    /// CreatePatternBrush's copy of bitmap `bmp` (Wine: brush.c copy_bitmap, the bitmap's
    /// image in its own format). None for an empty bitmap.
    pub(crate) fn of_bitmap(mem: &runtime::Memory, bmp: &Bitmap) -> Option<Pattern> {
        let fmt = Bitmap {
            width: bmp.width,
            height: bmp.height,
            is_bottom_up: false,
            bit_count: bmp.bit_count,
            palette: bmp.palette.clone(),
            pixels: 0,
            bgrx: bmp.bgrx,
            masks: bmp.masks,
            bitfields: bmp.bitfields,
            dib: bmp.dib,
            foreign_bits: false,
            pitch: None,
        };
        let src = if bmp.pixels == 0 {
            // A new memory DC's 1x1 default and screen bitmaps have no pixels: a 0 pattern.
            crate::faked::faked!(
                "gdi32",
                "pattern brush of a bitmap without pixels: its pattern is all 0 pixels"
            );
            &[][..]
        } else if let Some(bits) = crate::guest::bytes(mem, bmp.pixels, bmp.pixels_len()) {
            bits
        } else {
            crate::faked::faked!(
                "gdi32",
                "pattern brush of a bitmap whose pixels can't be read: its pattern is all 0 pixels"
            );
            &[][..]
        };
        let rows = copy_rows(&fmt, src, bmp.stride() as usize, bmp.is_bottom_up)?;
        Some(Pattern {
            mono_ddb: is_mono_ddb(bmp),
            fmt,
            rows,
            pal_indices: None,
        })
    }

    /// CreateDIBPatternBrushPt's copy of the packed DIB at `addr` (its header already checked:
    /// extra.rs DibHeader::valid_format), colours by `usage`. The colour table is biClrUsed
    /// entries (0: all) but at most 1 << biBitCount, the rest black; DIB_PAL_INDICES is black and
    /// white; the bits follow the table as the caller laid it out (Wine: dib.c bitmap_info_size:
    /// biClrUsed entries, at most 256, RGBQUADs or WORDs). None when the bits can't be read.
    pub(crate) fn of_packed_dib(mem: &runtime::Memory, addr: u32, usage: u32) -> Option<Pattern> {
        let h = super::extra::dib_header(mem, addr)?;
        let bpp = u8::try_from(h.bit_count).ok()?;
        let core = h.header_size == 12;
        let clr_used = if core {
            0
        } else {
            mem.read::<u32>(addr.wrapping_add(32))
        };
        let bitfields = !core && h.compression == BI_BITFIELDS;
        let entry = if usage == 0 {
            if core { 3 } else { 4 }
        } else {
            2
        };
        let max = 1usize
            .checked_shl(u32::from(bpp))
            .filter(|_| bpp <= 8)
            .unwrap_or(0);
        let in_memory = if core {
            max
        } else if clr_used != 0 {
            (clr_used as usize).min(256)
        } else {
            max
        };
        let header = if core {
            12
        } else {
            (h.header_size as usize).max(if bitfields { 52 } else { 40 })
        };
        let info_size = header.checked_add(in_memory.checked_mul(entry)?)?;
        let colors = if clr_used == 0 {
            max
        } else {
            (clr_used as usize).min(max)
        };
        let table_at = addr.wrapping_add(h.header_size);
        let mut palette = vec![COLORREF::default(); max];
        let mut pal_indices = None;
        match usage {
            DIB_PAL_COLORS => {
                let raw = crate::guest::bytes(mem, table_at, colors.checked_mul(2)?)?;
                pal_indices = Some(
                    raw.chunks_exact(2)
                        .map(|w| {
                            u16::from_le_bytes([
                                w.first().copied().unwrap_or(0),
                                w.get(1).copied().unwrap_or(0),
                            ])
                        })
                        .collect::<Box<[u16]>>(),
                );
            }
            DIB_PAL_INDICES => {
                if let Some(white) = palette.get_mut(1) {
                    *white = COLORREF::from_rgb(0xff, 0xff, 0xff);
                }
            }
            _ => {
                let raw = crate::guest::bytes(mem, table_at, colors.checked_mul(entry)?)?;
                for (k, t) in palette.iter_mut().enumerate().take(colors) {
                    let at = k.saturating_mul(entry);
                    let b = |i: usize| raw.get(at.saturating_add(i)).copied().unwrap_or(0);
                    *t = COLORREF::from_rgb(b(2), b(1), b(0));
                }
            }
        }
        let masks = if bitfields {
            mem.read::<[u32; 3]>(addr.wrapping_add(40))
        } else {
            MASKS_555
        };
        let fmt = Bitmap {
            width: u32::try_from(h.width).ok()?,
            height: h.height.unsigned_abs(),
            is_bottom_up: false,
            bit_count: bpp,
            palette: palette.into_boxed_slice(),
            pixels: 0,
            bgrx: true,
            masks,
            bitfields,
            dib: true,
            foreign_bits: false,
            pitch: None,
        };
        let stride = fmt.stride() as usize;
        let bits = crate::guest::bytes(
            mem,
            addr.wrapping_add(u32::try_from(info_size).ok()?),
            fmt.pixels_len(),
        )?;
        let rows = copy_rows(&fmt, bits, stride, h.height > 0)?;
        Some(Pattern {
            fmt,
            rows,
            mono_ddb: false,
            pal_indices,
        })
    }
}

/// Wine: dlls/win32u/dibdrv/primitives.c bayer_16x16 (the ordered dither matrix).
const BAYER: [[u8; 16]; 16] = [
    [
        0, 128, 32, 160, 8, 136, 40, 168, 2, 130, 34, 162, 10, 138, 42, 170,
    ],
    [
        192, 64, 224, 96, 200, 72, 232, 104, 194, 66, 226, 98, 202, 74, 234, 106,
    ],
    [
        48, 176, 16, 144, 56, 184, 24, 152, 50, 178, 18, 146, 58, 186, 26, 154,
    ],
    [
        240, 112, 208, 80, 248, 120, 216, 88, 242, 114, 210, 82, 250, 122, 218, 90,
    ],
    [
        12, 140, 44, 172, 4, 132, 36, 164, 14, 142, 46, 174, 6, 134, 38, 166,
    ],
    [
        204, 76, 236, 108, 196, 68, 228, 100, 206, 78, 238, 110, 198, 70, 230, 102,
    ],
    [
        60, 188, 28, 156, 52, 180, 20, 148, 62, 190, 30, 158, 54, 182, 22, 150,
    ],
    [
        252, 124, 220, 92, 244, 116, 212, 84, 254, 126, 222, 94, 246, 118, 214, 86,
    ],
    [
        3, 131, 35, 163, 11, 139, 43, 171, 1, 129, 33, 161, 9, 137, 41, 169,
    ],
    [
        195, 67, 227, 99, 203, 75, 235, 107, 193, 65, 225, 97, 201, 73, 233, 105,
    ],
    [
        51, 179, 19, 147, 59, 187, 27, 155, 49, 177, 17, 145, 57, 185, 25, 153,
    ],
    [
        243, 115, 211, 83, 251, 123, 219, 91, 241, 113, 209, 81, 249, 121, 217, 89,
    ],
    [
        15, 143, 47, 175, 7, 135, 39, 167, 13, 141, 45, 173, 5, 133, 37, 165,
    ],
    [
        207, 79, 239, 111, 199, 71, 231, 103, 205, 77, 237, 109, 197, 69, 229, 101,
    ],
    [
        63, 191, 31, 159, 55, 183, 23, 151, 61, 189, 29, 157, 53, 181, 21, 149,
    ],
    [
        255, 127, 223, 95, 247, 119, 215, 87, 253, 125, 221, 93, 245, 117, 213, 85,
    ],
];

/// The colour `color` (a text or background colour) stands for in `bmp`: PALETTEINDEX the DC
/// palette's entry, DIBINDEX the colour table's (black past it), else itself. Wine:
/// dlls/win32u/dibdrv/objects.c make_rgb_colorref.
fn rgb_of(hdc: HDC, bmp: &Bitmap, color: u32) -> COLORREF {
    if color & (1 << 24) != 0 {
        return COLORREF(gdi32::dc_palette_rgb(hdc, color as u16) & 0x00ff_ffff);
    }
    if color >> 16 == 0x10ff {
        let table = color_table(bmp);
        let i = (color & 0xffff) as usize;
        return match table.get(i) {
            Some(c) if bmp.bit_count <= 8 => *c,
            _ => COLORREF(0),
        };
    }
    COLORREF(color & 0x00ff_ffff)
}

/// The colour table a ≤ 8-bit pattern's pixels index at fill time (see the module comment);
/// entries past the table are black. Wine: select_pattern_brush, fill_color_table_from_pal_colors.
fn resolve_table(
    hdc: HDC,
    bmp: &Bitmap,
    pat: &Pattern,
    text: u32,
    bk: u32,
    out: &mut [COLORREF; 256],
) {
    if pat.mono_ddb {
        for (t, c) in out.iter_mut().zip([text, bk]) {
            *t = rgb_of(hdc, bmp, c);
        }
        return;
    }
    if let Some(ix) = &pat.pal_indices {
        let hpal = gdi32::dc_selected_palette(hdc).unwrap_or_else(gdi32::default_palette);
        let state = gdi32::lock();
        let entries: &[u32] = match state.objects.get(hpal) {
            Some(Object::Palette(e)) => e,
            _ => &[],
        };
        // get_palette_entries(palette, 0, colors): count = min(colors, palette size).
        let count = ix.len().min(entries.len());
        if count == 0 {
            crate::faked::faked!(
                "gdi32",
                "DIB_PAL_COLORS pattern with an empty palette: its colours are black"
            );
        }
        for (t, &i) in out.iter_mut().zip(ix.iter()) {
            let e = usize::from(i)
                .checked_rem(count)
                .and_then(|k| entries.get(k))
                .copied()
                .unwrap_or(0);
            *t = COLORREF::from_rgb(e as u8, (e >> 8) as u8, (e >> 16) as u8);
        }
        return;
    }
    for (t, c) in out.iter_mut().zip(pat.fmt.palette.iter()) {
        *t = *c;
    }
}

/// Whether the pattern's pixels are already `bmp`'s, so they are used as they are. Wine:
/// matching_pattern_format (a monochrome DDB pattern into a monochrome DDB: neither has a table).
fn matching_format(bmp: &Bitmap, pat: &Pattern, table: &[COLORREF; 256]) -> bool {
    let p = &pat.fmt;
    if p.bit_count != bmp.bit_count {
        return false;
    }
    match p.bit_count {
        1 | 4 | 8 => {
            // A monochrome DDB has no table: only another monochrome DDB's pattern matches it.
            if is_mono_ddb(bmp) {
                return pat.mono_ddb;
            }
            let dest = color_table(bmp);
            let size = 1usize.checked_shl(u32::from(p.bit_count)).unwrap_or(0);
            dest.len() == size
                && table
                    .iter()
                    .zip(dest)
                    .all(|(a, b)| a.to_rgb() == b.to_rgb())
        }
        16 | 32 => p.masks == bmp.masks && p.bitfields == bmp.bitfields && p.bgrx == bmp.bgrx,
        _ => true,
    }
}

/// Fills `rects` (device rectangles, already clipped to the clip region) of `bmp`, `hdc`'s
/// bitmap, with pattern `pat` under `rop2`, the pattern's (0, 0) at brush origin `org`. Wine:
/// dibdrv/objects.c pattern_brush (select_pattern_brush, create_pattern_brush_bits: the AND and
/// XOR masks of each pattern pixel) and primitives.c pattern_rects_* (calc_brush_offset: the
/// pattern pixel under (x, y) is ((x - org.x) mod width, (y - org.y) mod height)).
/// No allocation: the per-colour conversions are memoised on the stack.
#[allow(clippy::too_many_arguments)]
pub(crate) fn pattern_fill(
    memory: &mut runtime::Memory,
    hdc: HDC,
    bmp: &Bitmap,
    pat: &Pattern,
    rects: &[(i32, i32, i32, i32)],
    rop2: u32,
    org: POINT,
    (text, bk): (u32, u32),
) {
    let bpp = u32::from(bmp.bit_count);
    if bmp.pixels == 0 || !matches!(bpp, 1 | 4 | 8 | 16 | 24 | 32) {
        crate::faked::faked!(
            "gdi32",
            "pattern fill into a bitmap without pixels or of an unknown depth: nothing drawn"
        );
        return;
    }
    if bpp <= 8 && color_table(bmp).is_empty() {
        crate::faked::faked!(
            "gdi32",
            "pattern fill into a bitmap of 8 bits or fewer without a colour table: nothing drawn"
        );
        return;
    }
    let pbpp = u32::from(pat.fmt.bit_count);
    let (pw, ph) = (i64::from(pat.fmt.width), i64::from(pat.fmt.height));
    let pstride = pat.fmt.stride() as usize;
    if pw <= 0 || ph <= 0 || pstride == 0 || !matches!(pbpp, 1 | 4 | 8 | 16 | 24 | 32) {
        return;
    }
    let mut table = [COLORREF::default(); 256];
    if pbpp <= 8 {
        resolve_table(hdc, bmp, pat, text, bk, &mut table);
    }
    // Wine: a monochrome destination dithers, except a monochrome DDB pattern.
    let dither = bpp == 1 && !pat.mono_ddb;
    let direct = !dither && matching_format(bmp, pat, &table);
    let mut memo = [0u32; 256];
    let mut known = [false; 256];
    let dest_table = color_table(bmp);
    let mut convert = |v: u32, px: usize, py: usize| -> u32 {
        if direct {
            return v;
        }
        let small = pbpp <= 8;
        let slot = v as usize;
        if small && !dither {
            if let (Some(true), Some(m)) = (known.get(slot).copied(), memo.get(slot)) {
                return *m;
            }
        }
        let rgb = if small {
            table.get(slot).copied().unwrap_or_default()
        } else {
            super::fill::pixel_to_colorref(&pat.fmt, v)
        };
        let [r, g, b] = rgb.to_rgb();
        let d = if dither {
            // Wine: primitives.c rgb_to_pixel_mono: luminance plus the Bayer threshold.
            let luma = (u32::from(r).wrapping_mul(30))
                .wrapping_add(u32::from(g).wrapping_mul(59))
                .wrapping_add(u32::from(b).wrapping_mul(11))
                .checked_div(100)
                .unwrap_or(0);
            let t = BAYER
                .get(py & 15)
                .and_then(|row| row.get(px & 15))
                .copied()
                .unwrap_or(0);
            let c = if luma.saturating_add(u32::from(t)) > 255 {
                255
            } else {
                0
            };
            nearest_index(dest_table, [c, c, c])
        } else {
            colorref_to_pixel(bmp, [r, g, b]).unwrap_or(0)
        };
        if small && !dither {
            if let (Some(k), Some(m)) = (known.get_mut(slot), memo.get_mut(slot)) {
                *k = true;
                *m = d;
            }
        }
        d
    };
    let host32 = bpp == 32 && !bmp.bgrx && !bmp.bitfields;
    let (bw, bh) = (i64::from(bmp.width), i64::from(bmp.height));
    let stride = bmp.stride() as usize;
    let Some(pixels) = crate::guest::bytes_mut(memory, bmp.pixels, bmp.pixels_len()) else {
        return;
    };
    for &(x0, y0, x1, y1) in rects {
        let (x0, x1, y0, y1) = (i64::from(x0), i64::from(x1), i64::from(y0), i64::from(y1));
        let (left, right) = (x0.min(x1).max(0).min(bw), x0.max(x1).max(0).min(bw));
        let (top, bottom) = (y0.min(y1).max(0).min(bh), y0.max(y1).max(0).min(bh));
        if left >= right || top >= bottom {
            continue;
        }
        let px0 = left
            .wrapping_sub(i64::from(org.x))
            .checked_rem_euclid(pw)
            .unwrap_or(0);
        for y in top..bottom {
            let py = y
                .wrapping_sub(i64::from(org.y))
                .checked_rem_euclid(ph)
                .unwrap_or(0) as usize;
            let pat_at = py.saturating_mul(pstride);
            let Some(prow) = pat.rows.get(pat_at..pat_at.saturating_add(pstride)) else {
                continue;
            };
            let row = if bmp.is_bottom_up {
                bh.saturating_sub(y).saturating_sub(1)
            } else {
                y
            };
            let at = usize::try_from(row).unwrap_or(0).saturating_mul(stride);
            let Some(line) = pixels.get_mut(at..at.saturating_add(stride)) else {
                continue;
            };
            let mut px = px0 as usize;
            for x in left..right {
                let x = usize::try_from(x).unwrap_or(0);
                let d = convert(get_px(prow, px, pbpp), px, py);
                let (and, xor) = rop2_masks(rop2, d);
                let v = (get_px(line, x, bpp) & and) ^ xor;
                set_px(line, x, bpp, if host32 { v | 0xff00_0000 } else { v });
                px = px.saturating_add(1);
                if px as i64 >= pw {
                    px = 0;
                }
            }
        }
    }
}

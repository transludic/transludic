// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// query follows Wine's dlls/win32u/dib.c; the rest is this project's.
// See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/win32u/dib.c:
//   Copyright 1993,1994  Alexandre Julliard
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
//! GetDIBits: a bitmap's pixels, or its description, in the DIB format the caller describes.

#![allow(non_snake_case)]

use std::sync::Arc;

use runtime::Context;

use super::{Bitmap, COLORREF, HBITMAP, HDC, Object};

const BI_RGB: u32 = 0;
const BI_RLE8: u32 = 1;
const BI_RLE4: u32 = 2;
const BI_BITFIELDS: u32 = 3;
const BI_JPEG: u32 = 4;
const BI_PNG: u32 = 5;
const DIB_PAL_COLORS: u32 = 1;
const ERROR_INVALID_PARAMETER: u32 = 87;

/// The bytes of one row of a DIB `width` pixels wide at `bpp` bits, padded to 4 bytes.
fn dib_stride(width: u32, bpp: u32) -> u32 {
    let bits = u64::from(width).saturating_mul(u64::from(bpp));
    // Whole 32-bit words: (bits + 31) / 32 * 4.
    u32::try_from((bits.saturating_add(31) >> 5).saturating_mul(4)).unwrap_or(u32::MAX)
}

/// The fields of the caller's BITMAPINFOHEADER that GetDIBits reads.
struct Header {
    width: i32,
    height: i32,
    planes: u16,
    bit_count: u16,
    compression: u32,
}

fn read_header(ctx: &Context, info: u32) -> Option<(u32, Header)> {
    let head = crate::guest::bytes(&ctx.memory, info, 4)?;
    let size = u32::from_le_bytes(<[u8; 4]>::try_from(head).ok()?);
    if size == 12 {
        // Wine: dlls/win32u/dib.c bitmapinfoheader_from_user_bitmapinfo (BITMAPCOREHEADER).
        let b = crate::guest::bytes(&ctx.memory, info, 12)?;
        let u16_at = |i: usize| {
            b.get(i..i.saturating_add(2))
                .and_then(|s| <[u8; 2]>::try_from(s).ok())
                .map(u16::from_le_bytes)
        };
        return Some((
            12,
            Header {
                width: i32::from(u16_at(4)?),
                height: i32::from(u16_at(6)?),
                planes: u16_at(8)?,
                bit_count: u16_at(10)?,
                compression: BI_RGB,
            },
        ));
    }
    let b = crate::guest::bytes(&ctx.memory, info, 20)?;
    let u32_at = |i: usize| {
        b.get(i..i.saturating_add(4))
            .and_then(|s| <[u8; 4]>::try_from(s).ok())
            .map(u32::from_le_bytes)
    };
    let u16_at = |i: usize| {
        b.get(i..i.saturating_add(2))
            .and_then(|s| <[u8; 2]>::try_from(s).ok())
            .map(u16::from_le_bytes)
    };
    Some((
        size,
        Header {
            width: u32_at(4)? as i32,
            height: u32_at(8)? as i32,
            planes: u16_at(12)?,
            bit_count: u16_at(14)?,
            compression: u32_at(16)?,
        },
    ))
}

fn put(ctx: &mut Context, addr: u32, v: u32) -> bool {
    crate::guest::write_bytes(&mut ctx.memory, addr, &v.to_le_bytes())
}

/// The caller's header filled in from the bitmap (the "query" form: no bits and a zero
/// bit count): for BITMAPCOREHEADER, its width, height, 1 plane and depth; for
/// BITMAPINFOHEADER+, its size, one plane, its depth, BI_BITFIELDS for 16 and 32 bits (else
/// BI_RGB), the image size, no resolution and no colours used; the bitmap's height returned.
// Wine: dlls/win32u/dib.c fill_query_info
// provenance: wine-port dlls/win32u/dib.c fill_query_info (LGPL-2.1-or-later)
fn query(ctx: &mut Context, info: u32, size: u32, bmp: &Bitmap) -> i32 {
    let bpp = u32::from(bmp.bit_count);
    if size == 12 {
        let mut h = Vec::with_capacity(8);
        for v in [bmp.width as u16, bmp.height as u16, 1u16, bpp as u16] {
            h.extend_from_slice(&v.to_le_bytes());
        }
        if !crate::guest::write_bytes(&mut ctx.memory, info.saturating_add(4), &h) {
            return 0;
        }
        return i32::try_from(bmp.height).unwrap_or(i32::MAX);
    }
    let compression = if matches!(bpp, 16 | 32) {
        BI_BITFIELDS
    } else {
        BI_RGB
    };
    let mut h = Vec::with_capacity(36);
    for v in [bmp.width, bmp.height] {
        h.extend_from_slice(&v.to_le_bytes());
    }
    h.extend_from_slice(&1u16.to_le_bytes());
    h.extend_from_slice(&(bpp as u16).to_le_bytes());
    let image_size = dib_stride(bmp.width, bpp).saturating_mul(bmp.height);
    for v in [compression, image_size, 0, 0, 0, 0] {
        h.extend_from_slice(&v.to_le_bytes());
    }
    if !crate::guest::write_bytes(&mut ctx.memory, info.saturating_add(4), &h) {
        return 0;
    }
    i32::try_from(bmp.height).unwrap_or(i32::MAX)
}

/// 8-8-8 red, green and blue masks: 32-bit BI_RGB's layout.
const MASKS_888: [u32; 3] = [0x00ff_0000, 0x0000_ff00, 0x0000_00ff];

/// An 8-bit colour channel into the bits of `mask` (its top bits, for a narrower field).
fn put_field(c: u8, mask: u32) -> u32 {
    if mask == 0 {
        return 0;
    }
    let shift = mask.trailing_zeros();
    let len = mask.wrapping_shr(shift).trailing_ones();
    let v = if len <= 8 {
        u32::from(c).wrapping_shr(8u32.saturating_sub(len))
    } else {
        u32::from(c).wrapping_shl(len.saturating_sub(8))
    };
    v.wrapping_shl(shift) & mask
}

/// One pixel (RGBA from read_pixels, or a 32-bit source's own four bytes, `raw`, which go out
/// unchanged: the output has the source's layout) in the output format: 24 bits B, G, R; 16
/// or 32 bits by `masks`.
fn convert(rgba: &[u8], raw: Option<&[u8]>, bpp: u32, masks: [u32; 3], out: &mut Vec<u8>) {
    let [r, g, b] = [0, 1, 2].map(|i| rgba.get(i).copied().unwrap_or(0));
    match (bpp, raw) {
        (32, Some(raw)) => out.extend(raw.iter().take(4)),
        (24, _) => out.extend_from_slice(&[b, g, r]),
        _ => {
            let [mr, mg, mb] = masks;
            let p = put_field(r, mr) | put_field(g, mg) | put_field(b, mb);
            let bytes = p.to_le_bytes();
            out.extend_from_slice(bytes.get(..(bpp >> 3) as usize).unwrap_or_default());
        }
    }
}

/// The stored bytes of image row `y` (from the top) of `bmp`, None when they aren't all in
/// guest memory.
fn stored_row<'m>(mem: &'m runtime::Memory, bmp: &Bitmap, y: u32) -> Option<&'m [u8]> {
    let stored = if bmp.is_bottom_up {
        bmp.height.saturating_sub(y).saturating_sub(1)
    } else {
        y
    };
    let stride = bmp.stride();
    let at = bmp.pixels.checked_add(stored.checked_mul(stride)?)?;
    crate::guest::bytes(mem, at, stride as usize)
}

/// The first `cols` pixels of one stored row of a 16/24/32-bit `bmp` as RGBA, a 32-bit
/// BI_BITFIELDS source in another layout than B, G, R, X decoded through its masks
/// (read_pixels takes every 32-bit source as B, G, R, X).
// Wine: dlls/win32u/dibdrv/primitives.c pixel_to_colorref_masks / get_field
fn source_rgba(row: &[u8], bmp: &Bitmap, cols: u32) -> Vec<u8> {
    let mut rgba = vec![0u8; (cols as usize).saturating_mul(4)];
    bmp.read_pixels(row, 0, 0, cols, &mut rgba);
    if bmp.bit_count == 32 && bmp.bitfields && bmp.masks != MASKS_888 {
        for (px, s) in rgba.chunks_exact_mut(4).zip(row.chunks_exact(4)) {
            let v = <[u8; 4]>::try_from(s).map_or(0, u32::from_le_bytes);
            let [mr, mg, mb] = bmp.masks;
            let rgb = [mr, mg, mb].map(|m| crate::bitmap_format::field(v, m));
            for (d, c) in px.iter_mut().zip(rgb) {
                *d = c;
            }
        }
    }
    rgba
}

/// One stored row of `bmp` (`row`), its first `cols` pixels converted; `raw32`: copied as they
/// are (a 32-bit source into the same 32-bit layout).
fn convert_row(
    row: &[u8],
    bmp: &Bitmap,
    cols: u32,
    bpp: u32,
    masks: [u32; 3],
    raw32: bool,
) -> Vec<u8> {
    let rgba = source_rgba(row, bmp, cols);
    let mut out = Vec::new();
    for (x, px) in rgba.chunks_exact(4).enumerate() {
        let raw = raw32
            .then(|| row.get(x.saturating_mul(4)..))
            .flatten()
            .and_then(|s| s.get(..4));
        convert(px, raw, bpp, masks, &mut out);
    }
    out
}

/// How GetDIBits writes a 1/4/8-bit DIB: the colour table it fills in, and each source
/// pixel's index in that table.
// provenance: wine-informed dlls/win32u/dib.c NtGdiGetDIBitsInternal (colour table choice),
// dlls/win32u/dibdrv/primitives.c convert_to_1/4/8 (index mapping)
struct PaletteOut {
    /// The destination's colour table (red, green, blue).
    table: Vec<[u8; 3]>,
    /// A 1/4/8-bit source's index i: its colour's nearest entry of `table` (Wine: convert_to_*
    /// dst_colors); an index past the source's table maps as black.
    map: Vec<u32>,
    /// `table`'s entry nearest black.
    black: u32,
    /// The source's indices copied as they are (Wine: color_tables_match).
    copy: bool,
    /// 8 bits from a deeper source: each 5-5-5 key's index, u16::MAX until looked up (Wine:
    /// rgb_lookup_colortable's 32K map). Empty until first used.
    cache: Vec<u16>,
}

/// The colour table GetDIBits gives a `bpp`-bit (1, 4 or 8) DIB of `bmp`, and how it maps the
/// pixels. Wine: dlls/win32u/dib.c NtGdiGetDIBitsInternal:
/// - a 1/4/8-bit source without a colour table (a device bitmap) has the default one of its
///   depth (fill_default_color_table);
/// - the same depth with DIB_RGB_COLORS: the source's table (copy_color_info);
/// - otherwise DIB_RGB_COLORS: the default table of `bpp` bits; DIB_PAL_COLORS: the first
///   2^bpp entries of the DC's palette, black past its end (fill_color_table_from_palette);
///   None (GetDIBits answers 0) when that palette is gone or has no entries
///   (get_palette_entries gives 0).
///
/// The indices are copied when the depths match, the depth isn't 1 and the first 2^bpp
/// entries of both tables are the same (dibdrv/primitives.c convert_to_4/8:
/// color_tables_match; convert_to_1 always maps each pixel's colour through the table).
fn palette_out(hdc: HDC, bmp: &Bitmap, bpp: u32, usage: u32) -> Option<PaletteOut> {
    let rgb = |c: &COLORREF| c.to_rgb();
    let src_table: Vec<[u8; 3]> = if bmp.bit_count > 8 {
        Vec::new()
    } else if bmp.palette.is_empty() {
        super::default_color_table(bmp.bit_count)
            .iter()
            .map(rgb)
            .collect()
    } else {
        bmp.palette.iter().map(rgb).collect()
    };
    let same_depth = u32::from(bmp.bit_count) == bpp;
    let size = 1usize.checked_shl(bpp).unwrap_or(0);
    let table: Vec<[u8; 3]> = if same_depth && usage != DIB_PAL_COLORS {
        src_table.clone()
    } else if usage == DIB_PAL_COLORS {
        let hpal = super::dc_selected_palette(hdc).unwrap_or_else(super::default_palette);
        let entries: Vec<u32> = match super::lock().objects.get(hpal) {
            Some(Object::Palette(e)) if !e.is_empty() => e.to_vec(),
            _ => return None,
        };
        (0..size)
            .map(|i| {
                let [r, g, b, _] = entries.get(i).copied().unwrap_or(0).to_le_bytes();
                [r, g, b]
            })
            .collect()
    } else {
        // (bpp is 1, 4 or 8: u8.)
        super::default_color_table(u8::try_from(bpp).unwrap_or(8))
            .iter()
            .map(rgb)
            .collect()
    };
    let padded = |t: &[[u8; 3]]| -> Vec<[u8; 3]> {
        (0..size)
            .map(|i| t.get(i).copied().unwrap_or_default())
            .collect()
    };
    let copy = same_depth && bpp != 1 && padded(&table) == padded(&src_table);
    let map = src_table.iter().map(|&c| nearest(&table, c)).collect();
    let black = nearest(&table, [0; 3]);
    Some(PaletteOut {
        table,
        map,
        black,
        copy,
        cache: Vec::new(),
    })
}

/// The index of the colour of `table` nearest `[r, g, b]` (the sum of the squared channel
/// differences; the first exact or nearest one). Wine: dlls/win32u/dibdrv/primitives.c
/// rgb_to_pixel_colortable.
fn nearest(table: &[[u8; 3]], c: [u8; 3]) -> u32 {
    let mut best = (0u32, u32::MAX);
    for (i, t) in table.iter().enumerate() {
        let d: u32 = c
            .iter()
            .zip(t)
            .map(|(&a, &b)| u32::from(a.abs_diff(b)).pow(2))
            .sum();
        if d < best.1 {
            best = (u32::try_from(i).unwrap_or(u32::MAX), d);
            if d == 0 {
                break;
            }
        }
    }
    best.0
}

/// Pixel `x`'s index in a stored row of a 1/4/8-bit bitmap (the high bits first).
fn index_at(row: &[u8], bit_count: u8, x: u32) -> usize {
    let x = x as usize;
    match bit_count {
        1 => row.get(x >> 3).map_or(0, |&b| {
            usize::from(
                b.checked_shr(7u32.saturating_sub((x & 7) as u32))
                    .unwrap_or(0)
                    & 1,
            )
        }),
        4 => row.get(x >> 1).map_or(0, |b| {
            usize::from(if x & 1 == 0 { b >> 4 } else { b & 0xf })
        }),
        _ => row.get(x).map_or(0, |&b| usize::from(b)),
    }
}

impl PaletteOut {
    /// One stored row of `bmp`, its first `cols` pixels as `bpp`-bit indices into `table`,
    /// packed high bits first. A 1/4/8-bit source copies its bytes (`copy`: whole bytes, so
    /// an odd 4-bit width keeps its last low nibble, as Wine's memcpy of (cols + 1) / 2) or
    /// maps each index through `map`; a deeper source maps each pixel's colour, at 8 bits
    /// through its top 5 bits of each channel with 4 added (Windows' lookup; Wine:
    /// primitives.c rgb_lookup_colortable, cached the same way).
    fn convert_row(&mut self, row: &[u8], bmp: &Bitmap, cols: u32, bpp: u32) -> Vec<u8> {
        let len = (cols as usize).saturating_mul(bpp as usize).div_ceil(8);
        if self.copy && bmp.bit_count <= 8 {
            let mut out = row.get(..len).unwrap_or(row).to_vec();
            out.resize(len, 0);
            return out;
        }
        let indices: Vec<u32> = if bmp.bit_count <= 8 {
            (0..cols)
                .map(|x| {
                    let i = index_at(row, bmp.bit_count, x);
                    self.map.get(i).copied().unwrap_or(self.black)
                })
                .collect()
        } else {
            let rgba = source_rgba(row, bmp, cols);
            rgba.chunks_exact(4)
                .map(|p| {
                    let c = match p {
                        &[r, g, b, _] => [r, g, b],
                        _ => [0; 3],
                    };
                    if bpp == 8 {
                        self.lookup8(c)
                    } else {
                        nearest(&self.table, c)
                    }
                })
                .collect()
        };
        let mut out = vec![0u8; (cols as usize).saturating_mul(bpp as usize).div_ceil(8)];
        for (x, &i) in indices.iter().enumerate() {
            let bit = x.saturating_mul(bpp as usize);
            if let Some(b) = out.get_mut(bit >> 3) {
                // (i < 2^bpp: an index into a table of at most 2^bpp entries.)
                let shift = 8usize.saturating_sub(bit & 7).saturating_sub(bpp as usize);
                let v = u8::try_from(i).unwrap_or(0);
                *b |= v.checked_shl(shift as u32).unwrap_or(0);
            }
        }
        out
    }

    /// The 8-bit index of colour `c`: its 5-5-5 key's entry nearest (key | 4), computed once
    /// per key. Wine: primitives.c rgb_lookup_colortable.
    fn lookup8(&mut self, c: [u8; 3]) -> u32 {
        let [r, g, b] = c.map(|v| usize::from(v >> 3));
        let key = r | (g << 5) | (b << 10);
        if self.cache.is_empty() {
            self.cache = vec![u16::MAX; 1 << 15];
        }
        if let Some(&hit) = self.cache.get(key)
            && hit != u16::MAX
        {
            return u32::from(hit);
        }
        let i = nearest(&self.table, c.map(|v| (v & 0xf8) | 4));
        if let Some(slot) = self.cache.get_mut(key) {
            *slot = u16::try_from(i).unwrap_or(0);
        }
        i
    }
}

/// GetDIBits.
/// - The header: a BITMAPCOREHEADER (12 bytes) or BITMAPINFOHEADER (40+ bytes); DIB_RGB_COLORS
///   or DIB_PAL_COLORS; JPEG or PNG with bits: 0. An unknown DC: 0 with ERROR_INVALID_PARAMETER;
///   a handle that isn't a bitmap: 0.
/// - No lines, or the first one past the header's height, asks for no bits.
/// - No bits and a zero bit count: the header filled in from the bitmap (query).
/// - Otherwise the header must describe a DIB Windows has (width > 0, height != 0, the
///   compression and depth pairs it allows, planes with lines), else 0.
/// - Converted here: 16, 24 and 32 bits (BI_RGB: 5-5-5 and 8-8-8; BI_BITFIELDS: the bitmap's
///   own masks when depths match and DIB_RGB_COLORS, else default 5-5-5 / 8-8-8 masks) and 1, 4
///   and 8 bits (palette_out: the colour table and each pixel's index; with DIB_PAL_COLORS and
///   no palette entries, 0).
/// - With bits: scanlines start..start+lines of the header's image (bottom-up for a positive
///   height, so scanline 0 is its last row; top-down for a negative one, the scanlines then
///   being the last rows asked for), clipped to that image, each the bitmap's row at the same
///   distance from the top, columns up to the narrower width. Rows of the image past the
///   bitmap are zeroed; the number of rows copied is returned. Without bits, 1.
/// - Then the header's colour info: for a BI_BITFIELDS header, the masks at bmiColors; for 1,
///   4 and 8 bits the colour table (RGBTRIPLEs for BITMAPCOREHEADER, RGBQUADs for
///   BITMAPINFOHEADER+, or with DIB_PAL_COLORS the WORDs 0, 1, ...); for BITMAPINFOHEADER+,
///   biClrUsed 0 and biSizeImage the header's image size.
// provenance: wine-informed dlls/win32u/dib.c NtGdiGetDIBitsInternal
// Wine: dlls/gdi32/dib.c GetDIBits -> dlls/win32u/dib.c NtGdiGetDIBitsInternal, fill_query_info,
// copy_color_info; the row window as dlls/gdi32/tests/bitmap.c test_GetDIBits_scanlines observes
#[win32_derive::dllexport(nolock)]
pub fn GetDIBits(
    ctx: &mut Context,
    hdc: HDC,
    hbm: HBITMAP,
    start: u32,
    cLines: u32,
    lpvBits: u32,
    lpbmi: u32,
    usage: u32,
) -> i32 {
    let Some((size, h)) = read_header(ctx, lpbmi) else {
        return 0;
    };
    let core = size == 12;
    if (!core && size < 40) || usage > DIB_PAL_COLORS {
        return 0;
    }
    if lpvBits != 0 && matches!(h.compression, BI_JPEG | BI_PNG) {
        return 0;
    }
    let (bmp, pin): (Arc<Bitmap>, super::PixelPin) = {
        let mut state = super::lock();
        if state.dcs.get(hdc).is_none() {
            drop(state);
            crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
            return 0;
        }
        let bmp = match state.objects.get(hbm) {
            Some(Object::Bitmap(b)) => b.clone(),
            _ => return 0,
        };
        let pin = state.pin_pixels(&[bmp.pixels]);
        (bmp, pin)
    };
    let image_h = h.height.unsigned_abs();
    let bits = if cLines == 0 || start >= image_h {
        0
    } else {
        lpvBits
    };
    let bpp = u32::from(h.bit_count);
    if bits == 0 && bpp == 0 {
        return query(ctx, lpbmi, size, &bmp);
    }
    if h.width <= 0 || h.height == 0 {
        return 0;
    }
    let valid = match h.compression {
        BI_RLE4 => bpp == 4 && h.height > 0 && bits == 0,
        BI_RLE8 => bpp == 8 && h.height > 0 && bits == 0,
        BI_BITFIELDS | BI_RGB => {
            (h.compression == BI_RGB || matches!(bpp, 16 | 32))
                && !(cLines != 0 && h.planes == 0)
                && matches!(bpp, 1 | 4 | 8 | 16 | 24 | 32)
        }
        _ => false,
    };
    if !valid {
        return 0;
    }
    // A 1/4/8-bit DIB: its colour table, and how each source pixel finds its index in it.
    let mut pal = None;
    if bpp <= 8 {
        // Wine: fill_color_table_from_palette failing ends NtGdiGetDIBitsInternal with 0.
        let Some(p) = palette_out(hdc, &bmp, bpp, usage) else {
            return 0;
        };
        pal = Some(p);
    }
    // Wine: dlls/win32u/dib.c NtGdiGetDIBitsInternal: BI_BITFIELDS never reads caller's
    // bmiColors; when depths match (and DIB_RGB_COLORS) it takes the bitmap's masks, otherwise
    // the default masks for the requested depth (5-5-5 for 16bpp, 8-8-8 for 32bpp).
    let bitfields = h.compression == BI_BITFIELDS;
    let same_depth = usage != DIB_PAL_COLORS && u32::from(bmp.bit_count) == bpp;
    // The source's own layout: a 32-bit DIB section made with BI_BITFIELDS keeps its masks; any
    // other 32-bit bitmap is 8-8-8.
    let src_masks = if bmp.bit_count == 32 && !bmp.bitfields {
        MASKS_888
    } else {
        bmp.masks
    };
    let masks = if bitfields && same_depth {
        src_masks
    } else if bpp == 16 {
        crate::bitmap_format::MASKS_555
    } else {
        MASKS_888
    };
    let width = h.width.unsigned_abs();
    let stride = dib_stride(width, bpp);
    let ret = if bits == 0 {
        1
    } else {
        // The scanlines asked for that the image has, and the image row of the first.
        let n = cLines.min(image_h.saturating_sub(start));
        let bottom_up = h.height > 0;
        let first_top = image_h.saturating_sub(start).saturating_sub(n);
        let cols = width.min(bmp.width);
        // A 32-bit DIB into its own 32-bit layout: its pixels copied whole, the fourth byte too
        // (Wine's convert_to_8888 copies a source of the same format).
        let raw32 = bpp == 32
            && bmp.bit_count == 32
            && bmp.bgrx
            && bmp.palette.is_empty()
            && masks == src_masks;
        // Output row j's image row (from the top): bottom-up, scanline start + j (image row
        // image_h - 1 - start - j); top-down, image row first_top + j.
        let image_row = |j: u32| {
            if bottom_up {
                image_h
                    .saturating_sub(1)
                    .saturating_sub(start)
                    .saturating_sub(j)
            } else {
                first_top.saturating_add(j)
            }
        };
        // Everything is checked before anything is written: the whole destination, and every
        // source row the copy needs.
        let total = n.checked_mul(stride).and_then(|t| usize::try_from(t).ok());
        if total
            .and_then(|t| crate::guest::user_bytes_mut(&mut ctx.memory, bits, t))
            .is_none()
        {
            crate::guest::bad_pointer("GetDIBits", bits);
            return 0;
        }
        if (0..n)
            .map(image_row)
            .any(|y| y < bmp.height && stored_row(&ctx.memory, &bmp, y).is_none())
        {
            crate::faked::faked!(
                kind: "refused",
                "gdi32",
                "GetDIBits: the bitmap's bits aren't in guest memory: 0"
            );
            return 0;
        }
        let mut copied = 0u32;
        for j in 0..n {
            let y = image_row(j);
            // The converted pixels (none for a row past the bitmap), the rest of the row
            // zeroed up to the stride (Wine's convert_to_* pad every row).
            let row = match (y < bmp.height)
                .then(|| stored_row(&ctx.memory, &bmp, y))
                .flatten()
            {
                Some(src) => {
                    copied = copied.saturating_add(1);
                    match &mut pal {
                        Some(pal) => pal.convert_row(src, &bmp, cols, bpp),
                        None => convert_row(src, &bmp, cols, bpp, masks, raw32),
                    }
                }
                None => Vec::new(),
            };
            let at = bits.saturating_add(j.saturating_mul(stride));
            let len = u32::try_from(row.len()).unwrap_or(u32::MAX).min(stride);
            // (Checked above: these succeed.)
            crate::guest::write_bytes(
                &mut ctx.memory,
                at,
                row.get(..len as usize).unwrap_or_default(),
            );
            crate::guest::fill(
                &mut ctx.memory,
                at.saturating_add(len),
                stride.saturating_sub(len) as usize,
                0,
            );
        }
        i32::try_from(copied).unwrap_or(i32::MAX)
    };
    // The colour info: the source's masks when the depths match (its 16- or 32-bit layout).
    // The caller's masks, for a BI_BITFIELDS header only (Wine: copy_color_info copies them
    // when the working header is BI_BITFIELDS; a BI_RGB header may have no room after it).
    // A 1/4/8-bit DIB's colour table goes after the header, whatever its size: RGBQUADs, or
    // with DIB_PAL_COLORS the indices 0, 1, ... as WORDs (Wine: NtGdiGetDIBitsInternal, then
    // copy_color_info).
    if let Some(pal) = &pal {
        let bytes: Vec<u8> = if usage == DIB_PAL_COLORS {
            (0..pal.table.len())
                .flat_map(|i| u16::try_from(i).unwrap_or(u16::MAX).to_le_bytes())
                .collect()
        } else if core {
            pal.table.iter().flat_map(|&[r, g, b]| [b, g, r]).collect()
        } else {
            pal.table
                .iter()
                .flat_map(|&[r, g, b]| [b, g, r, 0])
                .collect()
        };
        crate::guest::write_bytes(&mut ctx.memory, lpbmi.saturating_add(size), &bytes);
    }
    if bitfields {
        let bytes: Vec<u8> = masks.iter().flat_map(|m| m.to_le_bytes()).collect();
        // Always at bmiColors (after a BITMAPINFOHEADER), whatever the header's size.
        crate::guest::write_bytes(&mut ctx.memory, lpbmi.saturating_add(40), &bytes);
    }
    if !core {
        put(ctx, lpbmi.saturating_add(32), 0);
        put(
            ctx,
            lpbmi.saturating_add(20),
            stride.saturating_mul(image_h),
        );
    }
    pin.release(ctx);
    ret
}

#[cfg(test)]
#[path = "dibits_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "tests_dibits_palette_out.rs"]
mod tests_palette_out;

#[cfg(test)]
#[path = "tests_dibits_core_bitfields.rs"]
mod tests_core_bitfields;

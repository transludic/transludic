//! glDrawPixels' unpacking: the program's pixel rectangle, in any colour format and type GL 1.2
//! defines, converted to RGBA8 for the renderer. The inverse of pack.rs.
//!
//! GL 1.2.1 spec 3.6.4 (Rasterization of Pixel Rectangles): the unpack state (table 3.1: row
//! length, skipped rows and pixels, alignment, byte swapping) locates each group; packed types
//! (tables 3.8-3.11) hold a whole group in one element, the first component in the most
//! significant bits, or in the least for the _REV types; each component becomes a float
//! (table 3.6: unsigned c / (2^n - 1); signed as Mesa converts it, main/format_utils.h
//! _mesa_snorm_to_float: c / (2^(n-1) - 1), the most negative value -1); a missing R, G or B
//! is 0 and a missing A is 1; luminance L is R = G = B = L (3.6.4 "Conversion to RGB").
//! Colours are clamped to [0, 1] for the fixed-point colour buffer (3.6.4, final conversion).
//! Errors as Mesa: main/drawpix.c _mesa_DrawPixels and main/glformats.c
//! _mesa_error_check_format_and_type.

use super::pack::e;

pub const GL_RG: u32 = 0x8227;
pub const COLOR_INDEX: u32 = 0x1900;
pub const STENCIL_INDEX: u32 = 0x1901;
pub const DEPTH_COMPONENT: u32 = 0x1902;
pub const BITMAP: u32 = 0x1a00;
pub const HALF_FLOAT: u32 = 0x140b;
pub const UNSIGNED_BYTE_3_3_2: u32 = 0x8032;
pub const UNSIGNED_SHORT_4_4_4_4: u32 = 0x8033;
pub const UNSIGNED_SHORT_5_5_5_1: u32 = 0x8034;
pub const UNSIGNED_INT_8_8_8_8: u32 = 0x8035;
pub const UNSIGNED_INT_10_10_10_2: u32 = 0x8036;
pub const UNSIGNED_BYTE_2_3_3_REV: u32 = 0x8362;
pub const UNSIGNED_SHORT_5_6_5: u32 = 0x8363;
pub const UNSIGNED_SHORT_5_6_5_REV: u32 = 0x8364;
pub const UNSIGNED_SHORT_4_4_4_4_REV: u32 = 0x8365;
pub const UNSIGNED_SHORT_1_5_5_5_REV: u32 = 0x8366;
pub const UNSIGNED_INT_8_8_8_8_REV: u32 = 0x8367;
pub const UNSIGNED_INT_2_10_10_10_REV: u32 = 0x8368;

/// glPixelStorei's unpack state (GL 1.2.1 table 3.1) other than the alignment.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Store {
    pub swap_bytes: bool,
    pub row_length: u32,
    pub skip_rows: u32,
    pub skip_pixels: u32,
}

/// A packed type: its element's bytes, the component widths in component order, and whether
/// the first component is in the least significant bits (_REV).
fn packed(ty: u32) -> Option<(usize, &'static [u32], bool)> {
    Some(match ty {
        UNSIGNED_BYTE_3_3_2 => (1, &[3, 3, 2], false),
        UNSIGNED_BYTE_2_3_3_REV => (1, &[3, 3, 2], true),
        UNSIGNED_SHORT_5_6_5 => (2, &[5, 6, 5], false),
        UNSIGNED_SHORT_5_6_5_REV => (2, &[5, 6, 5], true),
        UNSIGNED_SHORT_4_4_4_4 => (2, &[4, 4, 4, 4], false),
        UNSIGNED_SHORT_4_4_4_4_REV => (2, &[4, 4, 4, 4], true),
        UNSIGNED_SHORT_5_5_5_1 => (2, &[5, 5, 5, 1], false),
        UNSIGNED_SHORT_1_5_5_5_REV => (2, &[5, 5, 5, 1], true),
        UNSIGNED_INT_8_8_8_8 => (4, &[8, 8, 8, 8], false),
        UNSIGNED_INT_8_8_8_8_REV => (4, &[8, 8, 8, 8], true),
        UNSIGNED_INT_10_10_10_2 => (4, &[10, 10, 10, 2], false),
        UNSIGNED_INT_2_10_10_10_REV => (4, &[10, 10, 10, 2], true),
        _ => return None,
    })
}

/// The bytes of one component of a plain (unpacked) type.
fn plain(ty: u32) -> Option<usize> {
    Some(match ty {
        e::BYTE | e::UNSIGNED_BYTE => 1,
        e::SHORT | e::UNSIGNED_SHORT | HALF_FLOAT => 2,
        e::INT | e::UNSIGNED_INT | e::FLOAT => 4,
        _ => return None,
    })
}

/// Where each component of `format` goes, as indices into [r, g, b, a, luminance].
fn components(format: u32) -> Option<&'static [usize]> {
    Some(match format {
        e::RED => &[0],
        e::GREEN => &[1],
        e::BLUE => &[2],
        e::ALPHA => &[3],
        GL_RG => &[0, 1],
        e::RGB => &[0, 1, 2],
        e::BGR => &[2, 1, 0],
        e::RGBA => &[0, 1, 2, 3],
        e::BGRA => &[2, 1, 0, 3],
        e::LUMINANCE => &[4],
        e::LUMINANCE_ALPHA => &[4, 3],
        _ => return None,
    })
}

/// glDrawPixels' format/type error, as Mesa's _mesa_error_check_format_and_type has it for a
/// desktop GL context without integer formats: Some(GL_INVALID_ENUM) for a name that isn't a
/// format or type, Some(GL_INVALID_OPERATION) for a packed type the format can't take.
pub fn check(format: u32, ty: u32) -> Option<u32> {
    const INVALID_ENUM: u32 = 0x0500;
    const INVALID_OPERATION: u32 = 0x0502;
    let format_ok = components(format).is_some()
        || matches!(format, COLOR_INDEX | STENCIL_INDEX | DEPTH_COMPONENT);
    if !format_ok || (plain(ty).is_none() && packed(ty).is_none() && ty != BITMAP) {
        return Some(INVALID_ENUM);
    }
    match ty {
        BITMAP if !matches!(format, COLOR_INDEX | STENCIL_INDEX) => Some(INVALID_ENUM),
        UNSIGNED_BYTE_3_3_2
        | UNSIGNED_BYTE_2_3_3_REV
        | UNSIGNED_SHORT_5_6_5
        | UNSIGNED_SHORT_5_6_5_REV
            if format != e::RGB =>
        {
            Some(INVALID_OPERATION)
        }
        _ if packed(ty).is_some_and(|(_, bits, _)| bits.len() == 4)
            && !matches!(format, e::RGBA | e::BGRA) =>
        {
            Some(INVALID_OPERATION)
        }
        // GL_HALF_FLOAT takes every colour format on desktop GL (the narrower list is GLES's
        // GL_HALF_FLOAT_OES).
        _ => None,
    }
}

/// Whether `unpack` converts this (valid) pair: colour formats; colour index, stencil and depth
/// are not drawn (a registered gap at the caller).
pub fn supported(format: u32, ty: u32) -> bool {
    components(format).is_some() && (plain(ty).is_some() || packed(ty).is_some())
}

/// Bytes per group (pixel) and per component element for a supported pair.
fn group(format: u32, ty: u32) -> Option<(usize, usize)> {
    match packed(ty) {
        Some((size, _, _)) => Some((size, size)),
        None => {
            let s = plain(ty)?;
            Some((components(format)?.len().checked_mul(s)?, s))
        }
    }
}

/// The span of guest memory a width x height rectangle reads, from its first byte: (offset of
/// the first group, bytes per row, total bytes). None past usize or for an unsupported pair.
pub fn layout(
    width: u32,
    height: u32,
    format: u32,
    ty: u32,
    align: u32,
    s: &Store,
) -> Option<(usize, usize, usize)> {
    let (gsize, esize) = group(format, ty)?;
    let row_len = if s.row_length > 0 {
        s.row_length
    } else {
        width
    } as usize;
    let a = align.max(1) as usize;
    let n = row_len.checked_mul(gsize)?;
    // GL 1.2.1 3.6.4: rows are padded to the alignment unless an element is at least that big.
    let row = if esize >= a {
        n
    } else {
        n.checked_next_multiple_of(a)?
    };
    let first = (s.skip_rows as usize)
        .checked_mul(row)?
        .checked_add((s.skip_pixels as usize).checked_mul(gsize)?)?;
    if width == 0 || height == 0 {
        return Some((first, row, 0));
    }
    let last_row = (height as usize).saturating_sub(1).checked_mul(row)?;
    let total = first
        .checked_add(last_row)?
        .checked_add((width as usize).checked_mul(gsize)?)?;
    Some((first, row, total))
}

/// An element of `size` bytes at `b`, little-endian (x86), byte-swapped if asked.
fn element(b: &[u8], size: usize, swap: bool) -> u32 {
    let mut v = [0u8; 4];
    for (d, s) in v.iter_mut().zip(b.iter().take(size)) {
        *d = *s;
    }
    let x = u32::from_le_bytes(v);
    match (swap, size) {
        (true, 2) => u32::from((x as u16).swap_bytes()),
        (true, 4) => x.swap_bytes(),
        _ => x,
    }
}

/// One plain component as a float (table 3.6; signed as Mesa _mesa_snorm_to_float).
fn component(x: u32, ty: u32) -> f32 {
    match ty {
        e::UNSIGNED_BYTE => x as u8 as f32 / 255.0,
        e::BYTE => (f32::from(x as u8 as i8) / 127.0).max(-1.0),
        e::UNSIGNED_SHORT => x as u16 as f32 / 65535.0,
        e::SHORT => (f32::from(x as u16 as i16) / 32767.0).max(-1.0),
        e::UNSIGNED_INT => (f64::from(x) / 4294967295.0) as f32,
        e::INT => (f64::from(x as i32) / 2147483647.0).max(-1.0) as f32,
        HALF_FLOAT => half(x as u16),
        _ => f32::from_bits(x), // FLOAT
    }
}

/// An IEEE half float (GL 2.1 spec 2.1.2) as f32.
fn half(h: u16) -> f32 {
    let sign = if h & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exp = i32::from((h >> 10) & 0x1f);
    let man = f32::from(h & 0x3ff);
    sign * match exp {
        0 => man * 2f32.powi(-24),
        31 if man == 0.0 => f32::INFINITY,
        31 => f32::NAN,
        _ => (1.0 + man / 1024.0) * 2f32.powi(exp.saturating_sub(15)),
    }
}

/// One group as [r, g, b, a], its `comps` of `esize` bytes each (packed: together): a missing
/// colour is 0, a missing alpha 1. Floats are as given, not clamped.
fn colour(group: &[u8], comps: &[usize], esize: usize, ty: u32, swap: bool) -> [f32; 4] {
    // [r, g, b, a, luminance]
    let mut v = [0.0, 0.0, 0.0, 1.0, 0.0];
    match packed(ty) {
        Some((size, bits, rev)) => {
            let x = element(group, size, swap);
            let total: u32 = bits.iter().sum();
            let mut below = 0;
            for (&ci, &n) in comps.iter().zip(bits) {
                let shift = if rev {
                    below
                } else {
                    total.saturating_sub(below).saturating_sub(n)
                };
                below = below.saturating_add(n);
                // n < 32 for every packed type; 32 would mean all bits.
                let max = 1u32.checked_shl(n).unwrap_or(0).wrapping_sub(1);
                if let Some(c) = v.get_mut(ci) {
                    *c = ((x >> shift) & max) as f32 / max as f32;
                }
            }
        }
        None => {
            let mut el = group;
            for &ci in comps {
                let Some((b, tail)) = el.split_at_checked(esize) else {
                    break;
                };
                el = tail;
                if let Some(c) = v.get_mut(ci) {
                    *c = component(element(b, esize, swap), ty);
                }
            }
        }
    }
    let [r, g, b, a, l] = v;
    if comps.contains(&4) {
        [l, l, l, a]
    } else {
        [r, g, b, a]
    }
}

/// The groups of `data`, one after the other without padding, as [r, g, b, a] (see `colour`).
/// None for an unsupported pair.
pub fn colours(data: &[u8], format: u32, ty: u32) -> Option<impl Iterator<Item = [f32; 4]>> {
    let comps = components(format)?;
    let (gsize, esize) = group(format, ty)?;
    let mut rest = data;
    Some(std::iter::from_fn(move || {
        let (g, tail) = rest.split_at_checked(gsize)?;
        rest = tail;
        Some(colour(g, comps, esize, ty, false))
    }))
}

/// The rectangle's `data` (from `layout`'s first byte, `total` bytes long) as width x height
/// RGBA8 pixels, bottom row first. None for an unsupported pair or short data.
pub fn unpack(
    data: &[u8],
    width: u32,
    height: u32,
    format: u32,
    ty: u32,
    align: u32,
    s: &Store,
) -> Option<Vec<u8>> {
    let comps = components(format)?;
    let (first, row, _) = layout(width, height, format, ty, align, s)?;
    let (gsize, esize) = group(format, ty)?;
    let pixels = (width as usize).checked_mul(height as usize)?;
    let mut out = Vec::with_capacity(pixels.checked_mul(4)?);
    for j in 0..height as usize {
        let start = first.checked_add(j.checked_mul(row)?)?;
        let line = data.get(start..start.checked_add((width as usize).checked_mul(gsize)?)?)?;
        let mut rest = line;
        while let Some((g, tail)) = rest.split_at_checked(gsize) {
            rest = tail;
            for c in colour(g, comps, esize, ty, s.swap_bytes) {
                // NaN clamps to 0 (Mesa: CLAMP then the float-to-ubyte conversion).
                let c = if c.is_nan() { 0.0 } else { c.clamp(0.0, 1.0) };
                out.push((c * 255.0).round() as u8);
            }
        }
    }
    Some(out)
}

/// A GL_COLOR_INDEX rectangle's indices, one per pixel, row by row (GL 1.1 spec 3.6.3,
/// "Unpacking"): integer types give their element's value (signed ones as two's complement,
/// as Mesa's extract_uint_indexes casts them to GLuint), GL_FLOAT its value truncated, and
/// GL_BITMAP one bit per pixel, the first pixel in each byte's most significant bit (the
/// initial GL_UNPACK_LSB_FIRST, FALSE), rows of ceil(row length / 8) bytes padded to the
/// alignment and GL_UNPACK_SKIP_PIXELS counted in bits. None for another type, or when the
/// rectangle runs past `data`.
/// Mesa: main/pack.c _mesa_unpack_color_index (extract_uint_indexes), main/image.c
/// _mesa_image_address (the bitmap addressing).
pub fn indexes(
    data: &[u8],
    width: u32,
    height: u32,
    ty: u32,
    align: u32,
    s: &Store,
) -> Option<Vec<u32>> {
    let (w, h) = (width as usize, height as usize);
    let mut out = Vec::with_capacity(w.checked_mul(h)?);
    let row_len = if s.row_length > 0 {
        s.row_length
    } else {
        width
    } as usize;
    let a = align.max(1) as usize;
    if ty == BITMAP {
        // a * ceil(row_len / (8a)) bytes per row.
        let row = row_len.div_ceil(8).checked_next_multiple_of(a)?;
        let skip = s.skip_pixels as usize;
        for j in 0..h {
            let start = (s.skip_rows as usize).checked_add(j)?.checked_mul(row)?;
            for i in 0..w {
                let bit = skip.checked_add(i)?;
                let byte = *data.get(start.checked_add(bit >> 3)?)?;
                out.push(u32::from(byte.wrapping_shl((bit & 7) as u32) >> 7));
            }
        }
        return Some(out);
    }
    let size = plain(ty).filter(|_| ty != HALF_FLOAT)?;
    let n = row_len.checked_mul(size)?;
    // GL 1.1 3.6.3: rows are padded to the alignment unless an element is at least that big.
    let row = if size >= a {
        n
    } else {
        n.checked_next_multiple_of(a)?
    };
    for j in 0..h {
        let start = (s.skip_rows as usize)
            .checked_add(j)?
            .checked_mul(row)?
            .checked_add((s.skip_pixels as usize).checked_mul(size)?)?;
        let line = data.get(start..start.checked_add(w.checked_mul(size)?)?)?;
        let mut rest = line;
        while let Some((g, tail)) = rest.split_at_checked(size) {
            rest = tail;
            let x = element(g, size, s.swap_bytes);
            out.push(match ty {
                e::BYTE => x as u8 as i8 as u32,
                e::SHORT => x as u16 as i16 as u32,
                // Saturating where C's cast is undefined (negative or past u32).
                e::FLOAT => f32::from_bits(x) as u32,
                _ => x,
            });
        }
    }
    Some(out)
}

/// The bytes `indexes` reads from its first byte, or None past usize or for a type it doesn't
/// take.
pub fn index_bytes(width: u32, height: u32, ty: u32, align: u32, s: &Store) -> Option<usize> {
    if width == 0 || height == 0 {
        return Some(0);
    }
    let row_len = if s.row_length > 0 {
        s.row_length
    } else {
        width
    } as usize;
    let a = align.max(1) as usize;
    let last = (s.skip_rows as usize).checked_add((height as usize).saturating_sub(1))?;
    if ty == BITMAP {
        let row = row_len.div_ceil(8).checked_next_multiple_of(a)?;
        let bits = (s.skip_pixels as usize).checked_add(width as usize)?;
        return last.checked_mul(row)?.checked_add(bits.div_ceil(8));
    }
    let size = plain(ty).filter(|_| ty != HALF_FLOAT)?;
    let n = row_len.checked_mul(size)?;
    let row = if size >= a {
        n
    } else {
        n.checked_next_multiple_of(a)?
    };
    last.checked_mul(row)?.checked_add(
        (s.skip_pixels as usize)
            .checked_add(width as usize)?
            .checked_mul(size)?,
    )
}

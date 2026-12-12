//! glReadPixels' packing: RGBA8 pixels read back from the framebuffer, converted to the format
//! and type the program asked for and laid out with its pack alignment. Shared by the GL 1.x
//! front (front.rs) and the compatibility front (gl/exports.rs).
//!
//! GL 1.1 spec 4.3.2 (Reading Pixels) and 3.6.4 (Table 3.5, the component conversions): the
//! colour is converted to floats in [0, 1], luminance is R + G + B clamped to [0, 1], and
//! integer types take c * (2^n - 1) (unsigned) or, as Mesa packs them, c * (2^(n-1) - 1)
//! rounded (signed: main/format_utils.c _mesa_float_to_snorm, so 0.0 stays 0; GL 1.1's
//! ((2^n - 1) c - 1) / 2 gives -1 for it once rounded). Mesa:
//! src/mesa/main/pack.c _mesa_pack_rgba_span_float (luminance as the clamped sum) and
//! src/mesa/main/readpix.c.

/// GL enums of the formats and types packed here.
pub mod e {
    pub const RED: u32 = 0x1903;
    pub const GREEN: u32 = 0x1904;
    pub const BLUE: u32 = 0x1905;
    pub const ALPHA: u32 = 0x1906;
    pub const RGB: u32 = 0x1907;
    pub const RGBA: u32 = 0x1908;
    pub const LUMINANCE: u32 = 0x1909;
    pub const LUMINANCE_ALPHA: u32 = 0x190a;
    pub const BGR: u32 = 0x80e0;
    pub const BGRA: u32 = 0x80e1;
    pub const BYTE: u32 = 0x1400;
    pub const UNSIGNED_BYTE: u32 = 0x1401;
    pub const SHORT: u32 = 0x1402;
    pub const UNSIGNED_SHORT: u32 = 0x1403;
    pub const INT: u32 = 0x1404;
    pub const UNSIGNED_INT: u32 = 0x1405;
    pub const FLOAT: u32 = 0x1406;
}

/// The bytes of one component of `ty`, or None for a type not packed here (packed types such
/// as UNSIGNED_SHORT_5_6_5, HALF_FLOAT, ...).
fn type_size(ty: u32) -> Option<usize> {
    Some(match ty {
        e::BYTE | e::UNSIGNED_BYTE => 1,
        e::SHORT | e::UNSIGNED_SHORT => 2,
        e::INT | e::UNSIGNED_INT | e::FLOAT => 4,
        _ => return None,
    })
}

/// The components `format` takes from a pixel, as indices into [r, g, b, a, luminance], or None
/// for a format not packed here (depth, stencil, colour index).
fn components(format: u32) -> Option<&'static [usize]> {
    Some(match format {
        e::RED => &[0],
        e::GREEN => &[1],
        e::BLUE => &[2],
        e::ALPHA => &[3],
        e::RGB => &[0, 1, 2],
        e::RGBA => &[0, 1, 2, 3],
        e::BGR => &[2, 1, 0],
        e::BGRA => &[2, 1, 0, 3],
        e::LUMINANCE => &[4],
        e::LUMINANCE_ALPHA => &[4, 3],
        _ => return None,
    })
}

/// Whether glReadPixels can pack this format and type.
pub fn supported(format: u32, ty: u32) -> bool {
    components(format).is_some() && type_size(ty).is_some()
}

/// The bytes of one row of `width` pixels, padded to `align` (GL 1.1 spec 3.6.4: rows are
/// padded only when a component is smaller than the alignment). 0 for an unsupported pair or
/// a size past usize.
pub fn row_bytes(width: usize, format: u32, ty: u32, align: usize) -> usize {
    let (Some(c), Some(s)) = (components(format), type_size(ty)) else {
        return 0;
    };
    let Some(n) = width.checked_mul(c.len()).and_then(|n| n.checked_mul(s)) else {
        return 0;
    };
    if s >= align.max(1) {
        n
    } else {
        n.checked_next_multiple_of(align.max(1)).unwrap_or(0)
    }
}

/// One component as `ty`'s bytes, little-endian (`out` is the component's own bytes).
fn put(out: &mut [u8], ty: u32, c: f32) {
    let c = c.clamp(0.0, 1.0);
    let bytes: &[u8] = match ty {
        e::UNSIGNED_BYTE => &[(c * 255.0).round() as u8],
        e::BYTE => &[(c * 127.0).round() as i8 as u8],
        e::UNSIGNED_SHORT => &((c * 65535.0).round() as u16).to_le_bytes(),
        e::SHORT => &((c * 32767.0).round() as i16).to_le_bytes(),
        e::UNSIGNED_INT => &((f64::from(c) * 4294967295.0).round() as u32).to_le_bytes(),
        e::INT => &((f64::from(c) * 2147483647.0).round() as i32).to_le_bytes(),
        _ => &c.to_le_bytes(), // FLOAT
    };
    for (d, b) in out.iter_mut().zip(bytes) {
        *d = *b;
    }
}

/// `rgba` (width x height RGBA8 pixels, GL's row order) packed as the program's `format` and
/// `ty` with `align`: row_bytes(...) * height bytes. None when the pair isn't `supported` or
/// the size doesn't fit.
pub fn pack(
    rgba: &[u8],
    width: usize,
    height: usize,
    format: u32,
    ty: u32,
    align: usize,
) -> Option<Vec<u8>> {
    let comps = components(format)?;
    let size = type_size(ty)?;
    let row = row_bytes(width, format, ty, align);
    let mut out = vec![0u8; row.checked_mul(height)?];
    let pixel = comps.len().checked_mul(size)?;
    let src_row = width.checked_mul(4)?;
    if row == 0 || src_row == 0 {
        return Some(out);
    }
    for (src, dst) in rgba.chunks_exact(src_row).zip(out.chunks_mut(row)) {
        for (p, d) in src.chunks_exact(4).zip(dst.chunks_mut(pixel)) {
            let &[r, g, b, a] = p else { continue };
            let f = [r, g, b, a].map(|b| f32::from(b) / 255.0);
            let l = (f[0] + f[1] + f[2]).min(1.0);
            let v = [f[0], f[1], f[2], f[3], l];
            for (&ci, o) in comps.iter().zip(d.chunks_mut(size)) {
                put(o, ty, v.get(ci).copied().unwrap_or(0.));
            }
        }
    }
    Some(out)
}

/// glReadPixels' rectangle clipped to the framebuffer (`fb`, its width and height): the
/// pixels outside it are not read and the program's memory for them is left alone (Mesa:
/// main/image.c _mesa_clip_readpixels, which skips them). The read then allocates no more
/// than the framebuffer, whatever size the program asks for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Clip {
    /// The visible part, in framebuffer coordinates.
    pub x: i64,
    pub y: i64,
    pub w: usize,
    pub h: usize,
    /// Its offset into the program's rectangle, in pixels.
    pub dx: usize,
    pub dy: usize,
}

pub fn clip(x: i64, y: i64, w: i64, h: i64, fb: (i64, i64)) -> Option<Clip> {
    let (x0, y0) = (x.max(0), y.max(0));
    let x1 = x.saturating_add(w).min(fb.0);
    let y1 = y.saturating_add(h).min(fb.1);
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    Some(Clip {
        x: x0,
        y: y0,
        w: usize::try_from(x1.saturating_sub(x0)).ok()?,
        h: usize::try_from(y1.saturating_sub(y0)).ok()?,
        dx: usize::try_from(x0.saturating_sub(x)).ok()?,
        dy: usize::try_from(y0.saturating_sub(y)).ok()?,
    })
}

/// `rgba` (the clipped part's RGBA8 pixels, c.w x c.h) packed and placed in the program's
/// image of `width` pixels per row with `align`: each row's bytes and its offset from the
/// image's start. None for an unsupported pair or an offset past u32.
pub fn place(
    rgba: &[u8],
    c: Clip,
    width: usize,
    format: u32,
    ty: u32,
    align: usize,
) -> Option<Vec<(u32, Vec<u8>)>> {
    let packed = pack(rgba, c.w, c.h, format, ty, 1)?;
    let row = row_bytes(c.w, format, ty, 1);
    let stride = row_bytes(width, format, ty, align);
    let pixel = row_bytes(1, format, ty, 1);
    (0..c.h)
        .map(|i| {
            let start = i.checked_mul(row)?;
            let r = packed.get(start..start.checked_add(row)?)?;
            let at =
                c.dy.checked_add(i)?
                    .checked_mul(stride)?
                    .checked_add(c.dx.checked_mul(pixel)?)?;
            Some((u32::try_from(at).ok()?, r.to_vec()))
        })
        .collect()
}

/// Whether glReadPixels can pack depth (GL_DEPTH_COMPONENT) or stencil (GL_STENCIL_INDEX) as
/// `ty`: the byte, short, int and float types (GL_BITMAP stencil and packed types are not
/// packed here).
pub fn zs_supported(ty: u32) -> bool {
    type_size(ty).is_some()
}

/// One depth value in [0, 1] as `ty`'s bytes, little-endian, converted as Mesa packs depth:
/// main/pack.c _mesa_pack_depth_span with main/macros.h's FLOAT_TO_UBYTE, FLOAT_TO_BYTE,
/// CLAMPED_FLOAT_TO_USHORT, FLOAT_TO_SHORT, FLOAT_TO_UINT and FLOAT_TO_INT (truncating, except
/// the unsigned short's round-to-even).
pub fn depth_bytes(ty: u32, d: f32) -> Vec<u8> {
    match ty {
        e::UNSIGNED_BYTE => vec![(d * 255.0) as i32 as u8],
        e::BYTE => vec![
            (((255.0 * d) as i32)
                .saturating_sub(1)
                .checked_div(2)
                .unwrap_or(0)) as i8 as u8,
        ],
        e::UNSIGNED_SHORT => ((d * 65535.0).round_ties_even() as u16)
            .to_le_bytes()
            .to_vec(),
        e::SHORT => ((((65535.0 * d) as i32)
            .saturating_sub(1)
            .checked_div(2)
            .unwrap_or(0)) as i16)
            .to_le_bytes()
            .to_vec(),
        e::UNSIGNED_INT => ((f64::from(d) * 4294967295.0) as u32)
            .to_le_bytes()
            .to_vec(),
        e::INT => ((2147483647.0 * f64::from(d)) as i32)
            .to_le_bytes()
            .to_vec(),
        _ => d.to_le_bytes().to_vec(), // FLOAT
    }
}

/// One stencil index as `ty`'s bytes, little-endian: the value itself, GL_BYTE its low seven
/// bits, GL_FLOAT as a float (Mesa: main/pack.c _mesa_pack_stencil_span).
pub fn stencil_bytes(ty: u32, s: u8) -> Vec<u8> {
    match ty {
        e::UNSIGNED_BYTE => vec![s],
        e::BYTE => vec![s & 0x7f],
        e::UNSIGNED_SHORT | e::SHORT => u16::from(s).to_le_bytes().to_vec(),
        e::UNSIGNED_INT | e::INT => u32::from(s).to_le_bytes().to_vec(),
        _ => f32::from(s).to_le_bytes().to_vec(), // FLOAT
    }
}

/// Single-component pixels already packed as `ty` (`packed`: the clipped part, c.w x c.h,
/// rows bottom first) placed in the program's image of `width` pixels per row with `align`
/// (rows padded only when the component is smaller than the alignment, GL 1.1 spec 3.6.4):
/// each row's bytes and its offset from the image's start, as `place` does for colour.
pub fn place_single(
    packed: &[u8],
    c: Clip,
    width: usize,
    ty: u32,
    align: usize,
) -> Option<Vec<(u32, Vec<u8>)>> {
    let size = type_size(ty)?;
    let row = c.w.checked_mul(size)?;
    let n = width.checked_mul(size)?;
    let stride = if size >= align.max(1) {
        n
    } else {
        n.checked_next_multiple_of(align.max(1))?
    };
    (0..c.h)
        .map(|i| {
            let start = i.checked_mul(row)?;
            let r = packed.get(start..start.checked_add(row)?)?;
            let at =
                c.dy.checked_add(i)?
                    .checked_mul(stride)?
                    .checked_add(c.dx.checked_mul(size)?)?;
            Some((u32::try_from(at).ok()?, r.to_vec()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Mesa _mesa_float_to_snorm: round(c * (2^(n-1) - 1)); 0 packs as 0, 1 as the maximum.
    #[test]
    fn signed_types_as_mesa_packs_them() {
        let px = [0u8, 255, 128, 0];
        assert_eq!(
            pack(&px, 1, 1, e::RGBA, e::BYTE, 1).unwrap(),
            [0, 127, 64, 0]
        );
        let s = pack(&px, 1, 1, e::RGB, e::SHORT, 1).unwrap();
        assert_eq!(s, [0, 0, 0xff, 0x7f, 0x40, 0x40]); // 0, 32767, round(128/255 * 32767) = 16448
        let i = pack(&px, 1, 1, e::GREEN, e::INT, 1).unwrap();
        assert_eq!(i, i32::MAX.to_le_bytes());
    }

    /// Mesa _mesa_clip_readpixels: the visible part only, placed at its offset in the
    /// program's rectangle; nothing for a rectangle off the framebuffer.
    #[test]
    fn clipped_to_the_framebuffer() {
        assert_eq!(clip(10, 10, 5, 5, (8, 8)), None);
        assert_eq!(
            clip(0, 0, 65536, 65536, (8, 8)).map(|c| (c.w, c.h)),
            Some((8, 8))
        );
        let c = clip(-2, -1, 4, 3, (8, 8)).unwrap();
        assert_eq!(
            c,
            Clip {
                x: 0,
                y: 0,
                w: 2,
                h: 2,
                dx: 2,
                dy: 1
            }
        );
        // 2 x 2 visible RGBA8 pixels into a 4-pixel-wide RGBA ubyte image: rows at 1 * 16 + 2 * 4.
        let rows = place(&[1u8; 16], c, 4, e::RGBA, e::UNSIGNED_BYTE, 4).unwrap();
        assert_eq!(
            rows.iter().map(|(o, r)| (*o, r.len())).collect::<Vec<_>>(),
            [(24, 8), (40, 8)]
        );
    }

    #[test]
    fn float_rgba_and_rgb() {
        let px = [64u8, 128, 191, 255];
        let out = pack(&px, 1, 1, e::RGBA, e::FLOAT, 4).unwrap();
        let f: Vec<f32> = out
            .chunks(4)
            .map(|b| f32::from_le_bytes(b.try_into().unwrap()))
            .collect();
        assert_eq!(f, vec![64.0 / 255.0, 128.0 / 255.0, 191.0 / 255.0, 1.0]);
        assert_eq!(pack(&px, 1, 1, e::RGB, e::FLOAT, 4).unwrap().len(), 12);
    }

    #[test]
    fn ubyte_rows_padded_to_alignment() {
        // 3 RGB pixels = 9 bytes, padded to 12 with alignment 4, unpadded with 1.
        let px = [10u8; 3 * 2 * 4];
        assert_eq!(
            pack(&px, 3, 2, e::RGB, e::UNSIGNED_BYTE, 4).unwrap().len(),
            24
        );
        assert_eq!(
            pack(&px, 3, 2, e::RGB, e::UNSIGNED_BYTE, 1).unwrap().len(),
            18
        );
        // Floats aren't padded below their own size.
        assert_eq!(row_bytes(3, e::RGB, e::FLOAT, 4), 36);
    }

    #[test]
    fn luminance_is_the_clamped_sum_and_bgra_swaps() {
        let px = [100u8, 100, 100, 7];
        assert_eq!(
            pack(&px, 1, 1, e::LUMINANCE, e::UNSIGNED_BYTE, 1).unwrap(),
            vec![255]
        );
        assert_eq!(
            pack(&[1, 2, 3, 4], 1, 1, e::BGRA, e::UNSIGNED_BYTE, 1).unwrap(),
            vec![3, 2, 1, 4]
        );
        assert_eq!(
            pack(&px, 1, 1, e::LUMINANCE_ALPHA, e::UNSIGNED_BYTE, 1).unwrap(),
            vec![255, 7]
        );
    }

    #[test]
    fn depth_is_not_packed() {
        assert!(!supported(0x1902, e::FLOAT)); // GL_DEPTH_COMPONENT
        assert!(pack(&[0; 4], 1, 1, 0x1902, e::FLOAT, 4).is_none());
    }
}

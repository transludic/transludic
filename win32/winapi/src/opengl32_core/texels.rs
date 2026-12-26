//! A texture upload whose components have another type than the texture's: GL converts each value
//! (OpenGL 4.6 core, 8.4.4 and 2.3.5), while GLES 3.0 takes only the pairs of its table 3.2.
// provenance-default: clean

use crate::opengl32::pack::e;
use crate::opengl32::unpack::{self, DEPTH_COMPONENT, GL_RG, HALF_FLOAT};

const DEPTH_STENCIL: u32 = 0x84f9;
const UNSIGNED_INT_24_8: u32 = 0x84fa;

/// The first `texels` pixels of `data` (`format` and `ty`, rows without padding) as `to_format`
/// and `to_type`, one of es_format's pairs that isn't an integer format. A missing colour is 0, a
/// missing alpha 1. None between depth and colour, or for a type that isn't known here.
pub(super) fn by_value(
    data: &[u8],
    (format, ty): (u32, u32),
    (to_format, to_type): (u32, u32),
    texels: usize,
) -> Option<Vec<u8>> {
    let is_depth = format == DEPTH_COMPONENT;
    if is_depth != matches!(to_format, DEPTH_COMPONENT | DEPTH_STENCIL) {
        return None;
    }
    let channels = match to_format {
        e::RED | DEPTH_COMPONENT | DEPTH_STENCIL => 1,
        GL_RG => 2,
        e::RGB => 3,
        e::RGBA => 4,
        _ => return None,
    };
    // Depth is one component, read like a red one.
    let read_as = if is_depth { e::RED } else { format };
    let mut out = Vec::new();
    for texel in unpack::colours(data, read_as, ty)?.take(texels) {
        let [r, g, b, a] = texel;
        match to_type {
            unpack::UNSIGNED_SHORT_5_6_5 => {
                let v = (fixed(r, 31.) << 11) | (fixed(g, 63.) << 5) | fixed(b, 31.);
                out.extend((v as u16).to_le_bytes());
            }
            unpack::UNSIGNED_SHORT_4_4_4_4 => {
                let (r, g) = (fixed(r, 15.) << 12, fixed(g, 15.) << 8);
                let v = r | g | (fixed(b, 15.) << 4) | fixed(a, 15.);
                out.extend((v as u16).to_le_bytes());
            }
            unpack::UNSIGNED_SHORT_5_5_5_1 => {
                let (r, g) = (fixed(r, 31.) << 11, fixed(g, 31.) << 6);
                let v = r | g | (fixed(b, 31.) << 1) | fixed(a, 1.);
                out.extend((v as u16).to_le_bytes());
            }
            unpack::UNSIGNED_INT_2_10_10_10_REV => {
                let (r, g) = (fixed(r, 1023.), fixed(g, 1023.) << 10);
                let v = r | g | (fixed(b, 1023.) << 20) | (fixed(a, 3.) << 30);
                out.extend(v.to_le_bytes());
            }
            // Depth in the high 24 bits; the stencil isn't given: 0.
            UNSIGNED_INT_24_8 => out.extend((fixed(r, 16_777_215.) << 8).to_le_bytes()),
            _ => {
                for value in texel.into_iter().take(channels) {
                    push(&mut out, value, to_type)?;
                }
            }
        }
    }
    Some(out)
}

/// Appends one component of a plain type.
fn push(out: &mut Vec<u8>, value: f32, ty: u32) -> Option<()> {
    match ty {
        e::UNSIGNED_BYTE => out.push(fixed(value, 255.) as u8),
        e::BYTE => out.push((value.clamp(-1.0, 1.0) * 127.).round() as i8 as u8),
        e::UNSIGNED_SHORT => out.extend((fixed(value, 65_535.) as u16).to_le_bytes()),
        e::UNSIGNED_INT => out.extend(fixed(value, 4_294_967_295.).to_le_bytes()),
        HALF_FLOAT => out.extend(crate::d3d9::f32_to_f16(value).to_le_bytes()),
        e::FLOAT => out.extend(value.to_le_bytes()),
        _ => return None,
    }
    Some(())
}

/// `value`, clamped to 0..1, as an unsigned normalized integer whose largest value is `max`
/// (OpenGL 4.6 core, 2.3.5: rounded to the nearest; a NaN is 0).
fn fixed(value: f32, max: f64) -> u32 {
    (f64::from(value.clamp(0.0, 1.0)) * max).round() as u32
}

/// Values worked out by hand from the specification's conversions.
#[cfg(test)]
mod tests {
    use super::*;

    const UBYTE: u32 = e::UNSIGNED_BYTE;

    fn shorts(values: &[u16]) -> Vec<u8> {
        values.iter().flat_map(|v| v.to_le_bytes()).collect()
    }

    fn floats(values: &[f32]) -> Vec<u8> {
        values.iter().flat_map(|v| v.to_le_bytes()).collect()
    }

    /// Two texels of bytes, red and a half transparent blue, in each type a texture takes.
    #[test]
    fn bytes_into_every_type() {
        let rgba = [255, 0, 0, 255, 0, 0, 255, 51];
        let into = |format, ty| by_value(&rgba, (e::RGBA, UBYTE), (format, ty), 2).unwrap();
        assert_eq!(into(e::RGB, 0x8363), shorts(&[0xf800, 0x001f]));
        assert_eq!(into(e::RGBA, 0x8033), shorts(&[0xf00f, 0x00f3]));
        assert_eq!(into(e::RGBA, 0x8034), shorts(&[0xf801, 0x003e]));
        let of_words = [0xc000_03ffu32, 0x7ff0_0000].map(u32::to_le_bytes);
        assert_eq!(into(e::RGBA, 0x8368), of_words.concat());
        assert_eq!(into(e::RGBA, e::BYTE), [127, 0, 0, 127, 0, 0, 127, 25]);
        let of_floats = floats(&[1., 0., 0., 1., 0., 0., 1., 0.2]);
        assert_eq!(into(e::RGBA, e::FLOAT), of_floats);
        assert_eq!(into(e::RED, e::FLOAT), floats(&[1., 0.]));
        assert_eq!(into(GL_RG, e::FLOAT), floats(&[1., 0., 0., 0.]));
        let of_halves = shorts(&[0x3c00, 0, 0, 0x3c00, 0, 0, 0x3c00, 0x3266]);
        assert_eq!(into(e::RGBA, HALF_FLOAT), of_halves);
    }

    #[test]
    fn the_order_and_the_missing_components() {
        let into = |data: &[u8], format, to| by_value(data, (format, UBYTE), to, 1);
        let bgr = into(&[0, 51, 255], e::BGR, (e::RGBA, e::FLOAT));
        assert_eq!(bgr, Some(floats(&[1., 0.2, 0., 1.])));
        let red = into(&[255], e::RED, (e::RGBA, 0x8033));
        assert_eq!(red, Some(shorts(&[0xf00f])));
    }

    #[test]
    fn floats_are_clamped_for_integers_alone() {
        let data = floats(&[-2., 0.5, 7., f32::NAN]);
        let into = |to| by_value(&data, (e::RGBA, e::FLOAT), to, 1).unwrap();
        assert_eq!(into((e::RGBA, UBYTE)), [0, 128, 255, 0]);
        assert_eq!(into((e::RGB, e::BYTE)), [0x81, 64, 127]);
        let halves = shorts(&[0xc000, 0x3800, 0x4700]);
        assert_eq!(into((e::RGB, HALF_FLOAT)), halves);
    }

    #[test]
    fn packed_sources() {
        let data = shorts(&[0xf81f]);
        let source = (e::RGB, unpack::UNSIGNED_SHORT_5_6_5);
        let bytes = by_value(&data, source, (e::RGBA, UBYTE), 1);
        assert_eq!(bytes, Some(vec![255, 0, 255, 255]));
    }

    #[test]
    fn depth_is_no_colour() {
        let half = floats(&[0.5]);
        let into = |to| by_value(&half, (DEPTH_COMPONENT, e::FLOAT), to, 1);
        let of = |v: u32| Some(v.to_le_bytes().to_vec());
        assert_eq!(
            into((DEPTH_COMPONENT, e::UNSIGNED_SHORT)),
            Some(shorts(&[0x8000]))
        );
        assert_eq!(into((DEPTH_COMPONENT, e::UNSIGNED_INT)), of(0x8000_0000));
        assert_eq!(into((DEPTH_STENCIL, UNSIGNED_INT_24_8)), of(0x8000_0000));
        assert_eq!(into((e::RED, e::UNSIGNED_BYTE)), None);
        let bytes = by_value(&[255], (e::RED, UBYTE), (DEPTH_COMPONENT, e::FLOAT), 1);
        assert_eq!(bytes, None);
    }
}

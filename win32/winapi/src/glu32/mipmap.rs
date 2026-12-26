// SPDX-License-Identifier: Apache-2.0
//! gluBuild2DMipmaps' image: which formats and types it takes, reading the program's rectangle,
//! the size of level 0 and the scaling between levels.
//!
//! Sources: the GLU 1.3 specification, sections 3.1 and 3.2; the Khronos man page of
//! gluBuild2DMipmaps (formats, sizes); the OpenGL specification for the unpack state, which
//! opengl32/unpack.rs implements. Images are handled with 8 bits per component.
// provenance-default: clean

use crate::opengl32::unpack::{self, Store};

const GL_LUMINANCE: u32 = 0x1909;
const GL_LUMINANCE_ALPHA: u32 = 0x190a;
const GL_ALPHA: u32 = 0x1906;
const GL_RGB: u32 = 0x1907;
const GL_RGBA: u32 = 0x1908;
const GL_RED: u32 = 0x1903;
const GL_BLUE: u32 = 0x1905;
const GL_BGR: u32 = 0x80e0;
const GL_BGRA: u32 = 0x80e1;
const GL_BYTE: u32 = 0x1400;
const GL_FLOAT: u32 = 0x1406;

/// An image of unsigned bytes, its rows without padding.
pub(super) struct Image {
    pub(super) width: usize,
    pub(super) height: usize,
    /// The components of a texel.
    components: usize,
    pub(super) bytes: Vec<u8>,
}

/// The format the levels of a `format` image are uploaded in, and the components of an RGBA8
/// texel (unpack.rs) it takes. A single colour component is RGB with the other two 0. None for
/// a format gluBuild2DMipmaps doesn't take (the man page's list).
pub(super) fn upload_format(format: u32) -> Option<(u32, &'static [usize])> {
    Some(match format {
        unpack::COLOR_INDEX | unpack::DEPTH_COMPONENT | GL_LUMINANCE => (format, &[0]),
        GL_ALPHA => (GL_ALPHA, &[3]),
        GL_LUMINANCE_ALPHA => (GL_LUMINANCE_ALPHA, &[0, 3]),
        GL_RED..=GL_BLUE | GL_RGB | GL_BGR => (GL_RGB, &[0, 1, 2]),
        GL_RGBA | GL_BGRA => (GL_RGBA, &[0, 1, 2, 3]),
        _ => return None,
    })
}

/// The GLU error of an image of type `ty` whose format is one `upload_format` knows, None for a
/// type of GLU 1.3 that the format can have. A packed type belongs to formats of three or of four
/// components: GLU_INVALID_VALUE with another. GL_BITMAP is for colour indexes, and that it is
/// GLU_INVALID_ENUM with another format is our choice (Wine gives 0 and leaves a GL error).
// Source: Wine run gluimage.c, every format with every type
pub(super) fn type_error(format: u32, ty: u32) -> Option<i32> {
    const GL_INVALID_OPERATION: u32 = 0x0502;
    match ty {
        GL_BYTE..=GL_FLOAT => None,
        unpack::HALF_FLOAT => Some(super::GLU_INVALID_ENUM),
        _ => unpack::check(format, ty).map(|error| match error {
            GL_INVALID_OPERATION => super::GLU_INVALID_VALUE,
            _ => super::GLU_INVALID_ENUM,
        }),
    }
}

/// Whether a component of the type can have a value that an unsigned byte doesn't hold: more bits,
/// or a negative one.
pub(super) fn more_than_a_byte(ty: u32) -> bool {
    matches!(
        ty,
        GL_BYTE | 0x1402
            ..=GL_FLOAT | unpack::UNSIGNED_INT_10_10_10_2 | unpack::UNSIGNED_INT_2_10_10_10_REV
    )
}

/// The bytes from the image's address that its rectangle reaches to.
pub(super) fn extent(
    (width, height): (u32, u32),
    format: u32,
    ty: u32,
    (align, store): &(u32, Store),
) -> Option<usize> {
    match format {
        unpack::COLOR_INDEX => unpack::index_bytes(width, height, ty, *align, store),
        _ => unpack::layout(width, height, read_as(format), ty, *align, store).map(|l| l.2),
    }
}

/// Depth is one component, read like a luminance.
fn read_as(format: u32) -> u32 {
    match format {
        unpack::DEPTH_COMPONENT => GL_LUMINANCE,
        _ => format,
    }
}

/// The program's rectangle in `data` as an image of `upload_format`'s components. None when it
/// doesn't fit in memory.
pub(super) fn read(
    data: &[u8],
    (width, height): (u32, u32),
    format: u32,
    ty: u32,
    (align, store): &(u32, Store),
) -> Option<Image> {
    let (_, chosen) = upload_format(format)?;
    let texels = (width as usize).checked_mul(height as usize)?;
    // The unpacked form has four bytes per texel: refuse here what an allocation would die of.
    Vec::<u32>::new().try_reserve_exact(texels).ok()?;
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(texels.checked_mul(chosen.len())?)
        .ok()?;
    if format == unpack::COLOR_INDEX {
        let indexes = unpack::indexes(data, width, height, ty, *align, store)?;
        bytes.extend(indexes.iter().map(|&i| i as u8));
    } else {
        let rgba = unpack::unpack(data, width, height, read_as(format), ty, *align, store)?;
        for texel in rgba.chunks_exact(4) {
            bytes.extend(chosen.iter().filter_map(|&c| texel.get(c)));
        }
    }
    Some(Image {
        width: width as usize,
        height: height as usize,
        components: chosen.len(),
        bytes,
    })
}

/// Level 0's size: each side the nearest power of two, the larger one from exactly between two;
/// then both halved (to no less than 1) until neither is above `max`.
pub(super) fn level_size(width: u32, height: u32, max: u32) -> (usize, usize) {
    let nearest = |side: u32| {
        let below = 1u64 << side.max(1).ilog2();
        let over = u64::from(side).saturating_sub(below);
        if over.saturating_mul(2) >= below {
            below << 1
        } else {
            below
        }
    };
    let (mut w, mut h) = (nearest(width), nearest(height));
    while w.max(h) > u64::from(max.max(1)) {
        (w, h) = ((w >> 1).max(1), (h >> 1).max(1));
    }
    (w as usize, h as usize)
}

/// For each of `to` texels along one side, the texels of the `from` old ones it is made of, with
/// their weights (summing to 1). Shrinking averages the stretch the new texel covers;
/// enlarging interpolates between the two nearest centres (GLU 1.3, 3.1).
fn taps(from: usize, to: usize) -> Vec<Vec<(usize, f32)>> {
    let scale = from as f64 / to.max(1) as f64;
    let last = from.saturating_sub(1);
    (0..to)
        .map(|i| {
            if scale > 1.0 {
                let (start, end) = (i as f64 * scale, (i as f64 + 1.0) * scale);
                (start as usize..=last)
                    .map(|t| {
                        let covered = end.min(t as f64 + 1.0) - start.max(t as f64);
                        (t, (covered / scale) as f32)
                    })
                    .take_while(|&(_, weight)| weight > 0.0)
                    .collect()
            } else {
                let at = ((i as f64 + 0.5) * scale - 0.5).max(0.0);
                let right = at.fract() as f32;
                let left = (at as usize).min(last);
                vec![
                    (left, 1.0 - right),
                    (left.saturating_add(1).min(last), right),
                ]
            }
        })
        .collect()
}

impl Image {
    /// The image scaled to another size; None when there is no memory for it.
    pub(super) fn scaled(&self, width: usize, height: usize) -> Option<Image> {
        let n = self.components.max(1);
        let row = self.width.checked_mul(n)?.max(1);
        let new_row = width.checked_mul(n)?;
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(new_row.checked_mul(height)?).ok()?;
        let across = taps(self.width, width);
        let mut sums = vec![0f32; new_row];
        for lines in taps(self.height, height) {
            sums.fill(0.0);
            for (y, down) in lines {
                let start = y.checked_mul(row)?;
                let line = self.bytes.get(start..start.checked_add(row)?)?;
                let new_texels = across.iter().flat_map(|t| (0..n).map(move |c| (c, t)));
                for (sum, (component, texels)) in sums.iter_mut().zip(new_texels) {
                    for &(x, weight) in texels {
                        let at = x.saturating_mul(n).saturating_add(component);
                        let old = line.get(at).copied().unwrap_or(0);
                        *sum += f32::from(old) * weight * down;
                    }
                }
            }
            bytes.extend(sums.iter().map(|s| s.round() as u8));
        }
        Some(Image {
            width,
            height,
            components: n,
            bytes,
        })
    }
}

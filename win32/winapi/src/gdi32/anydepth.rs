// SPDX-License-Identifier: Apache-2.0
//! Bitmaps of any depth: a default colour table for one without, pixels read and written as
//! R, G, B (`RgbPixels`) for the calls that compute 32-bit colours, and device copies.
// provenance: clean (Microsoft: BITMAPINFOHEADER, CreateDIBSection; the 8-bit default table is this project's choice)

use std::sync::Arc;

use runtime::Context;

use crate::{
    bitmap_format::Bitmap,
    gdi32::{self, HBITMAP, Object},
};

/// A 32-bit pixel's red, green and blue fields when it is B, G, R, X.
const MASKS_888: [u32; 3] = [0x00ff_0000, 0x0000_ff00, 0x0000_00ff];

/// `bmp` with a colour table when its depth needs one and it has none: black and white for a
/// 1-bit device bitmap, else Windows' default table of that depth, as a bitmap CreateBitmap
/// makes has (palette.rs default_color_table).
pub(crate) fn with_table(bmp: &Arc<Bitmap>) -> Arc<Bitmap> {
    let mono_ddb = bmp.bit_count == 1 && !bmp.dib;
    let missing = bmp.palette.is_empty() || (mono_ddb && bmp.palette.len() < 2);
    if bmp.bit_count > 8 || !missing {
        return bmp.clone();
    }
    Arc::new(Bitmap {
        width: bmp.width,
        height: bmp.height,
        is_bottom_up: bmp.is_bottom_up,
        bit_count: bmp.bit_count,
        palette: super::palette::default_color_table(bmp.bit_count),
        pixels: bmp.pixels,
        bgrx: bmp.bgrx,
        masks: bmp.masks,
        bitfields: bmp.bitfields,
        dib: bmp.dib,
        foreign_bits: bmp.foreign_bits,
        pitch: bmp.pitch,
    })
}

/// The guest address of screen row `y`.
fn row_address(bmp: &Bitmap, y: u32) -> Option<u32> {
    let row = if bmp.is_bottom_up {
        bmp.height.checked_sub(y)?.checked_sub(1)?
    } else {
        y
    };
    bmp.pixels.checked_add(row.checked_mul(bmp.stride())?)
}

/// Whether a call that computes 32-bit pixels can store them in `bmp` as they are.
pub(crate) fn plain_32(bmp: &Bitmap) -> bool {
    bmp.bit_count == 32 && bmp.palette.is_empty() && (!bmp.bitfields || bmp.masks == MASKS_888)
}

/// A bitmap of any depth read and written a pixel at a time as R, G, B. A colour written
/// becomes a 1-, 4- or 8-bit bitmap's nearest table entry, and the top bits of a 16-bit
/// one's fields. Only the pixel asked for changes.
pub(crate) struct RgbPixels {
    bmp: Arc<Bitmap>,
    /// The last colour written and its pixel: a run of one colour searches the table once.
    last: Option<([u8; 3], u32)>,
}

impl RgbPixels {
    pub(crate) fn new(bmp: &Arc<Bitmap>) -> RgbPixels {
        RgbPixels {
            bmp: with_table(bmp),
            last: None,
        }
    }

    /// Pixel (x, y), counted from the top; None outside the bitmap or guest memory.
    pub(crate) fn get(&self, memory: &runtime::Memory, x: u32, y: u32) -> Option<[u8; 3]> {
        if x >= self.bmp.width || y >= self.bmp.height {
            return None;
        }
        let at = row_address(&self.bmp, y)?;
        let line = crate::guest::bytes(memory, at, self.bmp.stride() as usize)?;
        let pixel = super::fill::get_px(line, x as usize, self.bmp.bit_count.into());
        Some(super::fill::pixel_to_colorref(&self.bmp, pixel).to_rgb())
    }

    /// Writes pixel (x, y), counted from the top; nothing outside the bitmap.
    pub(crate) fn put(&mut self, memory: &mut runtime::Memory, x: u32, y: u32, rgb: [u8; 3]) {
        if x >= self.bmp.width || y >= self.bmp.height {
            return;
        }
        let pixel = match self.last {
            Some((c, v)) if c == rgb => v,
            _ => {
                let Some(v) = super::fill::colorref_to_pixel(&self.bmp, rgb) else {
                    return;
                };
                self.last = Some((rgb, v));
                v
            }
        };
        let stride = self.bmp.stride() as usize;
        if let Some(line) =
            row_address(&self.bmp, y).and_then(|at| crate::guest::bytes_mut(memory, at, stride))
        {
            super::fill::set_px(line, x as usize, self.bmp.bit_count.into(), pixel);
        }
    }
}

/// A new device bitmap of `depth` bits (32, or 1 for a black and white picture), `width` x
/// `height`, of the picture `source` describes, whose rows are `rows` (in the order and with
/// the stride of `source`), sampled to that size. None when the bitmap can't be made.
pub(crate) fn device_bitmap(
    ctx: &mut Context,
    source: &Bitmap,
    rows: &[u8],
    width: u32,
    height: u32,
    depth: u8,
) -> Option<HBITMAP> {
    let handle = gdi32::CreateBitmap(
        ctx,
        i32::try_from(width).ok()?,
        i32::try_from(height).ok()?,
        1,
        depth.into(),
        0,
    );
    let made: Arc<Bitmap> = match gdi32::lock().objects.get(handle) {
        Some(Object::Bitmap(b)) if b.bit_count == depth && b.pixels != 0 => b.clone(),
        _ => return None,
    };
    // The pixel of the source that pixel `at` of `len` shows.
    let sample = |at: u32, len: u32, of: u32| {
        u64::from(at)
            .saturating_mul(u64::from(of))
            .checked_div(u64::from(len))
            .and_then(|v| u32::try_from(v).ok())
            .unwrap_or(0)
    };
    let mut line = vec![0u8; (source.width as usize).saturating_mul(4)];
    let mut out = vec![0u8; made.stride() as usize];
    for y in 0..height {
        let sy = sample(y, height, source.height);
        let sy = if source.is_bottom_up {
            source.height.saturating_sub(sy).saturating_sub(1)
        } else {
            sy
        };
        source.read_pixels(rows, sy, 0, source.width, &mut line);
        for x in 0..width {
            let at = (sample(x, width, source.width) as usize).saturating_mul(4);
            if let Some(&[r, g, b]) = line.get(at..at.saturating_add(3)) {
                // A device bitmap's bytes are B, G, R, X; a 1-bit one's white is 1.
                let pixel = if depth == 1 {
                    u32::from(r != 0)
                } else {
                    u32::from_le_bytes([b, g, r, 0])
                };
                super::fill::set_px(&mut out, x as usize, depth.into(), pixel);
            }
        }
        if let Some(addr) = row_address(&made, y) {
            crate::guest::write_bytes(&mut ctx.memory, addr, &out);
        }
    }
    Some(handle)
}

#[cfg(test)]
#[path = "tests_anydepth.rs"]
mod tests_anydepth;

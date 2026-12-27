// SPDX-License-Identifier: Apache-2.0
//! Drawing into bitmaps of any depth. A drawing call that writes 32-bit pixels only draws into a
//! 32-bit stand-in for the bitmap (`on_stand_in`, `through_32`); afterwards the pixels it wrote
//! are stored in the bitmap's own format, a colour becoming a 1-, 4- or 8-bit bitmap's nearest
//! table entry and the top bits of a 16-bit one's fields. Pixels it didn't write keep their
//! bits.

use std::sync::Arc;

use runtime::Context;

use crate::{
    bitmap_format::{Bitmap, MASKS_555},
    gdi32::{self, HBITMAP, HDC, Object},
};

/// The fourth byte of a stand-in's pixel before the call: a pixel that still has it, and its
/// colour, wasn't written.
const UNWRITTEN: u32 = 0x5a;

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

/// Whether a call that writes 32-bit pixels needs a stand-in to draw into `bmp`. A bitmap
/// without pixels has nothing to draw into.
pub(crate) fn needs_stand_in(bmp: &Bitmap) -> bool {
    bmp.pixels != 0 && (bmp.bit_count != 32 || !bmp.palette.is_empty())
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

/// Screen row `y` of `bmp` as stand-in pixels (B, G, R, UNWRITTEN).
fn load_row(memory: &runtime::Memory, bmp: &Bitmap, y: u32, out: &mut [u32]) {
    let Some(line) =
        row_address(bmp, y).and_then(|at| crate::guest::bytes(memory, at, bmp.stride() as usize))
    else {
        return;
    };
    let mut rgba = vec![0u8; out.len().saturating_mul(4)];
    bmp.read_pixels(line, 0, 0, bmp.width, &mut rgba);
    for (o, p) in out.iter_mut().zip(rgba.chunks_exact(4)) {
        if let &[r, g, b, _] = p {
            *o = u32::from_le_bytes([b, g, r, UNWRITTEN as u8]);
        }
    }
}

/// Stores into screen row `y` of `bmp` the pixels of `after` that differ from `before`.
fn store_row(memory: &mut runtime::Memory, bmp: &Bitmap, y: u32, before: &[u32], after: &[u32]) {
    if before == after {
        return;
    }
    let Some(line) = row_address(bmp, y)
        .and_then(|at| crate::guest::bytes_mut(memory, at, bmp.stride() as usize))
    else {
        return;
    };
    // The last colour converted and its pixel: a colour table search is per colour change.
    let mut last: Option<([u8; 3], u32)> = None;
    for (x, (old, new)) in before.iter().zip(after).enumerate() {
        if old == new {
            continue;
        }
        let [b, g, r, _] = new.to_le_bytes();
        let rgb = [r, g, b];
        let pixel = match last {
            Some((c, v)) if c == rgb => v,
            _ => match super::fill::colorref_to_pixel(bmp, rgb) {
                Some(v) => v,
                None => return,
            },
        };
        last = Some((rgb, pixel));
        super::fill::set_px(line, x, bmp.bit_count.into(), pixel);
    }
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
        if x >= self.bmp.width {
            return None;
        }
        let at = row_address(&self.bmp, y)?;
        let line = crate::guest::bytes(memory, at, self.bmp.stride() as usize)?;
        let pixel = super::fill::get_px(line, x as usize, self.bmp.bit_count.into());
        Some(super::fill::pixel_to_colorref(&self.bmp, pixel).to_rgb())
    }

    /// Writes pixel (x, y), counted from the top; nothing outside the bitmap.
    pub(crate) fn put(&mut self, memory: &mut runtime::Memory, x: u32, y: u32, rgb: [u8; 3]) {
        if x >= self.bmp.width {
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

/// Calls `draw` with a 32-bit top-down DIB section holding `real`'s colours, then stores into
/// `real` the pixels `draw` wrote. None, with `draw` not called, when the stand-in can't be made.
pub(crate) fn on_stand_in<R>(
    ctx: &mut Context,
    real: &Arc<Bitmap>,
    draw: impl FnOnce(&mut Context, HBITMAP) -> R,
) -> Option<R> {
    let real = with_table(real);
    let (width, height) = (real.width, real.height);
    let stand_in = Bitmap {
        width,
        height,
        is_bottom_up: false,
        bit_count: 32,
        palette: Box::new([]),
        pixels: 0,
        bgrx: true,
        masks: MASKS_555,
        bitfields: false,
        dib: true,
        foreign_bits: false,
        pitch: None,
    };
    let count = (width as usize).checked_mul(height as usize)?;
    let (handle, pixels) = super::extra::new_dib_section(ctx, stand_in)?;
    let mut before = vec![0u32; count];
    let row_len = (width as usize).max(1);
    for (y, row) in (0u32..).zip(before.chunks_mut(row_len)) {
        load_row(&ctx.memory, &real, y, row);
    }
    let bytes = count.saturating_mul(4);
    if let Some(dst) = crate::guest::bytes_mut(&mut ctx.memory, pixels, bytes) {
        for (d, v) in dst.chunks_exact_mut(4).zip(&before) {
            d.copy_from_slice(&v.to_le_bytes());
        }
    }
    let result = draw(ctx, handle);
    let after: Vec<u32> = crate::guest::bytes(&ctx.memory, pixels, bytes)
        .map(|b| {
            b.chunks_exact(4)
                .filter_map(|p| <[u8; 4]>::try_from(p).ok())
                .map(u32::from_le_bytes)
                .collect()
        })
        .unwrap_or_default();
    for (y, (old, new)) in (0u32..).zip(before.chunks(row_len).zip(after.chunks(row_len))) {
        store_row(&mut ctx.memory, &real, y, old, new);
    }
    gdi32::DeleteObject(ctx, handle);
    Some(result)
}

/// Calls `draw`, which draws on `hdc`, with a stand-in selected into the DC in place of its
/// bitmap, when that bitmap needs one (needs_stand_in). None, with `draw` not called, when it
/// doesn't, for a screen or metafile DC, and for an unknown one: the caller goes on itself.
pub(crate) fn through_32<R>(
    ctx: &mut Context,
    hdc: HDC,
    draw: impl FnOnce(&mut Context) -> R,
) -> Option<R> {
    let (handle, real) = {
        let state = gdi32::lock();
        let dc = state.dcs.get(hdc)?;
        if dc.display || dc.meta.is_some() || !needs_stand_in(&dc.bitmap.1) {
            return None;
        }
        (dc.bitmap.0, dc.bitmap.1.clone())
    };
    on_stand_in(ctx, &real, |ctx, stand_in| {
        {
            let mut state = gdi32::lock();
            let bitmap = match state.objects.get(stand_in) {
                Some(Object::Bitmap(b)) => Some(b.clone()),
                _ => None,
            };
            if let (Some(bitmap), Some(dc)) = (bitmap, state.dcs.get_mut(hdc)) {
                dc.bitmap = (stand_in, bitmap);
            }
        }
        let result = draw(ctx);
        let mut state = gdi32::lock();
        // The bitmap object may have been replaced meanwhile (repoint_window_dcs).
        let bitmap = match state.objects.get(handle) {
            Some(Object::Bitmap(b)) => b.clone(),
            _ => real.clone(),
        };
        if let Some(dc) = state.dcs.get_mut(hdc)
            && dc.bitmap.0 == stand_in
        {
            dc.bitmap = (handle, bitmap);
        }
        result
    })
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

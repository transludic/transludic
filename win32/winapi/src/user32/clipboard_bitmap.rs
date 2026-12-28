// SPDX-License-Identifier: Apache-2.0
//! CF_BITMAP, CF_DIB and CF_DIBV5 made of each other (Microsoft, "Clipboard Formats",
//! "Synthesized Clipboard Formats"). A packed DIB is its header, the three masks of
//! BI_BITFIELDS after a header that has no room for them, the colour table and the bits. A
//! block that doesn't hold all a DIB's header says it does gives nothing; only the block's
//! GlobalSize bytes are read.
// provenance: clean (formats: Microsoft's BITMAPINFOHEADER, BITMAPCOREHEADER, BITMAPV5HEADER)

use std::sync::Arc;

use runtime::Context;

use crate::{
    bitmap_format::{Bitmap, MASKS_555},
    gdi32::{self, COLORREF, Object},
};

const CF_BITMAP: u32 = 2;
const CF_DIB: u32 = 8;
const CF_DIBV5: u32 = 17;

const BI_RGB: u32 = 0;
const BI_BITFIELDS: u32 = 3;
const INFO_SIZE: u32 = 40;
const V5_SIZE: u32 = 124;
const LCS_SRGB: u32 = 0x7352_4742;
const LCS_GM_IMAGES: u32 = 4;

/// What a packed DIB holds.
struct Dib {
    width: u32,
    /// Negative: top-down.
    height: i32,
    bit_count: u16,
    compression: u32,
    /// Red, green, blue and alpha; zero unless given.
    masks: [u32; 4],
    /// biXPelsPerMeter and biYPelsPerMeter.
    resolution: [u32; 2],
    colors_used: u32,
    /// RGBQUADs.
    table: Vec<[u8; 4]>,
    bits: Vec<u8>,
}

fn word(bytes: &[u8], at: usize) -> Option<u16> {
    let b = bytes.get(at..at.checked_add(2)?)?;
    <[u8; 2]>::try_from(b).ok().map(u16::from_le_bytes)
}

fn dword(bytes: &[u8], at: usize) -> Option<u32> {
    let b = bytes.get(at..at.checked_add(4)?)?;
    <[u8; 4]>::try_from(b).ok().map(u32::from_le_bytes)
}

/// The red, green and blue masks at `at`.
fn masks_at(bytes: &[u8], at: usize) -> Option<[u32; 3]> {
    Some([
        dword(bytes, at)?,
        dword(bytes, at.checked_add(4)?)?,
        dword(bytes, at.checked_add(8)?)?,
    ])
}

/// The bytes of an image of `width` x `rows` pixels of `bit_count` bits, rows padded to 4 bytes.
fn image_size(width: u32, rows: u32, bit_count: u16) -> Option<usize> {
    let stride = u64::from(width)
        .checked_mul(u64::from(bit_count))?
        .checked_add(31)?
        .checked_div(32)?
        .checked_mul(4)?;
    usize::try_from(stride.checked_mul(u64::from(rows))?).ok()
}

impl Dib {
    /// The packed DIB at the start of `bytes`.
    fn parse(bytes: &[u8]) -> Option<Dib> {
        let size = dword(bytes, 0)?;
        let core = size == 12;
        if !core && size < INFO_SIZE {
            return None;
        }
        let header = usize::try_from(size).ok()?;
        bytes.get(..header)?;
        let (width, height, bit_count, compression, colors_used, resolution) = if core {
            let (w, h) = (word(bytes, 4)?, word(bytes, 6)?);
            (
                u32::from(w),
                i32::from(h),
                word(bytes, 10)?,
                BI_RGB,
                0,
                [0; 2],
            )
        } else {
            (
                u32::try_from(dword(bytes, 4)? as i32).ok()?,
                dword(bytes, 8)? as i32,
                word(bytes, 14)?,
                dword(bytes, 16)?,
                dword(bytes, 32)?,
                [dword(bytes, 24)?, dword(bytes, 28)?],
            )
        };
        let known = matches!(bit_count, 1 | 4 | 8 | 16 | 24 | 32);
        let bitfields = compression == BI_BITFIELDS && matches!(bit_count, 16 | 32);
        if width == 0 || height == 0 || !known || !(compression == BI_RGB || bitfields) {
            return None;
        }
        let mut masks = [0; 4];
        let mut at = header;
        // A header of 52 bytes or more has the masks in it, at the place where they would
        // follow a shorter one.
        if header >= 52 {
            let [r, g, b] = masks_at(bytes, 40)?;
            let a = if header >= 56 { dword(bytes, 52)? } else { 0 };
            masks = [r, g, b, a];
        } else if bitfields {
            let [r, g, b] = masks_at(bytes, at)?;
            masks = [r, g, b, 0];
            at = at.checked_add(12)?;
        }
        let colors = if bit_count <= 8 {
            let all = 1u32 << bit_count;
            if colors_used == 0 {
                all
            } else {
                colors_used.min(all)
            }
        } else {
            colors_used.min(256)
        };
        let entry = if core { 3 } else { 4 };
        let table_len = usize::try_from(colors).ok()?.checked_mul(entry)?;
        let entries = bytes.get(at..at.checked_add(table_len)?)?;
        let rgbx = |c: &[u8]| match c {
            &[b, g, r, ..] => [b, g, r, 0],
            _ => [0; 4],
        };
        let table = if core {
            entries.chunks_exact(3).map(rgbx).collect()
        } else {
            entries.chunks_exact(4).map(rgbx).collect()
        };
        at = at.checked_add(table_len)?;
        let len = image_size(width, height.unsigned_abs(), bit_count)?;
        let bits = bytes.get(at..at.checked_add(len)?)?.to_vec();
        Some(Dib {
            width,
            height,
            bit_count,
            compression,
            masks,
            resolution,
            // No more than the table that follows the header.
            colors_used: colors_used.min(colors),
            table,
            bits,
        })
    }

    /// The bitmap `handle` as a bottom-up DIB of its own depth.
    fn of_bitmap(ctx: &mut Context, handle: u32) -> Option<Dib> {
        let found: Arc<Bitmap> = match gdi32::lock().objects.get(gdi32::HBITMAP::from_raw(handle)) {
            Some(Object::Bitmap(b)) if b.pixels != 0 => b.clone(),
            _ => return None,
        };
        let bmp = gdi32::anydepth::with_table(&found);
        let bit_count = u16::from(bmp.bit_count);
        let stride = image_size(bmp.width, 1, bit_count)?;
        let len = image_size(bmp.width, bmp.height, bit_count)?;
        let rows = crate::guest::bytes(&ctx.memory, bmp.pixels, bmp.pixels_len())?;
        // Our own surfaces are R, G, B, A.
        let swap = bmp.bit_count == 32 && !bmp.bgrx && !bmp.bitfields;
        let mut bits = vec![0u8; len];
        let row_len = stride.min(bmp.stride() as usize);
        for i in 0..bmp.height as usize {
            let start = i.checked_mul(stride)?;
            let out = bits.get_mut(start..start.checked_add(stride)?)?;
            // Output rows go bottom-up, as a bottom-up bitmap's memory does.
            let memory_row = if bmp.is_bottom_up {
                i
            } else {
                (bmp.height as usize).checked_sub(i)?.checked_sub(1)?
            };
            let from = memory_row.checked_mul(bmp.stride() as usize)?;
            let row = rows.get(from..from.checked_add(row_len)?)?;
            for (to, from) in out.iter_mut().zip(row) {
                *to = *from;
            }
            if swap {
                for p in out.chunks_exact_mut(4) {
                    p.swap(0, 2);
                    if let Some(x) = p.get_mut(3) {
                        *x = 0;
                    }
                }
            }
        }
        let table = if bmp.bit_count <= 8 {
            bmp.palette
                .iter()
                .map(|c| {
                    let [r, g, b] = c.to_rgb();
                    [b, g, r, 0]
                })
                .collect()
        } else {
            Vec::new()
        };
        let [red, green, blue] = if bmp.bitfields { bmp.masks } else { [0; 3] };
        Some(Dib {
            width: bmp.width,
            height: i32::try_from(bmp.height).ok()?,
            bit_count,
            compression: if bmp.bitfields { BI_BITFIELDS } else { BI_RGB },
            masks: [red, green, blue, 0],
            resolution: [0; 2],
            colors_used: 0,
            table,
            bits,
        })
    }

    /// The DIB packed, with a header of `size` bytes: INFO_SIZE or V5_SIZE.
    fn pack(&self, size: u32) -> Option<Vec<u8>> {
        let mut words = vec![
            size,
            self.width,
            self.height as u32,
            u32::from(self.bit_count) << 16 | 1,
            self.compression,
            u32::try_from(self.bits.len()).ok()?,
            self.resolution[0],
            self.resolution[1],
            self.colors_used,
            0,
        ];
        if size == V5_SIZE {
            words.extend(self.masks);
            words.push(LCS_SRGB);
            // The endpoints and gammas, unused for sRGB.
            words.extend([0; 12]);
            // bV5Intent, bV5ProfileData, bV5ProfileSize, bV5Reserved.
            words.extend([LCS_GM_IMAGES, 0, 0, 0]);
        } else if self.compression == BI_BITFIELDS {
            words.extend(self.masks.iter().take(3));
        }
        let mut out: Vec<u8> = words.into_iter().flat_map(u32::to_le_bytes).collect();
        out.extend(self.table.iter().flatten());
        out.extend_from_slice(&self.bits);
        Some(out)
    }

    /// A device bitmap of the DIB's picture.
    fn device_bitmap(&self, ctx: &mut Context) -> Option<u32> {
        let mut palette: Vec<COLORREF> = self
            .table
            .iter()
            .map(|&[b, g, r, _]| COLORREF::from_rgb(r, g, b))
            .collect();
        if self.bit_count <= 8 {
            palette.resize(1 << self.bit_count, COLORREF::default());
        } else {
            palette.clear();
        }
        let bitfields = self.compression == BI_BITFIELDS;
        let [red, green, blue, _] = self.masks;
        let height = self.height.unsigned_abs();
        let source = Bitmap {
            width: self.width,
            height,
            is_bottom_up: self.height > 0,
            bit_count: u8::try_from(self.bit_count).ok()?,
            palette: palette.into_boxed_slice(),
            pixels: 0,
            bgrx: true,
            masks: if bitfields {
                [red, green, blue]
            } else {
                MASKS_555
            },
            bitfields,
            dib: true,
            foreign_bits: false,
            pitch: None,
        };
        gdi32::anydepth::device_bitmap(ctx, &source, &self.bits, self.width, height, 32)
            .map(|h| h.to_raw())
    }
}

/// Whether `format` is one of the three.
pub(super) fn is_bitmap_format(format: u32) -> bool {
    matches!(format, CF_BITMAP | CF_DIB | CF_DIBV5)
}

/// New data in `to`, made of the data `handle` of format `from`: a bitmap for CF_BITMAP, else
/// the bytes of a global block. `block` is the bytes of `handle`'s block when it is one. None
/// where there is nothing whole to make it of.
pub(super) fn convert(
    ctx: &mut Context,
    from: u32,
    handle: u32,
    block: Option<&[u8]>,
    to: u32,
) -> Option<Made> {
    let dib = if from == CF_BITMAP {
        Dib::of_bitmap(ctx, handle)?
    } else {
        Dib::parse(block?)?
    };
    match to {
        CF_BITMAP => dib.device_bitmap(ctx).map(Made::Bitmap),
        CF_DIB => dib.pack(INFO_SIZE).map(Made::Bytes),
        _ => dib.pack(V5_SIZE).map(Made::Bytes),
    }
}

/// What `convert` made.
pub(super) enum Made {
    Bitmap(u32),
    /// For a global block.
    Bytes(Vec<u8>),
}

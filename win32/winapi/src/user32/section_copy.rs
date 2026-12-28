// SPDX-License-Identifier: Apache-2.0
//! CopyImage as exported: cursoricon.rs's, except that a DIB section copied without
//! LR_CREATEDIBSECTION is made a device bitmap: of the screen's depth, or of 1 bit for a 1-bit
//! section of black and white (testdata/draw_more.wine.txt and
//! ../gdi32/testdata/blit_sinks.wine.txt, copy rows). mod.rs exports this name in place of its.
//! A copy of another size takes the nearest pixel: Microsoft's CopyImage page
//! (learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-copyimage) says the bits are
//! stretched and names no method, so that one is this project's choice.
// provenance: clean (expected behaviour: the recordings; flags: Microsoft's CopyImage page)

use std::sync::Arc;

use runtime::Context;

use crate::{
    bitmap_format::Bitmap,
    gdi32::{self, Object},
};

const IMAGE_BITMAP: u32 = 0;
const LR_MONOCHROME: u32 = 0x1;
const LR_COPYRETURNORG: u32 = 0x4;
const LR_COPYDELETEORG: u32 = 0x8;
const LR_CREATEDIBSECTION: u32 = 0x2000;

// Microsoft: "CopyImage function"; Wine: its recorded behaviour (gdi32/testdata/blit_sinks.wine.txt)
#[win32_derive::dllexport(nolock)]
pub fn CopyImage(
    ctx: &mut Context,
    hImage: u32,
    uType: u32,
    cxDesired: i32,
    cyDesired: i32,
    fuFlags: u32,
) -> u32 {
    if uType == IMAGE_BITMAP
        && fuFlags & (LR_MONOCHROME | LR_CREATEDIBSECTION) == 0
        && let Some(copy) = device_copy(ctx, hImage, cxDesired, cyDesired, fuFlags)
    {
        return copy;
    }
    super::cursoricon::CopyImage(ctx, hImage, uType, cxDesired, cyDesired, fuFlags)
}

/// A device bitmap with the picture of the DIB section `image`, sampled to the size asked (0:
/// the section's). None for what isn't a DIB section with bits, a negative size, a bitmap that
/// can't be made, and LR_COPYRETURNORG for a section of the screen's 32 bits at its own size.
fn device_copy(ctx: &mut Context, image: u32, cx: i32, cy: i32, flags: u32) -> Option<u32> {
    let handle = gdi32::HBITMAP::from_raw(image);
    let source: Arc<Bitmap> = match gdi32::lock().objects.get(handle) {
        Some(Object::Bitmap(b)) if b.dib && !b.foreign_bits && b.pixels != 0 => b.clone(),
        _ => return None,
    };
    let source = gdi32::anydepth::with_table(&source);
    let size = |asked: i32, own: u32| match u32::try_from(asked) {
        Ok(0) => Some(own),
        Ok(n) => Some(n),
        Err(_) => None,
    };
    let (width, height) = (size(cx, source.width)?, size(cy, source.height)?);
    if flags & LR_COPYRETURNORG != 0
        && source.bit_count == 32
        && (width, height) == (source.width, source.height)
    {
        return None;
    }
    let rows = crate::guest::bytes(&ctx.memory, source.pixels, source.pixels_len())?.to_vec();
    let depth = if black_and_white(&source) { 1 } else { 32 };
    let copy = gdi32::anydepth::device_bitmap(ctx, &source, &rows, width, height, depth)?;
    if flags & LR_COPYDELETEORG != 0 {
        gdi32::DeleteObject(ctx, handle);
    }
    Some(copy.to_raw())
}

/// Whether `bmp` is 1-bit and its two colours are black and white, in either order.
fn black_and_white(bmp: &Bitmap) -> bool {
    let colour = |i: usize| bmp.palette.get(i).map(|c| c.to_rgb());
    let (black, white) = (Some([0; 3]), Some([0xff; 3]));
    let two = (colour(0), colour(1));
    bmp.bit_count == 1 && (two == (black, white) || two == (white, black))
}

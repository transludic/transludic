// SPDX-License-Identifier: Apache-2.0
//! DrawIconEx and CopyImage as exported: extra.rs's and cursoricon.rs's, with DrawIconEx drawing
//! through gdi32's 32-bit stand-in into other depths, and CopyImage of a DIB section without
//! LR_CREATEDIBSECTION made a device bitmap of the screen's depth
//! (gdi32/testdata/blit_sinks.wine.txt, copyimage rows). mod.rs exports these names in place of
//! theirs.
// provenance: clean (expected behaviour: the recording; flags: Microsoft's CopyImage page)

use std::sync::Arc;

use runtime::Context;

use crate::{
    bitmap_format::Bitmap,
    gdi32::{self, HDC, Object},
};

const IMAGE_BITMAP: u32 = 0;
const LR_MONOCHROME: u32 = 0x1;
const LR_COPYRETURNORG: u32 = 0x4;
const LR_COPYDELETEORG: u32 = 0x8;
const LR_CREATEDIBSECTION: u32 = 0x2000;

#[win32_derive::dllexport(nolock)]
pub fn DrawIconEx(
    ctx: &mut Context,
    hdc: HDC,
    xLeft: i32,
    yTop: i32,
    hIcon: u32,
    cxWidth: i32,
    cyWidth: i32,
    _istepIfAniCur: u32,
    hbrFlickerFreeDraw: u32,
    diFlags: u32,
) -> bool {
    let mut draw = |ctx: &mut Context| {
        super::extra::DrawIconEx(
            ctx,
            hdc,
            xLeft,
            yTop,
            hIcon,
            cxWidth,
            cyWidth,
            _istepIfAniCur,
            hbrFlickerFreeDraw,
            diFlags,
        )
    };
    if let Some(done) = gdi32::anydepth::through_32(ctx, hdc, &mut draw) {
        return done;
    }
    draw(ctx)
}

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

/// A 32-bit device bitmap with the picture of the DIB section `image`, sampled to the size
/// asked (0: the section's). None for what isn't a DIB section with bits, a negative size, a
/// bitmap that can't be made, and LR_COPYRETURNORG at the section's own size.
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
    if flags & LR_COPYRETURNORG != 0 && (width, height) == (source.width, source.height) {
        return None;
    }
    let rows = crate::guest::bytes(&ctx.memory, source.pixels, source.pixels_len())?.to_vec();
    let copy = gdi32::anydepth::device_bitmap(ctx, &source, &rows, width, height)?;
    if flags & LR_COPYDELETEORG != 0 {
        gdi32::DeleteObject(ctx, handle);
    }
    Some(copy.to_raw())
}

// SPDX-License-Identifier: Apache-2.0
//! SetDIBits and SetDIBitsToDevice as exported: bitmap.rs's, which write 32- and 1-bit bitmaps,
//! drawing through anydepth.rs's stand-in into the other depths. mod.rs exports these names in
//! place of bitmap.rs's.
// provenance: clean (no outside source)

use std::sync::Arc;

use runtime::Context;

use crate::{
    Ptr,
    bitmap_format::Bitmap,
    gdi32::{self, HDC, Object},
};

/// Whether bitmap.rs's calls need a stand-in for `bmp`: a 1-bit one they write themselves (its
/// DIB_PAL_INDICES images are copied index for index).
fn needs_stand_in(bmp: &Bitmap) -> bool {
    bmp.bit_count != 1 && super::anydepth::needs_stand_in(bmp)
}

#[win32_derive::dllexport(nolock)]
pub fn SetDIBitsToDevice(
    ctx: &mut Context,
    hdc: HDC,
    xDest: u32,
    yDest: u32,
    w: u32,
    h: u32,
    xSrc: u32,
    ySrc: u32,
    StartScan: u32,
    cLines: u32,
    lpvBits: Ptr<u8>,
    lpbmi: Ptr<u8>, /* BITMAPINFO */
    ColorUse: u32,  /* DIB_USAGE */
) -> u32 {
    let mut draw = |ctx: &mut Context| {
        super::bitmap::SetDIBitsToDevice(
            ctx,
            hdc,
            xDest,
            yDest,
            w,
            h,
            xSrc,
            ySrc,
            StartScan,
            cLines,
            Ptr::new(lpvBits.addr),
            Ptr::new(lpbmi.addr),
            ColorUse,
        )
    };
    let stand_in = gdi32::lock()
        .dcs
        .get(hdc)
        .is_some_and(|dc| needs_stand_in(&dc.bitmap.1));
    if stand_in && let Some(lines) = super::anydepth::through_32(ctx, hdc, &mut draw) {
        return lines;
    }
    draw(ctx)
}

#[win32_derive::dllexport(nolock)]
pub fn SetDIBits(
    ctx: &mut Context,
    hdc: HDC,
    hbm: gdi32::HBITMAP,
    StartScan: u32,
    cLines: u32,
    lpvBits: Ptr<u8>,
    lpbmi: Ptr<u8>, /* BITMAPINFO */
    ColorUse: u32,  /* DIB_USAGE */
) -> u32 {
    let mut draw = |ctx: &mut Context, into: gdi32::HBITMAP| {
        super::bitmap::SetDIBits(
            ctx,
            hdc,
            into,
            StartScan,
            cLines,
            Ptr::new(lpvBits.addr),
            Ptr::new(lpbmi.addr),
            ColorUse,
        )
    };
    let real: Option<Arc<Bitmap>> = match gdi32::lock().objects.get(hbm) {
        Some(Object::Bitmap(b)) if needs_stand_in(b) => Some(b.clone()),
        _ => None,
    };
    if let Some(real) = real
        && let Some(lines) = super::anydepth::on_stand_in(ctx, &real, &mut draw)
    {
        return lines;
    }
    draw(ctx, hbm)
}

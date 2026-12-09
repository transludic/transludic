// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)
use std::sync::Arc;

use runtime::Context;

pub use crate::bitmap_format::Bitmap;
use crate::{
    HANDLE, Ptr,
    gdi32::{self, HDC, Object, State},
    kernel32,
};

impl State {
    pub fn new_bitmap_handle(&mut self, bitmap: Bitmap) -> (HBITMAP, Arc<Bitmap>) {
        let bitmap = Arc::new(bitmap);
        let hbitmap = self.objects.add(Object::Bitmap(bitmap.clone()));
        (hbitmap, bitmap)
    }
}

#[win32_derive::dllexport]
pub fn BitBlt(
    ctx: &mut Context,
    hdc: HDC,
    x: i32,
    y: i32,
    cx: i32,
    cy: i32,
    hdcSrc: HDC,
    x1: i32,
    y1: i32,
    rop: u32, /* ROP_CODE */
) -> bool {
    StretchBlt(ctx, hdc, x, y, cx, cy, hdcSrc, x1, y1, cx, cy, rop)
}

#[win32_derive::dllexport]
pub fn StretchBlt(
    ctx: &mut Context,
    hdcDest: HDC,
    xDest: i32,
    yDest: i32,
    wDest: i32,
    hDest: i32,
    hdcSrc: HDC,
    xSrc: i32,
    ySrc: i32,
    wSrc: i32,
    hSrc: i32,
    rop: u32, /* ROP_CODE */
) -> bool {
    let state = gdi32::lock();
    // Wine: dlls/gdi32/painting.c StretchBlt / win32u bitblt.c NtGdiStretchBlt: an unknown DC
    // is FALSE.
    let (Some(dc_src), Some(dc_dst)) = (state.dcs.get(hdcSrc), state.dcs.get(hdcDest)) else {
        return false;
    };
    let bmp_src = &dc_src.bitmap.1;
    let bmp_dst = &dc_dst.bitmap.1;
    // What is drawn: SRCCOPY, unstretched, into a 32-bit top-down bitmap, both rectangles
    // inside their bitmaps. Anything else draws nothing (faked): Wine does it all.
    let inside = |x: i32, y: i32, w: i32, h: i32, bmp: &Bitmap| {
        x >= 0
            && y >= 0
            && w >= 0
            && h >= 0
            && (x as i64).saturating_add(w as i64) <= bmp.width as i64
            && (y as i64).saturating_add(h as i64) <= bmp.height as i64
    };
    if rop != 0xcc0020
        || wDest != wSrc
        || hDest != hSrc
        || !bmp_dst.is_simple()
        || !inside(xDest, yDest, wDest, hDest, bmp_dst)
        || !inside(xSrc, ySrc, wSrc, hSrc, bmp_src)
    {
        crate::faked::faked!(
            "gdi32",
            "StretchBlt/BitBlt other than an unstretched SRCCOPY inside 32-bit top-down bitmaps: nothing drawn"
        );
        return true;
    }

    // The source is copied first: it may be the destination bitmap itself (a blit within one
    // DC, or two DCs holding the same bitmap).
    let pixels_src = ctx
        .memory
        .bytes
        .get(bmp_src.pixels_range())
        .unwrap_or_default()
        .to_vec();
    let (bmp_src, bmp_dst) = (bmp_src.clone(), bmp_dst.clone());
    drop(state);
    let Some(pixels_dst) = ctx.memory.bytes.get_mut(bmp_dst.pixels_range()) else {
        return false;
    };
    // The rectangles are inside both bitmaps (checked above), so these don't wrap.
    let (x_src, y_src, x_dst, y_dst) = (xSrc as u32, ySrc as u32, xDest as u32, yDest as u32);
    let (w, h) = (wSrc as u32, hSrc as u32);
    let stride = bmp_dst.stride() as usize;
    for y in 0..h {
        let at = (y_dst.saturating_add(y) as usize)
            .saturating_mul(stride)
            .saturating_add((x_dst as usize).saturating_mul(4));
        let Some(dst) = pixels_dst
            .get_mut(at..)
            .and_then(|d| d.get_mut(..(w as usize).saturating_mul(4)))
        else {
            break;
        };
        let row = y_src.saturating_add(y);
        // A bottom-up source stores its last row first: its row index counts from the bitmap's
        // height (it counted from the rectangle's).
        let row = if bmp_src.is_bottom_up {
            bmp_src.height.saturating_sub(row).saturating_sub(1)
        } else {
            row
        };
        bmp_src.read_pixels(&pixels_src, row, x_src, x_src.saturating_add(w), dst);
    }

    true
}

pub type HBITMAP = HANDLE;

#[win32_derive::dllexport]
pub fn CreateCompatibleBitmap(ctx: &mut Context, _hdc: HDC, cx: i32, cy: i32) -> HBITMAP {
    let w = cx as u32;
    let h = cy as u32;
    let pixels = kernel32::lock()
        .process_heap
        .alloc(&mut ctx.memory, w * h * 4);
    let bitmap = Bitmap::new_simple(w, h, pixels);
    gdi32::lock().new_bitmap_handle(bitmap).0
}

#[win32_derive::dllexport]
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
    // Wine: dlls/win32u/dib.c NtGdiSetDIBitsToDeviceInternal: NULL bits or info, or an unknown
    // DC, is 0; else the scan lines set.
    if lpvBits.addr == 0 || lpbmi.addr == 0 {
        return 0;
    }
    let header_size = ctx.memory.read::<u32>(lpbmi.addr);
    if header_size != 12 && header_size < 40 {
        return 0;
    }
    // A BITMAPINFO Wine refuses, or one past the end of memory: 0 lines.
    let Some((bmp_src, _)) = ctx
        .memory
        .bytes
        .get(lpbmi.addr as usize..)
        .and_then(Bitmap::parse)
    else {
        return 0;
    };
    let state = gdi32::lock();
    let Some(dc_dst) = state.dcs.get(hdc) else {
        return 0;
    };
    let bmp_dst = dc_dst.bitmap.1.clone();
    drop(state);
    // What is drawn: all of a DIB_RGB_COLORS image from scan 0, rows inside both bitmaps,
    // into a 32-bit top-down bitmap. Anything else draws nothing (faked): Wine does it all.
    let inside = |x: u32, y: u32, w: u32, h: u32, bw: u32, bh: u32| {
        x.checked_add(w).is_some_and(|e| e <= bw) && y.checked_add(h).is_some_and(|e| e <= bh)
    };
    if StartScan != 0
        || ColorUse != 0
        || cLines != h
        || !bmp_dst.is_simple()
        || !inside(xDest, yDest, w, h, bmp_dst.width, bmp_dst.height)
        || !inside(xSrc, ySrc, w, h, bmp_src.width, bmp_src.height)
    {
        crate::faked::faked!(
            "gdi32",
            "SetDIBitsToDevice other than a whole DIB_RGB_COLORS image into a 32-bit top-down bitmap: nothing drawn"
        );
        return cLines;
    }
    let src_len = (bmp_src.height as usize).saturating_mul(bmp_src.stride() as usize);
    let Some(pixels_src) =
        crate::guest::bytes(&ctx.memory, lpvBits.addr, src_len).map(<[u8]>::to_vec)
    else {
        return 0;
    };
    let Some(pixels_dst) = ctx.memory.bytes.get_mut(bmp_dst.pixels_range()) else {
        return 0;
    };
    let stride = bmp_dst.stride() as usize;
    for y in 0..h {
        let at = (yDest.saturating_add(y) as usize)
            .saturating_mul(stride)
            .saturating_add((xDest as usize).saturating_mul(4));
        let Some(dst) = pixels_dst
            .get_mut(at..)
            .and_then(|d| d.get_mut(..(w as usize).saturating_mul(4)))
        else {
            break;
        };
        let row = ySrc.saturating_add(y);
        let row = if bmp_src.is_bottom_up {
            bmp_src.height.saturating_sub(row).saturating_sub(1)
        } else {
            row
        };
        bmp_src.read_pixels(&pixels_src, row, xSrc, xSrc.saturating_add(w), dst);
    }
    cLines
}

//! A bitmap's bits as GetBitmapBits and SetBitmapBits see them: rows top-down, each
//! get_bitmap_stride bytes (2-byte aligned), whatever the bitmap keeps (4-byte rows, bottom-up
//! for a bottom-up DIB, R, G, B, A for our 32-bit device bitmaps). And the colours a 1-bit
//! bitmap without a colour table is blitted with. Issue 1483.
// provenance-default: wine-informed dlls/win32u/bitmap.c NtGdiGetBitmapBits, NtGdiSetBitmapBits, dlls/win32u/bitblt.c get_mono_dc_colors

use std::sync::Arc;

use runtime::Context;

use crate::{
    bitmap_format::Bitmap,
    gdi32::{self, COLORREF, HBITMAP, Object},
};

/// Wine: dlls/win32u/ntgdi_private.h get_bitmap_stride, ((width * bpp + 15) >> 3) & ~1.
pub(crate) fn bitmap_stride(width: u32, bpp: u8) -> u32 {
    (width.saturating_mul(u32::from(bpp)).saturating_add(15) >> 3) & !1
}

fn bitmap_of_pinned(hbm: HBITMAP) -> Option<(Arc<Bitmap>, gdi32::PixelPin)> {
    let mut state = gdi32::lock();
    let bmp = match state.objects.get(hbm) {
        Some(Object::Bitmap(b)) => b.clone(),
        _ => return None,
    };
    let pin = state.pin_pixels(&[bmp.pixels]);
    Some((bmp, pin))
}

/// Our own 32-bit surfaces keep R, G, B, A; Windows' bits are B, G, R, X.
fn is_rgba(bmp: &Bitmap) -> bool {
    bmp.bit_count == 32 && !bmp.bgrx && !bmp.bitfields
}

/// The guest address of top-down row `y`'s first byte.
fn row_addr(bmp: &Bitmap, y: u32) -> Option<u32> {
    if bmp.pixels == 0 {
        // A new memory DC's 1x1 default bitmap and screen bitmaps have no pixels: never read or
        // write through guest address 0.
        crate::faked::faked!(
            "gdi32",
            "GetBitmapBits/SetBitmapBits of a bitmap without pixels (a new memory DC's 1x1 default): no bits moved"
        );
        return None;
    }
    let stored = if bmp.is_bottom_up {
        bmp.height.checked_sub(y)?.checked_sub(1)?
    } else {
        y
    };
    bmp.pixels.checked_add(stored.checked_mul(bmp.stride())?)
}

/// Swaps bytes 0 and 2 of each whole 4-byte pixel, RGBA to and from BGRA; the fourth byte is
/// kept (Wine's NtGdiGetBitmapBits/NtGdiSetBitmapBits copy the bits raw, alpha included).
fn swap_rb(px: &mut [u8]) {
    for p in px.chunks_exact_mut(4) {
        if let [a, _, c, _] = p {
            std::mem::swap(a, c);
        }
    }
}

/// Wine: dlls/win32u/bitmap.c NtGdiGetBitmapBits: an unknown bitmap is 0; NULL bits ask for
/// the size (stride * height); otherwise `count` bytes (the whole bitmap when it is negative
/// or more) of top-down rows, and that count returned.
#[win32_derive::dllexport(nolock)]
pub fn GetBitmapBits(ctx: &mut Context, hbit: HBITMAP, cb: i32, lpvBits: u32) -> i32 {
    let Some((bmp, pin)) = bitmap_of_pinned(hbit) else {
        return 0;
    };
    let stride = bitmap_stride(bmp.width, bmp.bit_count);
    let max =
        i32::try_from(u64::from(stride).saturating_mul(u64::from(bmp.height))).unwrap_or(i32::MAX);
    if lpvBits == 0 {
        return max;
    }
    let count = if cb < 0 || cb > max { max } else { cb };
    let mut left = count.unsigned_abs();
    let mut out = Vec::with_capacity(left as usize);
    let mut y = 0;
    while left > 0 && stride > 0 {
        let n = left.min(stride);
        let mut row = row_addr(&bmp, y)
            .and_then(|at| crate::guest::bytes(&ctx.memory, at, n as usize))
            .map(<[u8]>::to_vec)
            .unwrap_or_else(|| vec![0; n as usize]);
        if is_rgba(&bmp) {
            swap_rb(&mut row);
        }
        out.extend_from_slice(&row);
        left = left.saturating_sub(n);
        y = y.saturating_add(1);
    }
    if !crate::guest::write_bytes(&mut ctx.memory, lpvBits, &out) {
        crate::guest::bad_pointer("GetBitmapBits", lpvBits);
        pin.release(ctx);
        return 0;
    }
    pin.release(ctx);
    count
}

/// Wine: dlls/win32u/bitmap.c NtGdiSetBitmapBits: NULL bits or an unknown bitmap is 0; a
/// negative count is its magnitude, more than the bitmap holds is the bitmap; rows top-down,
/// a partial last row only its whole pixels (the clip region Wine builds for it). The count is
/// returned.
#[win32_derive::dllexport(nolock)]
pub fn SetBitmapBits(ctx: &mut Context, hbm: HBITMAP, cb: i32, pvBits: u32) -> i32 {
    set_bitmap_bits(ctx, hbm, cb, pvBits)
}

pub(crate) fn set_bitmap_bits(ctx: &mut Context, hbm: HBITMAP, cb: i32, bits: u32) -> i32 {
    if bits == 0 {
        return 0;
    }
    let Some((bmp, pin)) = bitmap_of_pinned(hbm) else {
        return 0;
    };
    let stride = bitmap_stride(bmp.width, bmp.bit_count);
    let max = u64::from(stride).saturating_mul(u64::from(bmp.height));
    let count = u32::try_from(u64::from(cb.unsigned_abs()).min(max)).unwrap_or(0);
    let Some(src) = crate::guest::bytes(&ctx.memory, bits, count as usize).map(<[u8]>::to_vec)
    else {
        crate::guest::bad_pointer("SetBitmapBits", bits);
        return 0;
    };
    let bpp = u32::from(bmp.bit_count).max(1);
    let step = stride.max(1) as usize;
    let rows = (0u32..).map_while(|y| {
        let at = (y as usize).checked_mul(step)?;
        src.get(at..at.saturating_add(step).min(src.len()))
            .filter(|r| !r.is_empty())
            .map(|r| (y, r))
    });
    for (y, row) in rows {
        // A partial row: only the bytes of its whole pixels (whole bytes of them below 8 bits).
        let n = if row.len() == stride as usize {
            row.len()
        } else {
            let pixels = (row.len() as u32)
                .saturating_mul(8)
                .checked_div(bpp)
                .unwrap_or(0);
            (pixels.saturating_mul(bpp) >> 3) as usize
        };
        let mut row = row.get(..n).unwrap_or_default().to_vec();
        if is_rgba(&bmp) {
            swap_rb(&mut row);
        }
        if let Some(at) = row_addr(&bmp, y) {
            crate::guest::write_bytes(&mut ctx.memory, at, &row);
        }
    }
    pin.release(ctx);
    count as i32
}

/// A 1-bit device bitmap without a colour table of its own (Wine's DDBs have none): as Wine's
/// LoadBitmap makes one (user32 cursoricon.c is_dib_monochrome: a black-then-white table;
/// another 1-bit resource becomes a colour bitmap): CreateBitmap's default table, a resource's
/// black and white one, or none.
pub(crate) fn is_mono_ddb(bmp: &Bitmap) -> bool {
    bmp.bit_count == 1
        && !bmp.dib
        && match &*bmp.palette {
            [] => true,
            [black, white] => black.to_rgb() == [0; 3] && white.to_rgb() == [0xff; 3],
            _ => false,
        }
}

/// The bitmap a blit reads from `src`: a 1-bit device bitmap (not a DIB section) takes the
/// destination DC's text (0 bits) and background (1 bits) colours. Wine: dlls/win32u/bitblt.c
/// nulldrv_StretchBlt with get_mono_dc_colors (PALETTEINDEX and DIBINDEX colours are taken as
/// RGB here).
pub(crate) fn blit_source(src: Arc<Bitmap>, text: u32, bk: u32) -> Arc<Bitmap> {
    if !is_mono_ddb(&src) {
        return src;
    }
    let rgb = |c: u32| {
        let [r, g, b, _] = c.to_le_bytes();
        COLORREF::from_rgb(r, g, b)
    };
    Arc::new(Bitmap {
        width: src.width,
        height: src.height,
        is_bottom_up: src.is_bottom_up,
        bit_count: src.bit_count,
        palette: Box::new([rgb(text), rgb(bk)]),
        pixels: src.pixels,
        bgrx: src.bgrx,
        masks: src.masks,
        bitfields: src.bitfields,
        dib: src.dib,
        foreign_bits: src.foreign_bits,
        pitch: src.pitch,
    })
}

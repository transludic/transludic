//! msimg32.dll: TransparentBlt (Wine forwards it to gdi32's GdiTransparentBlt), on winapi's
//! GDI: memory DCs over bitmaps in guest memory.
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

use runtime::Context;

use crate::gdi32::{self, HDC};

/// The stored row of image row `y` (bottom-up bitmaps store the last row first).
fn row_index(bmp: &gdi32::Bitmap, y: u32) -> u32 {
    if bmp.is_bottom_up {
        bmp.height.saturating_sub(1).saturating_sub(y)
    } else {
        y
    }
}

/// TransparentBlt: copy hdcSrc's rectangle onto hdcDest's, stretched to the destination size
/// (nearest pixel, as COLORONCOLOR), leaving out the source pixels of colour crTransparent.
// Wine: dlls/msimg32/msimg32.spec (TransparentBlt forwards to gdi32.GdiTransparentBlt), dlls/
// gdi32/dc.c GdiTransparentBlt -> dlls/win32u/bitblt.c NtGdiTransparentBlt (a negative width
// or height: FALSE, "Cannot mirror"; no source DC: FALSE; the source stretched into a work
// bitmap of the destination's format with COLORONCOLOR, a mask of the pixels equal to
// crTransparent, then only the others reach the destination)
#[win32_derive::dllexport]
pub fn TransparentBlt(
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
    crTransparent: u32,
) -> bool {
    if wDest < 0 || hDest < 0 || wSrc < 0 || hSrc < 0 {
        return false;
    }
    let state = gdi32::lock();
    let (Some(src), Some(dst)) = (state.dcs.get(hdcSrc), state.dcs.get(hdcDest)) else {
        return false;
    };
    let src = src.bitmap().clone();
    let dst = dst.bitmap().clone();
    drop(state);
    if dst.bit_count != 32 {
        // winapi's GDI draws into 32-bit bitmaps only (the window surface and the DIBs games
        // select); Wine would convert into any format. Refused, not silently skipped.
        crate::faked::faked!(
            "msimg32",
            "TransparentBlt to a destination bitmap that isn't 32-bit: refused (FALSE); Wine converts to any format"
        );
        return false;
    }
    if wDest == 0 || hDest == 0 || wSrc == 0 || hSrc == 0 {
        return true;
    }
    blit(
        ctx,
        &src,
        &dst,
        [xDest, yDest, wDest, hDest],
        [xSrc, ySrc, wSrc, hSrc],
        crTransparent,
    );
    true
}

/// The destination rectangle (x, y, w, h), clipped to the destination bitmap: the range of
/// columns or rows it covers there (empty if none).
fn clip(at: i32, len: i32, size: u32) -> std::ops::Range<i64> {
    let lo = i64::from(at).max(0);
    let hi = i64::from(at)
        .saturating_add(i64::from(len))
        .min(i64::from(size));
    lo..hi.max(lo)
}

/// The source coordinate (absolute) that destination offset `d` (0..dst_len) samples: nearest,
/// as COLORONCOLOR. `dst_len` > 0.
fn sample(src_at: i32, src_len: i32, d: i64, dst_len: i32) -> i64 {
    let scaled = d
        .saturating_mul(i64::from(src_len))
        .checked_div(i64::from(dst_len))
        .unwrap_or(0);
    i64::from(src_at).saturating_add(scaled)
}

/// TransparentBlt's copy, once the arguments are checked: every iteration is a pixel inside
/// the destination bitmap (clipped first), and every source read inside the source's.
fn blit(
    ctx: &mut Context,
    src: &gdi32::Bitmap,
    dst: &gdi32::Bitmap,
    [xd, yd, wd, hd]: [i32; 4],
    [xs, ys, ws, hs]: [i32; 4],
    cr: u32,
) {
    let key = cr & 0x00ff_ffff;
    let cols = clip(xd, wd, dst.width);
    let rows = clip(yd, hd, dst.height);
    if cols.is_empty() {
        return;
    }
    // The source columns the clipped destination columns sample (monotonic in x), clipped to
    // the source bitmap: one row of them is read at a time.
    let first = sample(xs, ws, cols.start.saturating_sub(i64::from(xd)), wd).max(0);
    let last = sample(
        xs,
        ws,
        cols.end.saturating_sub(1).saturating_sub(i64::from(xd)),
        wd,
    )
    .min(i64::from(src.width).saturating_sub(1));
    if last < first {
        return;
    }
    let (Ok(sx0), Ok(sx1)) = (u32::try_from(first), u32::try_from(last.saturating_add(1))) else {
        return;
    };
    let span = usize::try_from(sx1.saturating_sub(sx0)).unwrap_or(0);
    let mut row = vec![0u8; span.saturating_mul(4)];
    let dst_stride = u64::from(dst.stride());
    for y in rows {
        let sy = sample(ys, hs, y.saturating_sub(i64::from(yd)), hd);
        let Ok(sy) = u32::try_from(sy) else { continue };
        if sy >= src.height {
            continue;
        }
        let Some(src_pixels) = crate::guest::bytes(&ctx.memory, src.pixels, src.pixels_len())
        else {
            return;
        };
        src.read_pixels(src_pixels, row_index(src, sy), sx0, sx1, &mut row);
        let Ok(dy) = u32::try_from(y) else { continue };
        let row_at = u64::from(row_index(dst, dy)).saturating_mul(dst_stride);
        for x in cols.clone() {
            let sx = sample(xs, ws, x.saturating_sub(i64::from(xd)), wd);
            let Some(i) = sx
                .checked_sub(first)
                .and_then(|i| usize::try_from(i).ok())
                .and_then(|i| i.checked_mul(4))
            else {
                continue;
            };
            let Some(&[r, g, b, _]) = row.get(i..i.saturating_add(4)) else {
                continue;
            };
            if u32::from_le_bytes([r, g, b, 0]) == key {
                continue;
            }
            let px = if dst.bgrx {
                [b, g, r, 0]
            } else {
                [r, g, b, 0xff]
            };
            let Ok(x) = u64::try_from(x) else { continue };
            let at = u64::from(dst.pixels)
                .saturating_add(row_at)
                .saturating_add(x.saturating_mul(4));
            if let Ok(at) = u32::try_from(at) {
                crate::guest::write_bytes(&mut ctx.memory, at, &px);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gdi32::Bitmap;

    /// A memory DC over a simple (RGBA, top-down) w x h bitmap at `at`.
    fn dc(at: u32, w: u32, h: u32) -> HDC {
        gdi32::lock().new_memory_dc(Bitmap::new_simple(w, h, at))
    }

    /// Pixel (x, y) of a top-down 32-bit bitmap of width `w` at `at`.
    fn px(ctx: &Context, at: u32, w: u32, x: u32, y: u32) -> [u8; 4] {
        let i = y.wrapping_mul(w).wrapping_add(x).wrapping_mul(4);
        ctx.memory.read::<[u8; 4]>(at.wrapping_add(i))
    }

    const MAGENTA: u32 = 0x00ff_00ff; // COLORREF RGB(255, 0, 255)

    /// Source: red, magenta (the key) / green, blue, as RGBA.
    fn source(ctx: &mut Context, at: u32) -> HDC {
        let pixels: Vec<u8> = [
            [255, 0, 0, 255],
            [255, 0, 255, 255],
            [0, 255, 0, 255],
            [0, 0, 255, 255],
        ]
        .concat();
        crate::guest::write_bytes(&mut ctx.memory, at, &pixels);
        dc(at, 2, 2)
    }

    /// The key colour is left out, the rest copied; a stretch doubles pixels; clipped at the
    /// destination's edge; a negative size or an unknown DC is FALSE (Wine: "Cannot mirror").
    #[test]
    fn transparent_blt() {
        crate::test_util::in_own_process(concat!(module_path!(), "::transparent_blt"), || {
            let mut ctx = crate::test_util::context();
            let dst_at = 0x4000;
            let src = source(&mut ctx, 0x2000);
            let dst = dc(dst_at, 4, 4);
            crate::guest::write_bytes(&mut ctx.memory, dst_at, &[7; 64]);
            assert!(TransparentBlt(
                &mut ctx, dst, 1, 1, 2, 2, src, 0, 0, 2, 2, MAGENTA
            ));
            assert_eq!(px(&ctx, dst_at, 4, 1, 1), [255, 0, 0, 255]);
            assert_eq!(px(&ctx, dst_at, 4, 2, 1), [7; 4], "key colour left out");
            assert_eq!(px(&ctx, dst_at, 4, 1, 2), [0, 255, 0, 255]);
            assert_eq!(px(&ctx, dst_at, 4, 2, 2), [0, 0, 255, 255]);
            assert_eq!(px(&ctx, dst_at, 4, 0, 0), [7; 4], "outside the rectangle");

            // Stretched 2x to the whole destination.
            crate::guest::write_bytes(&mut ctx.memory, dst_at, &[7; 64]);
            assert!(TransparentBlt(
                &mut ctx, dst, 0, 0, 4, 4, src, 0, 0, 2, 2, MAGENTA
            ));
            assert_eq!(px(&ctx, dst_at, 4, 1, 1), [255, 0, 0, 255]);
            assert_eq!(px(&ctx, dst_at, 4, 3, 0), [7; 4]);
            assert_eq!(px(&ctx, dst_at, 4, 3, 3), [0, 0, 255, 255]);

            // Clipped at the destination's edge and off the source's: no write past either.
            crate::guest::write_bytes(&mut ctx.memory, 0x4040, &[9; 16]);
            assert!(TransparentBlt(
                &mut ctx, dst, 3, 3, 2, 2, src, 0, 0, 2, 2, 0
            ));
            assert_eq!(px(&ctx, dst_at, 4, 3, 3), [255, 0, 0, 255]);
            assert_eq!(
                ctx.memory.read::<[u8; 4]>(0x4040),
                [9; 4],
                "past the bitmap"
            );
            assert!(TransparentBlt(
                &mut ctx, dst, 0, 0, 2, 2, src, -1, -1, 2, 2, 0
            ));
            assert_eq!(px(&ctx, dst_at, 4, 1, 1), [255, 0, 0, 255], "source (0, 0)");

            assert!(!TransparentBlt(
                &mut ctx, dst, 0, 0, -1, 2, src, 0, 0, 2, 2, 0
            ));
            assert!(!TransparentBlt(
                &mut ctx, dst, 0, 0, 2, 2, src, 0, 0, 2, -2, 0
            ));
            let none = crate::HANDLE::null();
            assert!(!TransparentBlt(
                &mut ctx, dst, 0, 0, 2, 2, none, 0, 0, 2, 2, 0
            ));
            // Zero sizes: nothing to do, TRUE.
            assert!(TransparentBlt(
                &mut ctx, dst, 0, 0, 0, 2, src, 0, 0, 2, 2, 0
            ));
        });
    }

    /// Guest-chosen sizes far beyond either bitmap: the work is bounded by the bitmaps (clipped
    /// first), nothing is written outside the destination.
    #[test]
    fn transparent_blt_huge_sizes() {
        crate::test_util::in_own_process(
            concat!(module_path!(), "::transparent_blt_huge_sizes"),
            || {
                let mut ctx = crate::test_util::context();
                let src = source(&mut ctx, 0x2000);
                let dst = dc(0x4000, 4, 4);
                crate::guest::write_bytes(&mut ctx.memory, 0x4040, &[9; 16]);
                let max = i32::MAX;
                assert!(TransparentBlt(
                    &mut ctx, dst, 0, 0, max, max, src, 0, 0, max, max, 0
                ));
                assert!(TransparentBlt(
                    &mut ctx, dst, -max, -max, max, max, src, 0, 0, 2, 2, 0
                ));
                assert!(TransparentBlt(
                    &mut ctx, dst, 0, 0, 4, 4, src, max, max, max, max, 0
                ));
                assert!(TransparentBlt(
                    &mut ctx, dst, 0, 0, 4, 4, src, -max, -max, 1, 1, 0
                ));
                assert_eq!(ctx.memory.read::<[u8; 4]>(0x4040), [9; 4]);
            },
        );
    }

    /// A bottom-up B,G,R,X destination (a DIB the program describes): rows from the bottom,
    /// pixels stored blue first.
    #[test]
    fn transparent_blt_bottom_up_bgrx() {
        crate::test_util::in_own_process(
            concat!(module_path!(), "::transparent_blt_bottom_up_bgrx"),
            || {
                let mut ctx = crate::test_util::context();
                let src = source(&mut ctx, 0x2000);
                let mut bmp = Bitmap::new_simple(2, 2, 0x4000);
                bmp.is_bottom_up = true;
                bmp.bgrx = true;
                let dst = gdi32::lock().new_memory_dc(bmp);
                crate::guest::write_bytes(&mut ctx.memory, 0x4000, &[7; 16]);
                assert!(TransparentBlt(
                    &mut ctx, dst, 0, 0, 2, 2, src, 0, 0, 2, 2, MAGENTA
                ));
                // Image row 0 (red, key) is stored last; row 1 (green, blue) first.
                assert_eq!(
                    ctx.memory.read::<[u8; 4]>(0x4008),
                    [0, 0, 255, 0],
                    "red as BGRX"
                );
                assert_eq!(ctx.memory.read::<[u8; 4]>(0x400c), [7; 4], "key left out");
                assert_eq!(ctx.memory.read::<[u8; 4]>(0x4000), [0, 255, 0, 0]);
                assert_eq!(
                    ctx.memory.read::<[u8; 4]>(0x4004),
                    [255, 0, 0, 0],
                    "blue as BGRX"
                );
            },
        );
    }
}

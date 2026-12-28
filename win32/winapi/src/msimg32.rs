//! msimg32.dll: TransparentBlt and AlphaBlend (Wine forwards them to gdi32's GdiTransparentBlt and
//! GdiAlphaBlend), on winapi's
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
    let mut state = gdi32::lock();
    let (Some(src), Some(dst)) = (state.dcs.get(hdcSrc), state.dcs.get(hdcDest)) else {
        return false;
    };
    let src = src.bitmap().clone();
    let dst = dst.bitmap().clone();
    let pin = state.pin_pixels(&[src.pixels, dst.pixels]);
    drop(state);
    if crate::gdi32::draw_clip::DrawClip::of(hdcDest).is_set() {
        crate::faked::faked!(
            "msimg32",
            "TransparentBlt on a DC with a clip region: drawn unclipped (Wine clips to it)"
        );
    }
    if wDest == 0 || hDest == 0 || wSrc == 0 || hSrc == 0 {
        return true;
    }
    if src.pixels == 0 || dst.pixels == 0 {
        // A screen DC's bitmap (GetDC(NULL), CreateDC("DISPLAY")) or a new memory DC's 1x1
        // default has no pixels here: never read or write guest address 0 (issue 1857). TRUE, as BitBlt's
        // (Windows draws on the screen).
        crate::faked::faked!(
            "msimg32",
            "TransparentBlt from or into a bitmap without pixels (a screen DC's, a new memory DC's 1x1 default): nothing drawn"
        );
        return true;
    }
    let src = gdi32::anydepth::with_table(&src);
    let (to, from) = ([xDest, yDest, wDest, hDest], [xSrc, ySrc, wSrc, hSrc]);
    if gdi32::anydepth::plain_32(&dst) {
        let row = |y| row_start(&dst, y);
        let put = |memory: &mut runtime::Memory, at: u64, x: u32, [r, g, b]: [u8; 3]| {
            let px = if dst.bgrx {
                [b, g, r, 0]
            } else {
                [r, g, b, 0xff]
            };
            if let Some(at) = pixel_at(at, x) {
                crate::guest::write_bytes(memory, at, &px);
            }
        };
        blit(ctx, &src, &dst, to, from, crTransparent, row, put);
    } else {
        let mut target = gdi32::anydepth::RgbPixels::new(&dst);
        let put = |memory: &mut runtime::Memory, y: u32, x: u32, rgb: [u8; 3]| {
            target.put(memory, x, y, rgb)
        };
        blit(ctx, &src, &dst, to, from, crTransparent, |y| y, put);
    }
    pin.release(ctx);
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

/// Where image row `y`, counted from the top, of the 32-bit bitmap `bmp` starts.
fn row_start(bmp: &gdi32::Bitmap, y: u32) -> u64 {
    u64::from(bmp.pixels)
        .saturating_add(u64::from(row_index(bmp, y)).saturating_mul(u64::from(bmp.stride())))
}

/// Where pixel `x` of the 32-bit row that starts at `row` is.
fn pixel_at(row: u64, x: u32) -> Option<u32> {
    u32::try_from(row.saturating_add(u64::from(x).saturating_mul(4))).ok()
}

/// Whether the two bitmaps' pixels share guest memory.
fn share_pixels(a: &gdi32::Bitmap, b: &gdi32::Bitmap) -> bool {
    let range = |bmp: &gdi32::Bitmap| {
        let lo = u64::from(bmp.pixels);
        (lo, lo.saturating_add(bmp.pixels_len() as u64))
    };
    let ((a0, a1), (b0, b1)) = (range(a), range(b));
    a0 < b1 && b0 < a1
}

/// TransparentBlt's copy, once the arguments are checked: every iteration is a pixel inside
/// the destination bitmap (clipped first), and every source read inside the source's. `row_of`
/// is called once for each destination row, and `put` stores pixel x of what it gave. When
/// source and destination share pixels, every source row is read before the first write.
#[allow(clippy::too_many_arguments)]
fn blit<R: Copy>(
    ctx: &mut Context,
    src: &gdi32::Bitmap,
    dst: &gdi32::Bitmap,
    [xd, yd, wd, hd]: [i32; 4],
    [xs, ys, ws, hs]: [i32; 4],
    cr: u32,
    row_of: impl Fn(u32) -> R,
    mut put: impl FnMut(&mut runtime::Memory, R, u32, [u8; 3]),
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
    let row_len = span.saturating_mul(4);
    // Destination row `y`'s source pixels into `row`: false for a row the source doesn't have.
    let read = |memory: &runtime::Memory, y: i64, row: &mut [u8]| {
        let sy = sample(ys, hs, y.saturating_sub(i64::from(yd)), hd);
        let Ok(sy) = u32::try_from(sy) else {
            return false;
        };
        if sy >= src.height {
            return false;
        }
        let Some(src_pixels) = crate::guest::bytes(memory, src.pixels, src.pixels_len()) else {
            return false;
        };
        src.read_pixels(src_pixels, row_index(src, sy), sx0, sx1, row);
        true
    };
    let mut write = |memory: &mut runtime::Memory, y: i64, row: &[u8]| {
        let Ok(dy) = u32::try_from(y) else { return };
        let to_row = row_of(dy);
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
            let Ok(x) = u32::try_from(x) else { continue };
            put(memory, to_row, x, [r, g, b]);
        }
    };
    if share_pixels(src, dst) {
        let held: Vec<(i64, Vec<u8>)> = rows
            .filter_map(|y| {
                let mut row = vec![0u8; row_len];
                read(&ctx.memory, y, &mut row).then_some((y, row))
            })
            .collect();
        for (y, row) in &held {
            write(&mut ctx.memory, *y, row);
        }
    } else {
        let mut row = vec![0u8; row_len];
        for y in rows {
            if read(&ctx.memory, y, &mut row) {
                write(&mut ctx.memory, y, &row);
            }
        }
    }
}

const AC_SRC_ALPHA: u32 = 0x01;
const ERROR_INVALID_PARAMETER: u32 = 87;

/// AlphaBlend: blend hdcSrc's rectangle over hdcDest's, stretched to the destination size, by
/// the BLENDFUNCTION `ftn` (BlendOp, BlendFlags, SourceConstantAlpha, AlphaFormat, low byte
/// first): with AC_SRC_ALPHA, a premultiplied source's own alpha scaled by the constant one;
/// without, the constant alpha alone.
// Wine: dlls/msimg32/msimg32.spec (AlphaBlend forwards to gdi32.GdiAlphaBlend), dlls/gdi32/
// dc.c GdiAlphaBlend -> dlls/win32u/bitblt.c NtGdiAlphaBlend (no source DC: FALSE, last error
// untouched; a source rectangle negative or past the source bitmap, a negative destination
// size, or overlapping rectangles in one DC: ERROR_INVALID_PARAMETER) -> nulldrv_AlphaBlend /
// nulldrv_BlendImage (AC_SRC_ALPHA needs a 32-bit source: ERROR_INVALID_PARAMETER; a
// different size is stretched first with COLORONCOLOR, dibdrv/bitblt.c stretch_bitmapinfo's
// Bresenham) -> dibdrv/primitives.c blend_rects_8888 (blend_argb, blend_argb_alpha,
// blend_argb_constant_alpha)
#[win32_derive::dllexport]
pub fn AlphaBlend(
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
    ftn: u32, /* BLENDFUNCTION */
) -> bool {
    let mut state = gdi32::lock();
    let Some(src_dc) = state.dcs.get(hdcSrc) else {
        return false;
    };
    let Some(dst_dc) = state.dcs.get(hdcDest) else {
        return false;
    };
    let src = gdi32::anydepth::with_table(src_dc.bitmap());
    let dst = dst_dc.bitmap().clone();
    let pin = state.pin_pixels(&[src.pixels, dst.pixels]);
    drop(state);
    if crate::gdi32::draw_clip::DrawClip::of(hdcDest).is_set() {
        crate::faked::faked!(
            "msimg32",
            "AlphaBlend on a DC with a clip region: drawn unclipped (Wine clips to it)"
        );
    }
    let past = |at: i32, len: i32, size: u32| {
        i64::from(len) > i64::from(size).saturating_sub(i64::from(at))
    };
    if xSrc < 0
        || ySrc < 0
        || wSrc < 0
        || hSrc < 0
        || past(xSrc, wSrc, src.width)
        || past(ySrc, hSrc, src.height)
        || wDest < 0
        || hDest < 0
    {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let overlaps = |a: i32, al: i32, b: i32, bl: i32| {
        i64::from(a).saturating_add(i64::from(al)) > i64::from(b)
            && i64::from(a) < i64::from(b).saturating_add(i64::from(bl))
    };
    if hdcSrc == hdcDest && overlaps(xSrc, wSrc, xDest, wDest) && overlaps(ySrc, hSrc, yDest, hDest)
    {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let constant = ftn.wrapping_shr(16) & 0xff;
    let src_alpha = ftn.wrapping_shr(24) & AC_SRC_ALPHA != 0;
    if src_alpha && src.bit_count != 32 {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    if wDest == 0 || hDest == 0 || wSrc == 0 || hSrc == 0 {
        return true;
    }
    if src.pixels == 0 || dst.pixels == 0 {
        // A screen DC's bitmap or a new memory DC's 1x1 default has no pixels here: never read
        // or write guest address 0 (issue 1857). TRUE, as BitBlt's (Windows draws on the screen).
        crate::faked::faked!(
            "msimg32",
            "AlphaBlend from or into a bitmap without pixels (a screen DC's, a new memory DC's 1x1 default): nothing drawn"
        );
        return true;
    }
    let cols = axis(xDest, wDest, dst.width, xSrc, wSrc);
    let rows = axis(yDest, hDest, dst.height, ySrc, hSrc);
    let Some(src_pixels) = crate::guest::bytes(&ctx.memory, src.pixels, src.pixels_len()) else {
        crate::guest::bad_pointer("AlphaBlend", src.pixels);
        return false;
    };
    // The source pixels each destination pixel shows, as Wine's A8R8G8B8 DWORDs, read first.
    let src_w = usize::try_from(src.width).unwrap_or(0);
    let mut line = vec![0u8; src_w.saturating_mul(4)];
    let mut sampled: Vec<Vec<u32>> = Vec::with_capacity(rows.len());
    for &(_, sy) in &rows {
        src.read_pixels(src_pixels, row_index(&src, sy), 0, src.width, &mut line);
        let raw_alpha = src.bit_count == 32 && src.bgrx;
        let stride = usize::try_from(src.stride()).unwrap_or(0);
        let row_at = usize::try_from(row_index(&src, sy))
            .unwrap_or(0)
            .saturating_mul(stride);
        sampled.push(
            cols.iter()
                .map(|&(_, sx)| {
                    let i = usize::try_from(sx).unwrap_or(0).saturating_mul(4);
                    let [r, g, b, a] = line
                        .get(i..i.saturating_add(4))
                        .and_then(|p| <[u8; 4]>::try_from(p).ok())
                        .unwrap_or_default();
                    // read_pixels gives a B,G,R,X DIB's alpha as 0xff: its own byte is the alpha.
                    let a = if raw_alpha {
                        src_pixels
                            .get(row_at.saturating_add(i).saturating_add(3))
                            .copied()
                            .unwrap_or(0)
                    } else if src.bit_count == 32 {
                        a
                    } else {
                        0xff // Wine's conversion to A8R8G8B8 of a source without alpha
                    };
                    u32::from_be_bytes([a, r, g, b])
                })
                .collect(),
        );
    }
    // Source pixel `s` over destination pixel `d`, both A8R8G8B8.
    let mix = |d: u32, s: u32| {
        if !src_alpha {
            blend_argb_constant_alpha(d, s, constant)
        } else if constant == 255 {
            blend_argb(d, s)
        } else {
            blend_argb_alpha(d, s, constant)
        }
    };
    if gdi32::anydepth::plain_32(&dst) {
        for (&(dy, _), line) in rows.iter().zip(&sampled) {
            let row = row_start(&dst, dy);
            for (&(dx, _), &s) in cols.iter().zip(line) {
                let Some(at) = pixel_at(row, dx) else {
                    continue;
                };
                let Some(bytes) = crate::guest::bytes(&ctx.memory, at, 4)
                    .and_then(|b| <[u8; 4]>::try_from(b).ok())
                else {
                    continue;
                };
                // As an A8R8G8B8 DWORD: a B,G,R,A DIB is one already; our R,G,B,A surfaces
                // reorder.
                let d = if dst.bgrx {
                    u32::from_le_bytes(bytes)
                } else {
                    let [r, g, b, a] = bytes;
                    u32::from_be_bytes([a, r, g, b])
                };
                let v = mix(d, s);
                let out = if dst.bgrx {
                    v.to_le_bytes()
                } else {
                    let [a, r, g, b] = v.to_be_bytes();
                    [r, g, b, a]
                };
                crate::guest::write_bytes(&mut ctx.memory, at, &out);
            }
        }
    } else {
        // No alpha is kept in these formats: the destination's counts as 0.
        let mut target = gdi32::anydepth::RgbPixels::new(&dst);
        for (&(dy, _), line) in rows.iter().zip(&sampled) {
            for (&(dx, _), &s) in cols.iter().zip(line) {
                let Some([r, g, b]) = target.get(&ctx.memory, dx, dy) else {
                    continue;
                };
                let [_, r, g, b] = mix(u32::from_be_bytes([0, r, g, b]), s).to_be_bytes();
                target.put(&mut ctx.memory, dx, dy, [r, g, b]);
            }
        }
    }
    pin.release(ctx);
    true
}

/// One axis of AlphaBlend's stretch: (destination, source) coordinate pairs for the
/// destination pixels inside the bitmap (0..size). Wine's COLORONCOLOR Bresenham
/// (dlls/win32u/dibdrv/bitblt.c calc_1d_stretch_params, primitives.c stretch_row_32 and
/// shrink_row_32 with STRETCH_DELETESCANS): stretching (dst_len >= src_len), destination offset
/// k shows source offset floor((2·src·k + src − 1) / (2·dst)); shrinking, source offset j lands
/// on floor((2·dst·j + dst − 1) / (2·src)) and the last one there wins. Lengths > 0; the source
/// rectangle is inside its bitmap, so the work is bounded by the two bitmaps.
fn axis(dst_at: i32, dst_len: i32, size: u32, src_at: i32, src_len: i32) -> Vec<(u32, u32)> {
    let vis = clip(dst_at, dst_len, size);
    let (dl, sl) = (i128::from(dst_len), i128::from(src_len));
    let mut out = Vec::new();
    let pair = |d: i64, s: i128| {
        let s = i128::from(src_at).saturating_add(s);
        Some((u32::try_from(d).ok()?, u32::try_from(s).ok()?))
    };
    if dl >= sl {
        for d in vis {
            let k = i128::from(d.saturating_sub(i64::from(dst_at)));
            out.extend(bres(sl, k, dl).and_then(|s| pair(d, s)));
        }
    } else {
        let mut last: Vec<Option<i128>> =
            vec![None; usize::try_from(vis.end.saturating_sub(vis.start)).unwrap_or(0)];
        for j in 0..sl {
            if let Some(slot) = bres(dl, j, sl)
                .map(|k| i128::from(dst_at).saturating_add(k))
                .and_then(|d| i64::try_from(d).ok())
                .filter(|d| vis.contains(d))
                .and_then(|d| usize::try_from(d.saturating_sub(vis.start)).ok())
                .and_then(|i| last.get_mut(i))
            {
                *slot = Some(j);
            }
        }
        for (i, j) in last.into_iter().enumerate() {
            if let Some(j) = j {
                out.extend(pair(vis.start.saturating_add(i as i64), j));
            }
        }
    }
    out
}

/// floor((2·num·k + num − 1) / (2·den)): the Bresenham step of `axis` (den > 0).
fn bres(num: i128, k: i128, den: i128) -> Option<i128> {
    num.checked_mul(2)?
        .checked_mul(k)?
        .checked_add(num)?
        .checked_sub(1)?
        .checked_div(den.checked_mul(2)?)
}

// Wine: dlls/win32u/dibdrv/primitives.c blend_color (channels are bytes, alpha <= 255: no
// overflow in u32)
fn blend_color(dst: u8, src: u8, alpha: u8) -> u8 {
    let (d, s, a) = (u32::from(dst), u32::from(src), u32::from(alpha));
    let v = s
        .wrapping_mul(a)
        .wrapping_add(d.wrapping_mul(255u32.wrapping_sub(a)))
        .wrapping_add(127)
        .wrapping_div(255);
    v as u8
}

/// `x` scaled by `alpha`/255, rounded: Wine's (x * alpha + 127) / 255.
fn scale(x: u8, alpha: u8) -> u8 {
    u32::from(x)
        .wrapping_mul(u32::from(alpha))
        .wrapping_add(127)
        .wrapping_div(255) as u8
}

/// Two pixels' channels combined pairwise.
fn zip4(a: [u8; 4], b: [u8; 4], f: impl Fn(u8, u8) -> u8) -> [u8; 4] {
    let ([a0, a1, a2, a3], [b0, b1, b2, b3]) = (a, b);
    [f(a0, b0), f(a1, b1), f(a2, b2), f(a3, b3)]
}

// Wine: dlls/win32u/dibdrv/primitives.c blend_argb_constant_alpha
fn blend_argb_constant_alpha(dst: u32, src: u32, alpha: u32) -> u32 {
    let (d, s) = (dst.to_le_bytes(), src.to_le_bytes());
    let a = alpha as u8;
    u32::from_le_bytes(zip4(d, s, |d, s| blend_color(d, s, a)))
}

// Wine: dlls/win32u/dibdrv/primitives.c blend_argb (a premultiplied source, constant 255)
// Each channel's sum is ORed into a DWORD at its shift as Wine builds it, so a channel that
// overflows (a source that isn't premultiplied) sets the next channel's low bit and the alpha's
// carry is dropped.
fn blend_argb(dst: u32, src: u32) -> u32 {
    let (d, s) = (dst.to_le_bytes(), src.to_le_bytes());
    let keep = 255u8.wrapping_sub(s.last().copied().unwrap_or(0));
    let mut out = 0u32;
    for (i, (d, s)) in d.into_iter().zip(s).enumerate() {
        let sum = u32::from(s).wrapping_add(u32::from(scale(d, keep)));
        out |= sum.checked_shl((i as u32).wrapping_mul(8)).unwrap_or(0);
    }
    out
}

// Wine: dlls/win32u/dibdrv/primitives.c blend_argb_alpha (a premultiplied source scaled by the
// constant alpha first)
fn blend_argb_alpha(dst: u32, src: u32, alpha: u32) -> u32 {
    let s = src.to_le_bytes();
    let a = alpha as u8;
    blend_argb(dst, u32::from_le_bytes(s.map(|c| scale(c, a))))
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

    // AlphaBlend's expected pixels come from Wine: Wine 12.0-rc1's msimg32!AlphaBlend over 32-bit
    // BI_RGB top-down DIB sections, recorded by deusex-web's tools/wine_probe.py from
    // tools/wineprobe/msimg32_alphablend.c (its output: msimg32_alphablend.wine.txt). The argument
    // checks are Wine's dlls/gdi32/tests/bitmap.c test_GdiAlphaBlend's (MM_TEXT, BI_RGB ones).
    const AB_SRC: [u32; 4] = [0x80ff4020, 0x00000000, 0xffffffff, 0x40102030];
    const AB_DST: [u32; 4] = [0x40102030, 0xff808080, 0x00000000, 0x12345678];
    const AB_PREMUL: [u32; 4] = [0x80402010, 0x00000000, 0xff00ff00, 0x40100804];

    /// A memory DC over a top-down B,G,R,A (DIB section) bitmap at `at`, holding `px`.
    fn dib_dc(ctx: &mut Context, at: u32, px: &[u32]) -> HDC {
        let bytes: Vec<u8> = px.iter().flat_map(|p| p.to_le_bytes()).collect();
        crate::guest::write_bytes(&mut ctx.memory, at, &bytes);
        let mut bmp = Bitmap::new_simple(px.len() as u32, 1, at);
        bmp.bgrx = true;
        bmp.dib = true;
        gdi32::lock().new_memory_dc(bmp)
    }

    fn dwords(ctx: &Context, at: u32, n: u32) -> Vec<u32> {
        (0..n)
            .map(|i| ctx.memory.read::<u32>(at.wrapping_add(i.wrapping_mul(4))))
            .collect()
    }

    /// BLENDFUNCTION { AC_SRC_OVER, 0, constant, format } as the DWORD it's passed as.
    fn blend(constant: u8, format: u8) -> u32 {
        u32::from_le_bytes([0, 0, constant, format])
    }

    /// One AlphaBlend from a fresh 4-pixel source onto a fresh 4-pixel destination: its result
    /// and the destination after it.
    fn ab(src: &[u32], d: (i32, i32), s: (i32, i32), ftn: u32) -> (bool, Vec<u32>) {
        let mut ctx = crate::test_util::context();
        let sdc = dib_dc(&mut ctx, 0x2000, src);
        let ddc = dib_dc(&mut ctx, 0x4000, &AB_DST);
        let ok = AlphaBlend(&mut ctx, ddc, d.0, 0, d.1, 1, sdc, s.0, 0, s.1, 1, ftn);
        (ok, dwords(&ctx, 0x4000, 4))
    }

    #[test]
    fn alpha_blend_pixels_as_wine() {
        crate::test_util::in_own_process(
            concat!(module_path!(), "::alpha_blend_pixels_as_wine"),
            || {
                let cases: [(&str, &[u32], (i32, i32), (i32, i32), u32, [u32; 4]); 8] = [
                    (
                        "const128",
                        &AB_SRC,
                        (0, 4),
                        (0, 4),
                        blend(128, 0),
                        [0x60883028, 0x7f404040, 0x80808080, 0x29223b54],
                    ),
                    ("const255", &AB_SRC, (0, 4), (0, 4), blend(255, 0), AB_SRC),
                    ("const0", &AB_SRC, (0, 4), (0, 4), blend(0, 0), AB_DST),
                    (
                        "srcalpha255",
                        &AB_PREMUL,
                        (0, 4),
                        (0, 4),
                        blend(255, 1),
                        [0xa0483028, 0xff808080, 0xff00ff00, 0x4d37485e],
                    ),
                    (
                        "srcalpha128",
                        &AB_PREMUL,
                        (0, 4),
                        (0, 4),
                        blend(128, 1),
                        [0x702c282c, 0xff808080, 0x80008000, 0x30354f6b],
                    ),
                    (
                        "stretch2to4",
                        &AB_SRC,
                        (0, 4),
                        (0, 2),
                        blend(255, 0),
                        [0x80ff4020, 0x80ff4020, 0x00000000, 0x00000000],
                    ),
                    (
                        "shrink4to2",
                        &AB_SRC,
                        (1, 2),
                        (0, 4),
                        blend(255, 0),
                        [0x40102030, 0x00000000, 0x40102030, 0x12345678],
                    ),
                    (
                        "clipdst",
                        &AB_SRC,
                        (2, 4),
                        (0, 4),
                        blend(255, 0),
                        [0x40102030, 0xff808080, 0x80ff4020, 0x00000000],
                    ),
                ];
                // Sources that aren't premultiplied: each channel's sum overflows into the next
                // (Wine ORs them into one DWORD) and the alpha's carry is lost.
                let np: &[u32] = &[0x00ff0000, 0x00ffffff, 0x80ff00ff, 0xffffffff];
                let nd = [0x00010000, 0x80808080, 0xffffffff, 0xffffffff];
                for (name, ftn, want) in [
                    (
                        "nonpremul255",
                        blend(255, 1),
                        [0x01000000, 0x817f7f7f, 0xff7e7f7e, 0xffffffff],
                    ),
                    (
                        "nonpremul128",
                        blend(128, 1),
                        [0x00810000, 0x81010100, 0xff3fbf3f, 0xffffffff],
                    ),
                ] {
                    let mut ctx = crate::test_util::context();
                    let sdc = dib_dc(&mut ctx, 0x2000, np);
                    let ddc = dib_dc(&mut ctx, 0x4000, &nd);
                    assert!(AlphaBlend(&mut ctx, ddc, 0, 0, 4, 1, sdc, 0, 0, 4, 1, ftn));
                    let got = dwords(&ctx, 0x4000, 4);
                    assert_eq!(got, want, "{name}: {got:08x?}");
                }
                for (name, src, d, s, ftn, want) in cases {
                    let (ok, got) = ab(src, d, s, ftn);
                    assert!(ok, "{name}");
                    assert_eq!(got, want, "{name}: {got:08x?}");
                }
            },
        );
    }

    /// A 24-bit source: constant alpha blends it as opaque (Wine converts it with alpha 0xff);
    /// AC_SRC_ALPHA needs a 32-bit one (ERROR_INVALID_PARAMETER).
    #[test]
    fn alpha_blend_24bit_source() {
        crate::test_util::in_own_process(
            concat!(module_path!(), "::alpha_blend_24bit_source"),
            || {
                let mut ctx = crate::test_util::context();
                crate::guest::write_bytes(
                    &mut ctx.memory,
                    0x2000,
                    &[0x20, 0x40, 0xff, 0, 0, 0, 0, 0],
                );
                let mut bmp = Bitmap::new_simple(2, 1, 0x2000);
                bmp.bit_count = 24;
                bmp.dib = true;
                let sdc = gdi32::lock().new_memory_dc(bmp);
                let ddc = dib_dc(&mut ctx, 0x4000, &[0x40102030, 0xff808080]);
                assert!(AlphaBlend(
                    &mut ctx,
                    ddc,
                    0,
                    0,
                    2,
                    1,
                    sdc,
                    0,
                    0,
                    2,
                    1,
                    blend(128, 0)
                ));
                assert_eq!(dwords(&ctx, 0x4000, 2), [0xa0883028, 0xff404040]);
                crate::kernel32::set_last_error(0xdeadbeef);
                assert!(!AlphaBlend(
                    &mut ctx,
                    ddc,
                    0,
                    0,
                    2,
                    1,
                    sdc,
                    0,
                    0,
                    2,
                    1,
                    blend(128, 1)
                ));
                assert_eq!(crate::kernel32::last_error(), 87);
            },
        );
    }

    /// Wine's test_GdiAlphaBlend argument checks: a source rectangle outside the source bitmap
    /// or negative, a negative destination size, overlapping rectangles in one DC:
    /// ERROR_INVALID_PARAMETER, nothing drawn; no source DC: FALSE, last error untouched;
    /// adjacent rectangles in one DC are fine. (Wine's destination is 100 x 100; 40 x 40 holds
    /// every rectangle here and fits the test's guest memory.)
    #[test]
    fn alpha_blend_argument_checks() {
        crate::test_util::in_own_process(
            concat!(module_path!(), "::alpha_blend_argument_checks"),
            || {
                let mut ctx = crate::test_util::context();
                let bf = blend(128, 0);
                let mut bmp = Bitmap::new_simple(20, 20, 0x2000);
                bmp.bgrx = true;
                let src = gdi32::lock().new_memory_dc(bmp);
                let mut bmp = Bitmap::new_simple(40, 40, 0x8000);
                bmp.bgrx = true;
                let dst = gdi32::lock().new_memory_dc(bmp);
                assert!(AlphaBlend(
                    &mut ctx, dst, 0, 0, 20, 20, src, 0, 0, 20, 20, bf
                ));
                for (xs, ys, ws, hs) in [
                    (-1, 0, 10, 10),
                    (0, -1, 10, 10),
                    (15, 0, 10, 10),
                    (10, 10, -2, 3),
                ] {
                    crate::kernel32::set_last_error(0xdeadbeef);
                    assert!(!AlphaBlend(
                        &mut ctx, dst, 0, 0, 20, 20, src, xs, ys, ws, hs, bf
                    ));
                    assert_eq!(crate::kernel32::last_error(), 87, "src {xs},{ys} {ws}x{hs}");
                }
                for (xd, yd, wd, hd) in [(-20, -20, -20, -20), (-20, 0, -20, 20), (0, -20, 20, -20)]
                {
                    crate::kernel32::set_last_error(0xdeadbeef);
                    assert!(!AlphaBlend(
                        &mut ctx, dst, xd, yd, wd, hd, src, 0, 0, 10, 10, bf
                    ));
                    assert_eq!(crate::kernel32::last_error(), 87, "dst {xd},{yd} {wd}x{hd}");
                }
                crate::kernel32::set_last_error(0xdeadbeef);
                let none = crate::HANDLE::null();
                assert!(!AlphaBlend(
                    &mut ctx, dst, 0, 0, 20, 20, none, 0, 0, 20, 20, bf
                ));
                assert_eq!(crate::kernel32::last_error(), 0xdeadbeef);

                crate::kernel32::set_last_error(0xdeadbeef);
                assert!(!AlphaBlend(
                    &mut ctx, dst, 0, 0, 20, 20, dst, 19, 19, 20, 20, bf
                ));
                assert_eq!(crate::kernel32::last_error(), 87);
                assert!(!AlphaBlend(
                    &mut ctx, dst, 20, 20, 20, 20, dst, 1, 1, 20, 20, bf
                ));
                assert!(AlphaBlend(
                    &mut ctx, dst, 0, 0, 20, 20, dst, 20, 10, 20, 20, bf
                ));
                assert!(AlphaBlend(
                    &mut ctx, dst, 0, 0, 20, 20, dst, 10, 20, 20, 20, bf
                ));
                assert!(AlphaBlend(
                    &mut ctx,
                    dst,
                    0,
                    0,
                    20,
                    20,
                    src,
                    0,
                    0,
                    20,
                    20,
                    blend(128, 1)
                ));
            },
        );
    }

    /// Wine's probe: in one 8-pixel DC, blending pixels 4..8 onto 0..4 at constant 255 copies
    /// them; overlapping ones are refused.
    #[test]
    fn alpha_blend_same_dc() {
        crate::test_util::in_own_process(concat!(module_path!(), "::alpha_blend_same_dc"), || {
            let mut ctx = crate::test_util::context();
            let px: Vec<u32> = (0..8u32).map(|i| 0x0101_0101u32.wrapping_mul(i)).collect();
            let dc = dib_dc(&mut ctx, 0x4000, &px);
            let bf = blend(255, 0);
            crate::kernel32::set_last_error(0xdeadbeef);
            assert!(!AlphaBlend(&mut ctx, dc, 0, 0, 4, 1, dc, 3, 0, 4, 1, bf));
            assert_eq!(crate::kernel32::last_error(), 87);
            assert!(AlphaBlend(&mut ctx, dc, 0, 0, 4, 1, dc, 4, 0, 4, 1, bf));
            let want: Vec<u32> = [4u32, 5, 6, 7, 4, 5, 6, 7]
                .iter()
                .map(|i| 0x0101_0101u32.wrapping_mul(*i))
                .collect();
            assert_eq!(dwords(&ctx, 0x4000, 8), want);
        });
    }

    /// Guest-chosen destination sizes far beyond the bitmap: the work is bounded by the bitmaps
    /// and nothing is written past the destination.
    #[test]
    fn alpha_blend_huge_sizes() {
        crate::test_util::in_own_process(
            concat!(module_path!(), "::alpha_blend_huge_sizes"),
            || {
                let mut ctx = crate::test_util::context();
                let src = dib_dc(&mut ctx, 0x2000, &AB_SRC);
                let dst = dib_dc(&mut ctx, 0x4000, &AB_DST);
                crate::guest::write_bytes(&mut ctx.memory, 0x4010, &[9; 16]);
                let max = i32::MAX;
                assert!(AlphaBlend(
                    &mut ctx,
                    dst,
                    0,
                    0,
                    max,
                    max,
                    src,
                    0,
                    0,
                    4,
                    1,
                    blend(255, 0)
                ));
                assert!(AlphaBlend(
                    &mut ctx,
                    dst,
                    -max,
                    -max,
                    max,
                    max,
                    src,
                    0,
                    0,
                    4,
                    1,
                    blend(255, 0)
                ));
                assert!(!AlphaBlend(
                    &mut ctx,
                    dst,
                    0,
                    0,
                    4,
                    1,
                    src,
                    max,
                    0,
                    max,
                    1,
                    blend(255, 0)
                ));
                assert_eq!(ctx.memory.read::<[u8; 4]>(0x4010), [9; 4]);
            },
        );
    }

    /// The stretch's closed forms are Wine's Bresenham (calc_1d_stretch_params with
    /// stretch_row_32 / shrink_row_32, STRETCH_DELETESCANS), run step by step here.
    #[test]
    fn alpha_blend_axis_is_wines_bresenham() {
        for src in 1..40i32 {
            for dst in 1..40i32 {
                let (dx, dy) = (i64::from(src), i64::from(dst));
                let mut want = vec![None; dst as usize];
                if dy >= dx {
                    let (mut err, mut s) = (3 * dx - 2 * dy, 0i64);
                    for k in 0..dst as usize {
                        want[k] = Some(s as u32);
                        if err > 0 {
                            s += 1;
                            err += 2 * dx - 2 * dy;
                        } else {
                            err += 2 * dx;
                        }
                    }
                } else {
                    let (mut err, mut d) = (3 * dy - 2 * dx, 0usize);
                    for j in 0..src as u32 {
                        want[d] = Some(j);
                        if err > 0 {
                            d += 1;
                            err += 2 * dy - 2 * dx;
                        } else {
                            err += 2 * dy;
                        }
                    }
                }
                let got: Vec<Option<u32>> = {
                    let mut g = vec![None; dst as usize];
                    for (d, s) in axis(0, dst, dst as u32, 0, src) {
                        g[d as usize] = Some(s);
                    }
                    g
                };
                assert_eq!(got, want, "src {src} dst {dst}");
            }
        }
    }
}

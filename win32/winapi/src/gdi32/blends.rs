// SPDX-License-Identifier: Apache-2.0
//! GdiTransparentBlt, GdiAlphaBlend, and GdiGradientFill (gdi32 exports).
// provenance-default: wine-informed dlls/gdi32/dc.c GdiTransparentBlt, GdiAlphaBlend, GdiGradientFill; dlls/win32u/painting.c NtGdiGradientFill

use runtime::Context;

use crate::{
    POINT,
    gdi32::{self, HDC},
};

const ERROR_INVALID_PARAMETER: u32 = 87;
const GRADIENT_FILL_RECT_H: u32 = 0;
const GRADIENT_FILL_RECT_V: u32 = 1;
const GRADIENT_FILL_TRIANGLE: u32 = 2;

/// GdiTransparentBlt: forwards to msimg32::TransparentBlt (Wine's msimg32 forwards the other
/// way to gdi32.GdiTransparentBlt).
// Wine: dlls/gdi32/dc.c GdiTransparentBlt -> dlls/win32u/bitblt.c NtGdiTransparentBlt
#[win32_derive::dllexport]
pub fn GdiTransparentBlt(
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
    crate::msimg32::TransparentBlt(
        ctx,
        hdcDest,
        xDest,
        yDest,
        wDest,
        hDest,
        hdcSrc,
        xSrc,
        ySrc,
        wSrc,
        hSrc,
        crTransparent,
    )
}

/// GdiAlphaBlend: forwards to msimg32::AlphaBlend.
// Wine: dlls/gdi32/dc.c GdiAlphaBlend -> dlls/win32u/bitblt.c NtGdiAlphaBlend
#[win32_derive::dllexport]
pub fn GdiAlphaBlend(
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
    ftn: u32,
) -> bool {
    crate::msimg32::AlphaBlend(
        ctx, hdcDest, xDest, yDest, wDest, hDest, hdcSrc, xSrc, ySrc, wSrc, hSrc, ftn,
    )
}

#[derive(Clone, Copy)]
struct TriVertex {
    x: i32,
    y: i32,
    r: u16,
    g: u16,
    b: u16,
    a: u16,
}

fn read_u32_le(slice: &[u8], off: usize) -> Option<u32> {
    let bytes = slice.get(off..off.checked_add(4)?)?;
    <[u8; 4]>::try_from(bytes).ok().map(u32::from_le_bytes)
}

fn read_i32_le(slice: &[u8], off: usize) -> Option<i32> {
    let bytes = slice.get(off..off.checked_add(4)?)?;
    <[u8; 4]>::try_from(bytes).ok().map(i32::from_le_bytes)
}

fn read_u16_le(slice: &[u8], off: usize) -> Option<u16> {
    let bytes = slice.get(off..off.checked_add(2)?)?;
    <[u8; 2]>::try_from(bytes).ok().map(u16::from_le_bytes)
}

fn row_index(bmp: &gdi32::Bitmap, y: u32) -> u32 {
    if bmp.is_bottom_up {
        bmp.height.saturating_sub(1).saturating_sub(y)
    } else {
        y
    }
}

fn write_px32(mem: &mut runtime::Memory, bmp: &gdi32::Bitmap, x: u32, y: u32, rgba: [u8; 4]) {
    let [r, g, b, a] = rgba;
    // Wine: dlls/win32u/dibdrv/bitblt.c:1459,1471,1483 ("Windows bug: no alpha on a8r8g8b8
    // created with bitfields") and dibdrv/primitives.c convert_to_32: BI_BITFIELDS packs RGB
    // through bmp.masks with alpha/X bits 0; BI_RGB 32-bit DIBs write interpolated alpha in
    // byte 3 (primitives.c gradient_rgb_8888 / gradient_triangle_8888).
    let px = if bmp.bitfields {
        super::fill::colorref_to_pixel(bmp, [r, g, b])
            .unwrap_or(0)
            .to_le_bytes()
    } else if bmp.bgrx {
        [b, g, r, a]
    } else {
        [r, g, b, 0xff]
    };
    #[cfg(test)]
    super::bitmap::test_in_draw();
    let at = u64::from(bmp.pixels)
        .saturating_add(u64::from(row_index(bmp, y)).saturating_mul(u64::from(bmp.stride())))
        .saturating_add(u64::from(x).saturating_mul(4));
    if let Ok(at) = u32::try_from(at) {
        crate::guest::write_bytes(mem, at, &px);
    }
}

fn interp_channel(c0: u16, c1: u16, num: i64, den: i64) -> u8 {
    if den <= 0 {
        return (c0 >> 8) as u8;
    }
    let v = i64::from(c0).saturating_add(
        i64::from(c1)
            .saturating_sub(i64::from(c0))
            .saturating_mul(num)
            .checked_div(den)
            .unwrap_or(0),
    );
    (v.max(0).min(0xffff) >> 8) as u8
}

/// GdiGradientFill's pixels: every mesh entry's, inside a `bw` x `bh` bitmap and the clip
/// region, each given to `put` as x, y, [r, g, b, a]. False for an unknown mode.
fn fill_mesh(
    memory: &mut runtime::Memory,
    ulMode: u32,
    mesh: &[usize],
    verts: &[TriVertex],
    clip: &super::draw_clip::DrawClip,
    (bw, bh): (i64, i64),
    mut put: impl FnMut(&mut runtime::Memory, u32, u32, [u8; 4]),
) -> bool {
    match ulMode {
        GRADIENT_FILL_RECT_H | GRADIENT_FILL_RECT_V => {
            for pair in mesh.chunks_exact(2) {
                let (Some(&i0), Some(&i1)) = (pair.first(), pair.get(1)) else {
                    continue;
                };
                let (Some(&v0), Some(&v1)) = (verts.get(i0), verts.get(i1)) else {
                    continue;
                };
                let (x0, x1) = (i64::from(v0.x.min(v1.x)), i64::from(v0.x.max(v1.x)));
                let (y0, y1) = (i64::from(v0.y.min(v1.y)), i64::from(v0.y.max(v1.y)));
                if x0 >= x1 || y0 >= y1 {
                    continue;
                }
                let (c0, c1) = if ulMode == GRADIENT_FILL_RECT_H {
                    if v0.x <= v1.x { (v0, v1) } else { (v1, v0) }
                } else if v0.y <= v1.y {
                    (v0, v1)
                } else {
                    (v1, v0)
                };
                let cx0 = x0.max(0).min(bw);
                let cx1 = x1.max(0).min(bw);
                let cy0 = y0.max(0).min(bh);
                let cy1 = y1.max(0).min(bh);
                let dx = x1.saturating_sub(x0);
                let dy = y1.saturating_sub(y0);
                for y in cy0..cy1 {
                    let yi = i32::try_from(y).unwrap_or(i32::MAX);
                    let row_rgba = if ulMode == GRADIENT_FILL_RECT_V {
                        let t = y.saturating_sub(y0);
                        Some([
                            interp_channel(c0.r, c1.r, t, dy),
                            interp_channel(c0.g, c1.g, t, dy),
                            interp_channel(c0.b, c1.b, t, dy),
                            interp_channel(c0.a, c1.a, t, dy),
                        ])
                    } else {
                        None
                    };
                    for x in cx0..cx1 {
                        let xi = i32::try_from(x).unwrap_or(i32::MAX);
                        if !clip.contains(xi, yi) {
                            continue;
                        }
                        let rgba = match row_rgba {
                            Some(rgba) => rgba,
                            None => {
                                let t = x.saturating_sub(x0);
                                [
                                    interp_channel(c0.r, c1.r, t, dx),
                                    interp_channel(c0.g, c1.g, t, dx),
                                    interp_channel(c0.b, c1.b, t, dx),
                                    interp_channel(c0.a, c1.a, t, dx),
                                ]
                            }
                        };
                        put(memory, x as u32, y as u32, rgba);
                    }
                }
            }
        }
        GRADIENT_FILL_TRIANGLE => {
            for tri in mesh.chunks_exact(3) {
                let (Some(&i0), Some(&i1), Some(&i2)) = (tri.first(), tri.get(1), tri.get(2))
                else {
                    continue;
                };
                let (Some(&v0), Some(&v1), Some(&v2)) =
                    (verts.get(i0), verts.get(i1), verts.get(i2))
                else {
                    continue;
                };
                let (x0, y0) = (i64::from(v0.x), i64::from(v0.y));
                let (x1, y1) = (i64::from(v1.x), i64::from(v1.y));
                let (x2, y2) = (i64::from(v2.x), i64::from(v2.y));
                let area = x1
                    .saturating_sub(x0)
                    .saturating_mul(y2.saturating_sub(y0))
                    .saturating_sub(x2.saturating_sub(x0).saturating_mul(y1.saturating_sub(y0)));
                if area == 0 {
                    continue;
                }
                let (a, b, c, denom) = if area > 0 {
                    (v0, v1, v2, area)
                } else {
                    (v0, v2, v1, area.saturating_neg())
                };
                let (ax, ay) = (i64::from(a.x), i64::from(a.y));
                let (bx, by) = (i64::from(b.x), i64::from(b.y));
                let (cx, cy) = (i64::from(c.x), i64::from(c.y));
                let min_x = ax.min(bx).min(cx).max(0).min(bw);
                let max_x = ax.max(bx).max(cx).max(0).min(bw);
                let min_y = ay.min(by).min(cy).max(0).min(bh);
                let max_y = ay.max(by).max(cy).max(0).min(bh);
                let edge = |px: i64, py: i64, ux: i64, uy: i64, vx: i64, vy: i64| {
                    vx.saturating_sub(ux)
                        .saturating_mul(py.saturating_sub(uy))
                        .saturating_sub(vy.saturating_sub(uy).saturating_mul(px.saturating_sub(ux)))
                };
                let is_top_left = |ux: i64, uy: i64, vx: i64, vy: i64| -> bool {
                    vy < uy || (vy == uy && vx > ux)
                };
                let tl0 = is_top_left(bx, by, cx, cy);
                let tl1 = is_top_left(cx, cy, ax, ay);
                let tl2 = is_top_left(ax, ay, bx, by);
                for y in min_y..max_y {
                    let yi = i32::try_from(y).unwrap_or(i32::MAX);
                    for x in min_x..max_x {
                        let w0 = edge(x, y, bx, by, cx, cy);
                        let w1 = edge(x, y, cx, cy, ax, ay);
                        let w2 = edge(x, y, ax, ay, bx, by);
                        if w0 < 0
                            || (w0 == 0 && !tl0)
                            || w1 < 0
                            || (w1 == 0 && !tl1)
                            || w2 < 0
                            || (w2 == 0 && !tl2)
                        {
                            continue;
                        }
                        let xi = i32::try_from(x).unwrap_or(i32::MAX);
                        if !clip.contains(xi, yi) {
                            continue;
                        }
                        let blend = |ca: u16, cb: u16, cc: u16| -> u8 {
                            let s = i128::from(w0)
                                .saturating_mul(i128::from(ca))
                                .saturating_add(i128::from(w1).saturating_mul(i128::from(cb)))
                                .saturating_add(i128::from(w2).saturating_mul(i128::from(cc)));
                            let v = s.checked_div(i128::from(denom)).unwrap_or(0);
                            (v.max(0).min(0xffff) >> 8) as u8
                        };
                        let rgba = [
                            blend(a.r, b.r, c.r),
                            blend(a.g, b.g, c.g),
                            blend(a.b, b.b, c.b),
                            blend(a.a, b.a, c.a),
                        ];
                        put(memory, x as u32, y as u32, rgba);
                    }
                }
            }
        }
        _ => return false,
    }
    true
}

/// GdiGradientFill: fills rectangles (horizontal or vertical linear gradient) or triangles
/// (barycentric linear gradient) into the DC's bitmap of any depth, clipped to the bitmap and
/// clip region.
// Wine: dlls/gdi32/dc.c GdiGradientFill -> dlls/win32u/painting.c NtGdiGradientFill,
// dlls/win32u/dibdrv/graphics.c dibdrv_GradientFill
#[win32_derive::dllexport]
pub fn GdiGradientFill(
    ctx: &mut Context,
    hdc: HDC,
    pVertex: u32,
    nVertex: u32,
    pMesh: u32,
    nMesh: u32,
    ulMode: u32,
) -> bool {
    if pVertex == 0 || nVertex == 0 || pMesh == 0 || nMesh == 0 || ulMode > GRADIENT_FILL_TRIANGLE {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let indices_per_mesh: usize = if ulMode == GRADIENT_FILL_TRIANGLE {
        3
    } else {
        2
    };
    let Some(vert_bytes_len) = usize::try_from(nVertex)
        .ok()
        .and_then(|n| n.checked_mul(16))
    else {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };
    let Some(mesh_count) = usize::try_from(nMesh)
        .ok()
        .and_then(|n| n.checked_mul(indices_per_mesh))
    else {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };
    let Some(mesh_bytes_len) = mesh_count.checked_mul(4) else {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };
    let Some(vert_bytes) = crate::guest::bytes(&ctx.memory, pVertex, vert_bytes_len) else {
        crate::guest::bad_pointer("GdiGradientFill", pVertex);
        return false;
    };
    let Some(mesh_bytes) = crate::guest::bytes(&ctx.memory, pMesh, mesh_bytes_len) else {
        crate::guest::bad_pointer("GdiGradientFill", pMesh);
        return false;
    };

    let (bmp, mapping, pin) = {
        let mut gdi = gdi32::lock();
        let Some(dc) = gdi.dcs.get(hdc) else {
            drop(gdi);
            // Wine: dlls/gdi32/tests/bitmap.c test_GdiGradientFill: unknown DC sets 87.
            crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
            return false;
        };
        let (bmp, mapping) = (dc.bitmap().clone(), dc.mapping);
        // (H55: the pixels stay until the last write, below.)
        let pin = gdi.pin_pixels(&[bmp.pixels]);
        (bmp, mapping, pin)
    };

    let mut mesh = Vec::with_capacity(mesh_count);
    for i in 0..mesh_count {
        let Some(idx) = read_u32_le(mesh_bytes, i.saturating_mul(4)) else {
            return false;
        };
        if idx >= nVertex {
            // Wine: dlls/win32u/painting.c NtGdiGradientFill / tests/bitmap.c
            // test_GdiGradientFill: out-of-range vertex index returns FALSE without changing
            // LastError.
            return false;
        }
        mesh.push(idx as usize);
    }

    let mut verts = Vec::with_capacity(nVertex as usize);
    for i in 0..(nVertex as usize) {
        let base = i.saturating_mul(16);
        let (Some(x), Some(y), Some(r), Some(g), Some(b), Some(a)) = (
            read_i32_le(vert_bytes, base),
            read_i32_le(vert_bytes, base.saturating_add(4)),
            read_u16_le(vert_bytes, base.saturating_add(8)),
            read_u16_le(vert_bytes, base.saturating_add(10)),
            read_u16_le(vert_bytes, base.saturating_add(12)),
            read_u16_le(vert_bytes, base.saturating_add(14)),
        ) else {
            return false;
        };
        let dp = mapping.lp_to_dp(POINT { x, y });
        verts.push(TriVertex {
            x: dp.x,
            y: dp.y,
            r,
            g,
            b,
            a,
        });
    }

    if bmp.pixels == 0 {
        crate::faked::faked!(
            "gdi32",
            "GdiGradientFill into a bitmap without pixels (a screen DC's, a new memory DC's 1x1 default): nothing drawn"
        );
        return true;
    }

    let clip = super::draw_clip::DrawClip::of(hdc);
    let (bw, bh) = (i64::from(bmp.width), i64::from(bmp.height));

    // write_px32 writes any 32-bit layout without a table.
    let filled = if bmp.bit_count == 32 && bmp.palette.is_empty() {
        let put = |memory: &mut runtime::Memory, x: u32, y: u32, rgba: [u8; 4]| {
            write_px32(memory, &bmp, x, y, rgba)
        };
        fill_mesh(&mut ctx.memory, ulMode, &mesh, &verts, &clip, (bw, bh), put)
    } else {
        let mut target = super::anydepth::RgbPixels::new(&bmp);
        let put = |memory: &mut runtime::Memory, x: u32, y: u32, [r, g, b, _]: [u8; 4]| {
            target.put(memory, x, y, [r, g, b])
        };
        fill_mesh(&mut ctx.memory, ulMode, &mesh, &verts, &clip, (bw, bh), put)
    };
    if !filled {
        return false;
    }
    pin.release(ctx);
    true
}

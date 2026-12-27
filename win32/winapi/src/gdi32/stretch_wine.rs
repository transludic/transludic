// SPDX-License-Identifier: LGPL-2.1-or-later
//! Wine's StretchBlt geometry, ported (contained here so it can be replaced as a unit):
//! the visible rectangles and the mirrored-overhang destination shift (dlls/win32u/bitblt.c
//! get_vis_rectangles, intersect_vis_rectangles), the 1-wide trim and the copy-or-stretch choice
//! (dibdrv_StretchBlt, dibdrv_PutImage) and calc_1d_stretch_params' Bresenham walk of one axis
//! (dlls/win32u/dibdrv/bitblt.c, with shrink_row/stretch_row's choice of source pixels from
//! dlls/win32u/dibdrv/primitives.c), and the DC's stretch mode that drives it (dlls/gdi32/dc.c
//! SetStretchBltMode, GetStretchBltMode). Copyright the Wine project authors; LGPL-2.1-or-later.
// provenance-file: wine-port dlls/win32u/bitblt.c get_vis_rectangles, intersect_vis_rectangles, nulldrv_StretchBlt; dlls/win32u/dibdrv/bitblt.c dibdrv_StretchBlt, dibdrv_PutImage, calc_1d_stretch_params, stretch_bitmapinfo; dlls/win32u/dibdrv/primitives.c stretch_row_*, shrink_row_*; dlls/gdi32/dc.c SetStretchBltMode, GetStretchBltMode; dlls/win32u/dib.c nulldrv_StretchDIBits (LGPL-2.1-or-later)

// provenance: wine-port dlls/gdi32/dc.c SetStretchBltMode, GetStretchBltMode (LGPL-2.1-or-later)
/// SetStretchBltMode: the DC's previous mode. A mode outside BLACKONWHITE..=HALFTONE is 0 with
/// ERROR_INVALID_PARAMETER, an unknown DC 0. StretchBlt shrinks by it (bitmap.rs).
// Wine: dlls/gdi32/dc.c SetStretchBltMode (mode <= 0 || mode > MAXSTRETCHBLTMODE:
// ERROR_INVALID_PARAMETER, 0; no DC attributes: 0; else the old dc_attr->stretch_blt_mode)
#[win32_derive::dllexport(nolock)]
pub fn SetStretchBltMode(_ctx: &mut runtime::Context, hdc: super::HDC, mode: i32) -> i32 {
    if !(super::BLACKONWHITE..=super::HALFTONE).contains(&mode) {
        crate::kernel32::set_last_error(87); // ERROR_INVALID_PARAMETER
        return 0;
    }
    match super::lock().dcs.get_mut(hdc) {
        Some(dc) => std::mem::replace(&mut dc.stretch_mode, mode),
        None => 0,
    }
}

/// GetStretchBltMode: the DC's mode (BLACKONWHITE until set), 0 for an unknown DC.
// Wine: dlls/gdi32/dc.c GetStretchBltMode (dc_attr->stretch_blt_mode, 0 without a DC)
#[win32_derive::dllexport(nolock)]
pub fn GetStretchBltMode(_ctx: &mut runtime::Context, hdc: super::HDC) -> i32 {
    super::lock().dcs.get(hdc).map_or(0, |dc| dc.stretch_mode)
}

// provenance: wine-port dlls/win32u/bitblt.c get_vis_rectangles, intersect_vis_rectangles (LGPL-2.1-or-later)
/// One axis of a blit after Wine's visible-rectangle step: the destination start (moved for a
/// mirrored stretch whose source sticks out of its bitmap: there "the destination area isn't
/// flipped"), and the visible destination and source ranges [lo, hi) that the copy or the
/// stretch is clipped to. None: nothing of the axis is visible (Wine draws nothing, TRUE).
#[derive(Debug, Clone, Copy, PartialEq)]
struct Axis {
    dst_x: i128,
    dst_vis: (i128, i128),
    src_vis: (i128, i128),
}

/// get_bounding_rect along one axis: a negative size covers x + size + 1 ..= x.
fn bounding(x: i128, size: i128) -> (i128, i128) {
    if size < 0 {
        (
            x.saturating_add(size).saturating_add(1),
            x.saturating_add(1),
        )
    } else {
        (x, x.saturating_add(size))
    }
}

fn intersect(a: (i128, i128), b: (i128, i128)) -> Option<(i128, i128)> {
    let r = (a.0.max(b.0), a.1.min(b.1));
    (r.0 < r.1).then_some(r)
}

/// C's int division (truncating toward zero), 0 for a zero divisor.
fn cdiv(a: i128, b: i128) -> i128 {
    a.checked_div(b).unwrap_or(0)
}

// Wine: dlls/win32u/bitblt.c get_vis_rectangles (each rectangle from get_bounding_rect,
// clipped to its device: clip_visrect, clip_device_rect) -> intersect_vis_rectangles (without
// stretching: the source's visible part moved onto the destination's and intersected; with
// stretching: the source's visible part mapped into destination units, the mirrored-overhang
// shift of dst->x, widened by one each side, intersected with the destination's, then mapped
// back the same way to clip the source's)
fn vis_axis(
    stretching: bool,
    dx: i128,
    dw: i128,
    dsize: i128,
    sx: i128,
    sw: i128,
    ssize: i128,
) -> Option<Axis> {
    let dvis = intersect(bounding(dx, dw), (0, dsize))?;
    let svis = intersect(bounding(sx, sw), (0, ssize))?;
    if !stretching {
        let off = dx.saturating_sub(sx);
        let d = intersect(
            (svis.0.saturating_add(off), svis.1.saturating_add(off)),
            dvis,
        )?;
        return Some(Axis {
            dst_x: dx,
            dst_vis: d,
            src_vis: (d.0.saturating_sub(off), d.1.saturating_sub(off)),
        });
    }
    // The source's visible part in destination units.
    let off = sx.saturating_neg().saturating_sub(i128::from(sw < 0));
    let a = cdiv(svis.0.saturating_add(off).saturating_mul(dw), sw);
    let b = cdiv(svis.1.saturating_add(off).saturating_mul(dw), sw);
    let (l, r) = (a.min(b), a.max(b));
    let dx =
        if sw < 0 && dw > 0 && (sx.saturating_add(sw).saturating_add(1) < svis.0 || sx > svis.1) {
            dx.saturating_add(dw.saturating_sub(r)).saturating_sub(l)
        } else if sw > 0 && dw < 0 && (sx < svis.0 || sx.saturating_add(sw) > svis.1) {
            dx.saturating_sub(r.saturating_sub(dw.saturating_sub(l)))
        } else {
            dx
        };
    let widened = (
        l.saturating_add(dx).saturating_sub(1),
        r.saturating_add(dx).saturating_add(1),
    );
    let dvis = intersect(widened, dvis)?;
    // Back to source units, to clip the source.
    let off = dx.saturating_neg().saturating_sub(i128::from(dw < 0));
    let a = sx.saturating_add(cdiv(dvis.0.saturating_add(off).saturating_mul(sw), dw));
    let b = sx.saturating_add(cdiv(dvis.1.saturating_add(off).saturating_mul(sw), dw));
    let widened = (a.min(b).saturating_sub(1), a.max(b).saturating_add(1));
    let svis = intersect(widened, svis)?;
    Some(Axis {
        dst_x: dx,
        dst_vis: dvis,
        src_vis: svis,
    })
}

/// How a StretchBlt draws: for each destination column and row the blit reaches, the source
/// pixels that land on it (Span), and how a run of several is folded (`combine`: Some(true)
/// ANDs, Some(false) ORs, None takes one pixel).
pub(super) struct Plan {
    pub cols: Vec<Span>,
    pub rows: Vec<Span>,
    pub combine: Option<bool>,
    /// The stretch path (stretch_bitmapinfo), not a copy.
    pub stretch: bool,
}

// provenance: wine-port dlls/win32u/bitblt.c NtGdiStretchBlt, nulldrv_StretchBlt; dlls/win32u/dibdrv/bitblt.c dibdrv_StretchBlt, dibdrv_PutImage, stretch_bitmapinfo (LGPL-2.1-or-later)
/// The plan of a StretchBlt from (xs, ys, ws, hs) of a `src_w` x `src_h` bitmap to (xd, yd, wd,
/// hd) of a `dst_w` x `dst_h` one, in stretch mode `mode`; None draws nothing.
// Wine: dlls/win32u/bitblt.c NtGdiStretchBlt -> get_vis_rectangles (the signed sizes differing on
// either axis is "stretching") -> dibdrv/bitblt.c dibdrv_StretchBlt (a 1-wide/high destination
// drops a source column/row: `if (dst->width == 1 && src->width > 1) src->width--`) ->
// nulldrv_StretchBlt -> dibdrv_PutImage: sizes now equal on both axes copy dst->visrect from
// src->visrect's origin (copy_rect); otherwise stretch_bitmapinfo walks each axis
// (calc_1d_stretch_params, clipped to both visible rectangles by clip_line), a shrunk run
// folded by the mode (shrink_row: AND for BLACKONWHITE, OR for WHITEONBLACK, the last pixel for
// COLORONCOLOR; rows of a run likewise, COLORONCOLOR keeping the first)
pub(super) fn plan(
    dst: (i32, i32, i32, i32),
    src: (i32, i32, i32, i32),
    dst_size: (u32, u32),
    src_size: (u32, u32),
    mode: i32,
) -> Option<Plan> {
    plan_inner(dst, src, dst_size, src_size, mode, true)
}

// provenance: wine-port dlls/win32u/dibdrv/bitblt.c dibdrv_PutImage, stretch_bitmapinfo (LGPL-2.1-or-later)
/// The plan of a PutImage (StretchDIBits' drawing step): plan's visible rectangles and copy or
/// stretch, without dibdrv_StretchBlt's 1-wide trim (nulldrv_StretchDIBits trims for itself,
/// before the visible rectangles: stretch_dibits_coords).
pub(super) fn plan_put(
    dst: (i32, i32, i32, i32),
    src: (i32, i32, i32, i32),
    dst_size: (u32, u32),
    src_size: (u32, u32),
    mode: i32,
) -> Option<Plan> {
    plan_inner(dst, src, dst_size, src_size, mode, false)
}

fn plan_inner(
    (xd, yd, wd, hd): (i32, i32, i32, i32),
    (xs, ys, ws, hs): (i32, i32, i32, i32),
    (dst_w, dst_h): (u32, u32),
    (src_w, src_h): (u32, u32),
    mode: i32,
    trim: bool,
) -> Option<Plan> {
    let (i, u) = (|v: i32| i128::from(v), |v: u32| i128::from(v));
    let stretching = wd != ws || hd != hs;
    let x = vis_axis(stretching, i(xd), i(wd), u(dst_w), i(xs), i(ws), u(src_w))?;
    let y = vis_axis(stretching, i(yd), i(hd), u(dst_h), i(ys), i(hs), u(src_h))?;
    let ws = if trim && wd == 1 && ws > 1 {
        ws.saturating_sub(1)
    } else {
        ws
    };
    let hs = if trim && hd == 1 && hs > 1 {
        hs.saturating_sub(1)
    } else {
        hs
    };
    if ws == wd && hs == hd {
        let copy = |a: &Axis, size: u32| -> Vec<Span> {
            let mut out = Vec::new();
            let mut d = a.dst_vis.0;
            while d < a.dst_vis.1 {
                let s = a.src_vis.0.saturating_add(d.saturating_sub(a.dst_vis.0));
                if s >= a.src_vis.1 {
                    // copy_rect's extent is the (widened) destination's, so Wine reads on past
                    // the source's visible range: past the row's end into the next row's first
                    // pixels (probe trim_copy_overread), or past the bitmap. Not read here.
                    crate::faked::faked!(
                        "gdi32",
                        "StretchBlt trimmed to a copy: the pixels Wine reads past the source's visible range (the next row's) are left"
                    );
                    break;
                }
                if let (Ok(dst), Ok(src)) = (u32::try_from(d), u32::try_from(s))
                    && src < size
                {
                    out.push(Span {
                        dst,
                        first: src,
                        last: src,
                    });
                }
                d = d.saturating_add(1);
            }
            out
        };
        return Some(Plan {
            cols: copy(&x, src_w),
            rows: copy(&y, src_h),
            combine: None,
            stretch: false,
        });
    }
    let axis = |a: &Axis, dlen: i32, s0: i32, slen: i32| {
        stretch_axis(
            a.dst_x,
            i128::from(dlen),
            a.dst_vis,
            i128::from(s0),
            i128::from(slen),
            a.src_vis,
        )
    };
    Some(Plan {
        cols: axis(&x, wd, xs, ws),
        rows: axis(&y, hd, ys, hs),
        combine: match mode {
            super::BLACKONWHITE => Some(true),
            super::WHITEONBLACK => Some(false),
            _ => None,
        },
        stretch: true,
    })
}

/// The source rows a destination row reads: every row of a shrunk run when they are folded,
/// else the run's first.
pub(super) fn run_rows(r: &Span, combine: Option<bool>) -> Vec<u32> {
    match combine {
        Some(_) => span_coords(r).collect(),
        None => vec![r.first],
    }
}

/// One destination pixel from the source row `px` (pixel at a column): `prev` is what the
/// earlier rows of the run left there (None for the first row).
pub(super) fn fold_pixel(
    c: &Span,
    px: impl Fn(u32) -> [u8; 4],
    combine: Option<bool>,
    prev: Option<[u8; 4]>,
) -> [u8; 4] {
    match combine {
        None => px(c.last),
        Some(and) => {
            let mut acc = prev.unwrap_or(if and { [0xff; 4] } else { [0; 4] });
            for x in span_coords(c) {
                for (a, b) in acc.iter_mut().zip(px(x)) {
                    *a = if and { *a & b } else { *a | b };
                }
            }
            acc
        }
    }
}

/// One axis of a stretch: for each destination coordinate the blit reaches, the source
/// coordinates that land on it, in the order Wine visits them (`first`, `last`: the same
/// pixel when the axis stretches or is 1:1; a run when it shrinks).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Span {
    pub dst: u32,
    pub first: u32,
    pub last: u32,
}

/// The source run for destination step `t` of a shrinking axis: the steps j (0..dx) whose
/// destination step is t, d_j = floor(((2j + 1) dy - 1) / (2 dx)); jf(t) is the first j with
/// d_j >= t.
fn shrink_first(t: i128, dx: i128, dy: i128) -> i128 {
    // ceil((2 dx t + 1 - dy) / (2 dy)), at least 0. (dx, dy, t: below 2^33, so nothing here
    // comes near i128's range; saturating all the same.)
    let a = dx
        .saturating_mul(2)
        .saturating_mul(t)
        .saturating_add(1)
        .saturating_sub(dy);
    let b = dy.saturating_mul(2);
    a.saturating_neg()
        .checked_div_euclid(b)
        .map_or(0, i128::saturating_neg)
        .max(0)
}

/// Wine's 1-d stretch of a blit's axis (dlls/win32u/dibdrv/bitblt.c calc_1d_stretch_params, a
/// Bresenham line from (src, dst) to (src + src_len, dst + dst_len) without its end point,
/// clipped by clip_line to the visible ranges): `d0`/`dst_len` and `s0`/`src_len` as Wine has
/// them (a negative length mirrors), `[dlo, dhi)`/`[slo, shi)` the visible destination and source.
/// The error terms (start 3 dy - 2 dx, then + 2 dy - 2 dx on a step, + 2 dy otherwise) give
/// step k of a stretch the source step floor(((2k + 1) dx - 1) / (2 dy)): computed directly here
/// for the visible coordinates only, so a guest's huge sizes cost nothing.
fn stretch_axis(
    d0: i128,
    dst_len: i128,
    (dlo, dhi): (i128, i128),
    s0: i128,
    src_len: i128,
    (slo, shi): (i128, i128),
) -> Vec<Span> {
    let (dy, dx) = (dst_len.abs(), src_len.abs());
    let dinc: i128 = if dst_len < 0 { -1 } else { 1 };
    let sinc: i128 = if src_len < 0 { -1 } else { 1 };
    let mut out = Vec::new();
    if dx == 0 || dy == 0 {
        return out;
    }
    // The destination steps t (0..dy) whose coordinate d0 + t * dinc is inside [dlo, dhi).
    let (t_lo, t_hi) = if dinc > 0 {
        (
            dlo.saturating_sub(d0).max(0),
            dhi.saturating_sub(d0).min(dy),
        )
    } else {
        (
            d0.saturating_sub(dhi).saturating_add(1).max(0),
            d0.saturating_sub(dlo).saturating_add(1).min(dy),
        )
    };
    // The source steps j (0..dx) whose coordinate is inside [slo, shi).
    let (j_lo, j_hi) = if sinc > 0 {
        (
            slo.saturating_sub(s0).max(0),
            shi.saturating_sub(s0).min(dx),
        )
    } else {
        (
            s0.saturating_sub(shi).saturating_add(1).max(0),
            s0.saturating_sub(slo).saturating_add(1).min(dx),
        )
    };
    let mut t = t_lo;
    while t < t_hi {
        let (first, last) = if dx <= dy {
            // Stretch (or 1:1): one source step per destination step.
            let j = t
                .saturating_mul(2)
                .saturating_add(1)
                .saturating_mul(dx)
                .saturating_sub(1)
                .checked_div_euclid(dy.saturating_mul(2))
                .unwrap_or(0);
            (j, j)
        } else {
            // Shrink: the run of source steps that land on this one.
            (
                shrink_first(t, dx, dy),
                shrink_first(t.saturating_add(1), dx, dy).saturating_sub(1),
            )
        };
        let (first, last) = (first.max(j_lo), last.min(j_hi.saturating_sub(1)));
        if first <= last {
            let at = |j: i128| u32::try_from(s0.saturating_add(j.saturating_mul(sinc))).ok();
            if let (Ok(dst), Some(first), Some(last)) = (
                u32::try_from(d0.saturating_add(t.saturating_mul(dinc))),
                at(first),
                at(last),
            ) {
                out.push(Span { dst, first, last });
            }
        }
        t = t.saturating_add(1);
    }
    out
}

/// The source coordinates of a span, from its first to its last.
fn span_coords(s: &Span) -> impl Iterator<Item = u32> {
    let (lo, hi) = if s.first <= s.last {
        (s.first, s.last)
    } else {
        (s.last, s.first)
    };
    lo..=hi
}

// provenance: wine-port dlls/win32u/dib.c nulldrv_StretchDIBits (LGPL-2.1-or-later)
/// StretchDIBits' rectangles: the destination `dst` (device units) and the source `src` (as the
/// caller gave it) adjusted as Wine's nulldrv_StretchDIBits does before drawing; the source then
/// counts rows from the image's top. None: the source rectangle misses the image (StretchDIBits
/// draws nothing and returns 0).
// Wine: dlls/win32u/dib.c nulldrv_StretchDIBits: the 1-wide/high trim (unless a SRCCOPY that
// stretches or doesn't start at the origin), a rop other than SRCCOPY un-mirrors an axis whose
// sizes are equal and negative ("off-by-one, but that's what Windows does"), the source y
// measured from the bottom for a bottom-up image (and for a top-down one in a SRCCOPY that
// stretches or doesn't start at the origin), the clamp of a source far outside, then the
// source's bounding rectangle intersected with the image.
pub(super) fn stretch_dibits_coords(
    dst: (i32, i32, i32, i32),
    (xs, ys, ws, hs): (i32, i32, i32, i32),
    (bi_width, bi_height): (i32, i32),
    srccopy: bool,
) -> Option<((i32, i32, i32, i32), (i32, i32, i32, i32))> {
    let (mut dx, mut dy, mut dw, mut dh) = dst;
    let (mut sx, mut sy, mut sw, mut sh) = (xs, ys, ws, hs);
    let height = bi_height.saturating_abs();
    let top_down = bi_height < 0;
    let from_origin = sx == 0 && sy == 0 && sw == dw && sh == dh;
    if !srccopy || from_origin {
        if dw == 1 && sw > 1 {
            sw = sw.saturating_sub(1);
        }
        if dh == 1 && sh > 1 {
            sh = sh.saturating_sub(1);
        }
    }
    if !srccopy {
        if dw < 0 && dw == sw {
            dx = dx.saturating_add(dw);
            sx = sx.saturating_add(sw);
            dw = dw.saturating_neg();
            sw = sw.saturating_neg();
        }
        if dh < 0 && dh == sh {
            dy = dy.saturating_add(dh);
            sy = sy.saturating_add(sh);
            dh = dh.saturating_neg();
            sh = sh.saturating_neg();
        }
    }
    if !top_down || (srccopy && !from_origin) {
        sy = height.saturating_sub(sy).saturating_sub(sh);
    }
    if sy >= height && sy.saturating_add(sh).saturating_add(1) < height {
        sy = height.saturating_sub(1);
    } else if sy > 0 && sy.saturating_add(sh).saturating_add(1) < 0 {
        sy = sh.saturating_neg().saturating_sub(1);
    }
    let i = |v: i32| i128::from(v);
    intersect(bounding(i(sx), i(sw)), (0, i(bi_width)))?;
    intersect(bounding(i(sy), i(sh)), (0, i(height)))?;
    Some(((dx, dy, dw, dh), (sx, sy, sw, sh)))
}

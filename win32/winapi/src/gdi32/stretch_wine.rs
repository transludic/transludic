// SPDX-License-Identifier: LGPL-2.1-or-later
//! Wine's StretchBlt geometry, ported (contained here so it can be replaced as a unit):
//! intersect_vis_rectangles' destination shift for a mirrored blit that overhangs its source
//! (dlls/win32u/bitblt.c) and calc_1d_stretch_params' Bresenham walk of one axis
//! (dlls/win32u/dibdrv/bitblt.c, with shrink_row/stretch_row's choice of source pixels from
//! dlls/win32u/dibdrv/primitives.c), and the DC's stretch mode that drives it (dlls/gdi32/dc.c
//! SetStretchBltMode, GetStretchBltMode). Copyright the Wine project authors; LGPL-2.1-or-later.
// provenance: wine-port dlls/win32u/bitblt.c intersect_vis_rectangles; dlls/win32u/dibdrv/bitblt.c calc_1d_stretch_params, stretch_bitmapinfo; dlls/win32u/dibdrv/primitives.c stretch_row_*, shrink_row_* (LGPL-2.1-or-later)

// provenance: wine-port dlls/gdi32/dc.c SetStretchBltMode, GetStretchBltMode (LGPL-2.1-or-later)
/// SetStretchBltMode: the DC's previous mode. A mode outside BLACKONWHITE..=HALFTONE is 0 with
/// ERROR_INVALID_PARAMETER, an unknown DC 0. StretchBlt shrinks by it (bitmap.rs).
// Wine: dlls/gdi32/dc.c SetStretchBltMode (mode <= 0 || mode > MAXSTRETCHBLTMODE:
// ERROR_INVALID_PARAMETER, 0; no DC attributes: 0; else the old dc_attr->stretch_blt_mode)
#[win32_derive::dllexport]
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
#[win32_derive::dllexport]
pub fn GetStretchBltMode(_ctx: &mut runtime::Context, hdc: super::HDC) -> i32 {
    super::lock().dcs.get(hdc).map_or(0, |dc| dc.stretch_mode)
}

// provenance: wine-port dlls/win32u/bitblt.c intersect_vis_rectangles (LGPL-2.1-or-later)
/// The destination start of one axis after Wine's correction for a mirrored blit whose source
/// rectangle sticks out of the source bitmap: there "the destination area isn't flipped", so
/// the destination start moves (`dst_x += (dst_w - R) - L`, or `dst_x -= R - (dst_w - L)` the
/// other way round), L..R being the visible source range mapped into destination units.
/// Applies only to a stretching blit (the signed sizes differ on either axis), as Wine's does.
// Wine: dlls/win32u/bitblt.c intersect_vis_rectangles (its "stretching" branch), the source's
// visible rectangle from get_bounding_rect clipped by clip_device_rect to the bitmap
pub(super) fn mirror_shift(dst_x: i32, dst_w: i32, src_x: i32, src_w: i32, src_size: u32) -> i32 {
    let (dx, dw) = (i64::from(dst_x), i64::from(dst_w));
    let (sx, sw) = (i64::from(src_x), i64::from(src_w));
    // get_bounding_rect: a negative width covers x + w + 1 ..= x.
    let (l, r) = if sw < 0 {
        (
            sx.saturating_add(sw).saturating_add(1),
            sx.saturating_add(1),
        )
    } else {
        (sx, sx.saturating_add(sw))
    };
    let (l, r) = (l.max(0), r.min(i64::from(src_size)));
    if l >= r {
        return dst_x;
    }
    // The visible source range in destination units (C's truncating division, as Wine's).
    let off = sx.saturating_neg().saturating_sub(i64::from(sw < 0));
    let scale = |v: i64| {
        v.saturating_add(off)
            .saturating_mul(dw)
            .checked_div(sw)
            .unwrap_or(0)
    };
    let (a, b) = (scale(l), scale(r));
    let (ml, mr) = (a.min(b), a.max(b));
    let shift = if sw < 0 && dw > 0 && (sx.saturating_add(sw).saturating_add(1) < l || sx > r) {
        dw.saturating_sub(mr).saturating_sub(ml)
    } else if sw > 0 && dw < 0 && (sx < l || sx.saturating_add(sw) > r) {
        mr.saturating_sub(dw.saturating_sub(ml)).saturating_neg()
    } else {
        0
    };
    i32::try_from(dx.saturating_add(shift)).unwrap_or(dst_x)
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
/// clipped to both bitmaps by clip_line): `dst_start`/`dst_len` and `src_start`/`src_len` as
/// the program passed them (a negative length mirrors), `dst_size`/`src_size` the bitmaps'.
/// The error terms (start 3 dy - 2 dx, then + 2 dy - 2 dx on a step, + 2 dy otherwise) give
/// step k of a stretch the source step floor(((2k + 1) dx - 1) / (2 dy)): computed directly here
/// for the visible coordinates only, so a guest's huge sizes cost nothing.
pub(super) fn stretch_axis(
    dst_start: i32,
    dst_len: i32,
    dst_size: u32,
    src_start: i32,
    src_len: i32,
    src_size: u32,
) -> Vec<Span> {
    let (d0, s0) = (i128::from(dst_start), i128::from(src_start));
    let (dy, dx) = (i128::from(dst_len).abs(), i128::from(src_len).abs());
    let dinc: i128 = if dst_len < 0 { -1 } else { 1 };
    let sinc: i128 = if src_len < 0 { -1 } else { 1 };
    let (dsize, ssize) = (i128::from(dst_size), i128::from(src_size));
    let mut out = Vec::new();
    if dx == 0 || dy == 0 {
        return out;
    }
    // The destination steps t (0..dy) whose coordinate d0 + t * dinc is inside the bitmap.
    let (t_lo, t_hi) = if dinc > 0 {
        (d0.saturating_neg().max(0), dsize.saturating_sub(d0).min(dy))
    } else {
        (
            d0.saturating_sub(dsize).saturating_add(1).max(0),
            d0.saturating_add(1).min(dy),
        )
    };
    // The source steps j (0..dx) whose coordinate is inside the source bitmap.
    let (j_lo, j_hi) = if sinc > 0 {
        (s0.saturating_neg().max(0), ssize.saturating_sub(s0).min(dx))
    } else {
        (
            s0.saturating_sub(ssize).saturating_add(1).max(0),
            s0.saturating_add(1).min(dx),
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
pub(super) fn span_coords(s: &Span) -> impl Iterator<Item = u32> {
    let (lo, hi) = if s.first <= s.last {
        (s.first, s.last)
    } else {
        (s.last, s.first)
    };
    lo..=hi
}

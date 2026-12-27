// SPDX-License-Identifier: LGPL-2.1-or-later
// provenance-file: wine-port dlls/win32u/dibdrv/graphics.c ellipse_first_quadrant, find_intersection, get_arc_points, dibdrv_RoundRect (LGPL-2.1-or-later)
// Wine 12.0-rc1 dlls/win32u/dibdrv/graphics.c:
//   Copyright 2011 Huw Davies
// This file is under the GNU Lesser General Public License, version 2.1 or (at your option)
// any later version, as Wine is (LICENSES/LGPL-2.1-or-later.txt).
//! GDI ellipse, arc, and rounded-rectangle outline geometry helpers ported from Wine's
//! `dlls/win32u/dibdrv/graphics.c`. Contained here so they can be replaced as a unit.

use crate::{POINT, RECT};

/// Integer first-quadrant ellipse lattice points inside `[0, w - 1] x [0, h - 1]`, walking from
/// `(w - 1, h / 2)` monotonically down to `x = w / 2` and up to `y = h - 1`.
/// Returns `None` if dimensions are too large or host memory cannot be reserved.
pub(super) fn zingl_ellipse_quadrant(w: i64, h: i64) -> Option<Vec<(i64, i64)>> {
    const MAX_PERIM_SUM: i64 = 2_000_000;
    if w <= 0 || h <= 0 {
        return Some(Vec::new());
    }
    let bound = w.saturating_add(h);
    if bound > MAX_PERIM_SUM {
        return None;
    }
    let cap = usize::try_from((bound >> 1).saturating_add(2)).ok()?;
    let mut out = Vec::new();
    out.try_reserve(cap).ok()?;

    let a = i128::from(w.saturating_sub(1));
    let b = i128::from(h.saturating_sub(1));
    let odd_b = b & 1;
    let step_x = 8i128.saturating_mul(b).saturating_mul(b);
    let step_y = 8i128.saturating_mul(a).saturating_mul(a);
    let mut dx = 4i128
        .saturating_mul(b)
        .saturating_mul(b)
        .saturating_mul(1i128.saturating_sub(a));
    let mut dy = 4i128
        .saturating_mul(a)
        .saturating_mul(a)
        .saturating_mul(1i128.saturating_add(odd_b));
    let mut err = dx
        .saturating_add(dy)
        .saturating_add(a.saturating_mul(a).saturating_mul(odd_b));

    let mut x = w.saturating_sub(1);
    let mut y = h >> 1;
    let stop_x = w >> 1;
    while x >= stop_x {
        out.push((x, y));
        let e2 = err.saturating_mul(2);
        if e2 >= dx {
            x = x.saturating_sub(1);
            dx = dx.saturating_add(step_x);
            err = err.saturating_add(dx);
        }
        if e2 <= dy {
            y = y.saturating_add(1);
            dy = dy.saturating_add(step_y);
            err = err.saturating_add(dy);
        }
    }
    // Tall/thin ellipses (w < h) reach stop_x before y reaches h - 1; complete the vertical tip.
    let end_y = h.saturating_sub(1);
    let last_y = out.last().map_or(y.saturating_sub(1), |&(_, ly)| ly);
    for ty in last_y.saturating_add(1)..=end_y {
        out.push((stop_x, ty));
    }
    Some(out)
}

/// Build the closed `RoundRect` outline polygon by reflecting the first-quadrant corner
/// horizontally and vertically around the rectangle's axes of symmetry (skipping shared odd
/// midpoints) and deduplicating consecutive coincident vertices.
pub(super) fn round_rect_outline(
    rect: RECT,
    w: i64,
    h: i64,
    ew: i64,
    eh: i64,
    quad: &[(i64, i64)],
    clockwise: bool,
) -> Option<Vec<POINT>> {
    let mut ring: Vec<POINT> = Vec::new();
    let ring_cap = quad.len().saturating_mul(4);
    ring.try_reserve(ring_cap).ok()?;
    for &(qx, qy) in quad {
        let px = i64::from(rect.right).saturating_sub(ew).saturating_add(qx);
        let py = if clockwise {
            i64::from(rect.bottom).saturating_sub(eh).saturating_add(qy)
        } else {
            i64::from(rect.top)
                .saturating_add(eh)
                .saturating_sub(1)
                .saturating_sub(qy)
        };
        ring.push(POINT {
            x: i32::try_from(px).unwrap_or(i32::MAX),
            y: i32::try_from(py).unwrap_or(i32::MAX),
        });
    }
    let x_sum = i64::from(rect.left)
        .saturating_add(i64::from(rect.right))
        .saturating_sub(1);
    let skip_x = usize::from((ew & 1) != 0 && ew == w);
    let first_half_end = ring.len().saturating_sub(skip_x);
    for i in (0..first_half_end).rev() {
        if let Some(&p) = ring.get(i) {
            let mx = x_sum.saturating_sub(i64::from(p.x));
            ring.push(POINT {
                x: i32::try_from(mx).unwrap_or(i32::MAX),
                y: p.y,
            });
        }
    }
    let y_sum = i64::from(rect.top)
        .saturating_add(i64::from(rect.bottom))
        .saturating_sub(1);
    let skip_y = usize::from((eh & 1) != 0 && eh == h);
    let vert_half_end = ring.len().saturating_sub(skip_y);
    for i in (0..vert_half_end).rev() {
        if let Some(&p) = ring.get(i) {
            let my = y_sum.saturating_sub(i64::from(p.y));
            ring.push(POINT {
                x: p.x,
                y: i32::try_from(my).unwrap_or(i32::MAX),
            });
        }
    }
    let mut clean: Vec<POINT> = Vec::new();
    clean.try_reserve(ring.len()).ok()?;
    for pt in ring {
        if clean.last().is_none_or(|p| p.x != pt.x || p.y != pt.y) {
            clean.push(pt);
        }
    }
    if clean.len() > 1
        && let (Some(&first), Some(&last)) = (clean.first(), clean.last())
        && first.x == last.x
        && first.y == last.y
    {
        clean.pop();
    }
    Some(clean)
}

/// Maps a radial direction `(dx, dy)` (with positive `dy` in the travel direction of Q0) to an
/// index in `0..4 * rel.len()` around the symmetric integer ellipse perimeter.
fn ellipse_ray_index(rel: &[(i64, i64)], dx: i64, dy: i64) -> usize {
    let n = rel.len();
    let (dx128, dy128) = (i128::from(dx), i128::from(dy));
    if dy128 >= 0 {
        if dx128 >= 0 {
            for (k, &(rx, ry)) in rel.iter().enumerate() {
                if i128::from(rx).saturating_mul(dy128) <= i128::from(ry).saturating_mul(dx128) {
                    return k;
                }
            }
            return n;
        }
        let neg_dx = dx128.saturating_neg();
        for (k, &(rx, ry)) in rel.iter().enumerate() {
            if i128::from(rx).saturating_mul(dy128) < i128::from(ry).saturating_mul(neg_dx) {
                return n.saturating_mul(2).saturating_sub(k);
            }
        }
        return n;
    }
    let neg_dy = dy128.saturating_neg();
    if dx128 >= 0 {
        for (k, &(rx, ry)) in rel.iter().enumerate() {
            if i128::from(rx).saturating_mul(neg_dy) < i128::from(ry).saturating_mul(dx128) {
                return n.saturating_mul(4).saturating_sub(k);
            }
        }
        return n.saturating_mul(3);
    }
    let neg_dx = dx128.saturating_neg();
    for (k, &(rx, ry)) in rel.iter().enumerate() {
        if i128::from(rx).saturating_mul(neg_dy) <= i128::from(ry).saturating_mul(neg_dx) {
            return n.saturating_mul(2).saturating_add(k);
        }
    }
    n.saturating_mul(3)
}

/// Computes the ordered perimeter vertices of an elliptical arc bounded by `rect` between radial
/// rays through `p1` and `p2`, returning `(points, is_full_turn)` or `None` on allocation failure.
pub(super) fn arc_points(
    rect: RECT,
    w: i64,
    h: i64,
    p1: POINT,
    p2: POINT,
    clockwise: bool,
) -> Option<(Vec<POINT>, bool)> {
    let quad = zingl_ellipse_quadrant(w, h)?;
    let n = quad.len();
    if n == 0 {
        return Some((Vec::new(), false));
    }
    let half_w = w >> 1;
    let half_h = h >> 1;
    let mut rel: Vec<(i64, i64)> = Vec::new();
    rel.try_reserve_exact(n).ok()?;
    for &(qx, qy) in &quad {
        rel.push((qx.saturating_sub(half_w), qy.saturating_sub(half_h)));
    }

    let total = n.saturating_mul(4);
    let left_i64 = i64::from(rect.left);
    let top_i64 = i64::from(rect.top);
    let right_m1 = i64::from(rect.right).saturating_sub(1);
    let bottom_m1 = i64::from(rect.bottom).saturating_sub(1);

    let perim_pt = |idx: usize| -> POINT {
        let wrapped = idx.checked_rem(total).unwrap_or(0);
        let q = wrapped.checked_div(n).unwrap_or(0);
        let k = wrapped.checked_rem(n).unwrap_or(0);
        let rev_k = n.saturating_sub(1).saturating_sub(k);
        let (rx, ry) = match q {
            0 | 2 => rel.get(k).copied().unwrap_or((0, 0)),
            _ => rel.get(rev_k).copied().unwrap_or((0, 0)),
        };
        let (px, py) = match (clockwise, q) {
            (true, 0) => (
                left_i64.saturating_add(half_w).saturating_add(rx),
                top_i64.saturating_add(half_h).saturating_add(ry),
            ),
            (true, 1) => (
                right_m1.saturating_sub(half_w).saturating_sub(rx),
                top_i64.saturating_add(half_h).saturating_add(ry),
            ),
            (true, 2) => (
                right_m1.saturating_sub(half_w).saturating_sub(rx),
                bottom_m1.saturating_sub(half_h).saturating_sub(ry),
            ),
            (true, _) => (
                left_i64.saturating_add(half_w).saturating_add(rx),
                bottom_m1.saturating_sub(half_h).saturating_sub(ry),
            ),
            (false, 0) => (
                left_i64.saturating_add(half_w).saturating_add(rx),
                bottom_m1.saturating_sub(half_h).saturating_sub(ry),
            ),
            (false, 1) => (
                right_m1.saturating_sub(half_w).saturating_sub(rx),
                bottom_m1.saturating_sub(half_h).saturating_sub(ry),
            ),
            (false, 2) => (
                right_m1.saturating_sub(half_w).saturating_sub(rx),
                top_i64.saturating_add(half_h).saturating_add(ry),
            ),
            (false, _) => (
                left_i64.saturating_add(half_w).saturating_add(rx),
                top_i64.saturating_add(half_h).saturating_add(ry),
            ),
        };
        POINT {
            x: i32::try_from(px).unwrap_or(i32::MAX),
            y: i32::try_from(py).unwrap_or(i32::MAX),
        }
    };

    let cx = left_i64.saturating_add(half_w);
    let cy = top_i64.saturating_add(half_h);
    let s_dx = i64::from(p1.x).saturating_sub(cx);
    let e_dx = i64::from(p2.x).saturating_sub(cx);
    let mut s_dy = i64::from(p1.y).saturating_sub(cy);
    let mut e_dy = i64::from(p2.y).saturating_sub(cy);
    if !clockwise {
        s_dy = s_dy.saturating_neg();
        e_dy = e_dy.saturating_neg();
    }

    let start_idx = ellipse_ray_index(&rel, s_dx, s_dy)
        .checked_rem(total)
        .unwrap_or(0);
    let end_idx = ellipse_ray_index(&rel, e_dx, e_dy)
        .checked_rem(total)
        .unwrap_or(0);
    let start_px = perim_pt(start_idx);
    let end_px = perim_pt(end_idx);

    // Wine: when start and end resolve to the same perimeter point (even from different rays),
    // draw the full ellipse rather than a single dot.
    let is_full_turn = start_idx == end_idx || (start_px.x == end_px.x && start_px.y == end_px.y);
    let span_end = if is_full_turn {
        start_idx.saturating_add(total)
    } else if end_idx < start_idx {
        end_idx.saturating_add(total)
    } else {
        end_idx
    };

    let mut pts: Vec<POINT> = Vec::new();
    let count_est = span_end.saturating_sub(start_idx).saturating_add(2);
    pts.try_reserve(count_est).ok()?;
    let last_i = if is_full_turn {
        span_end
    } else {
        span_end.saturating_add(1)
    };
    for i in start_idx..last_i {
        let pt = perim_pt(i);
        if pts.last().is_none_or(|p| p.x != pt.x || p.y != pt.y) {
            pts.push(pt);
        }
    }
    if is_full_turn
        && pts.len() > 1
        && let (Some(&first), Some(&last)) = (pts.first(), pts.last())
        && first.x == last.x
        && first.y == last.y
    {
        pts.pop();
    }
    Some((pts, is_full_turn))
}

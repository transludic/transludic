// SPDX-License-Identifier: Apache-2.0
//! Polygons to pixels: scan conversion of outlines with sub-pixel corners.
//!
//! A pixel belongs to a polygon when its centre does; device coordinate (x, y) is the centre of
//! pixel (x, y), and a centre exactly on an edge belongs to the polygon on its right or below it
//! (left and top edges in, right and bottom edges out). That is what the pixels Windows draws
//! for wide pens show (Wine's dlls/gdi32/tests/dib.c, "wide pen - flat caps, mitred", "square
//! caps, bevelled", "empty segments": a 9 wide line from x = 100 to 200 covers columns 100 to
//! 199, a 16 wide one at y = 100 rows 92 to 107).
//!
//! Corners are kept in sixteenths of a pixel, GDI's 28.4 device coordinates ("GDI Data Types",
//! learn.microsoft.com/windows-hardware/drivers/display/gdi-data-types: FIX). The work is bounded by
//! the clip box and the number of edges, whatever the coordinates.
// provenance-default: clean learn.microsoft.com SetPolyFillMode, "GDI Data Types"; Wine dlls/gdi32/tests/dib.c

/// A device rectangle: left, top, right, bottom, the last two excluded.
pub(crate) type Span = (i32, i32, i32, i32);

/// A corner in sixteenths of a pixel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Fix {
    pub x: i64,
    pub y: i64,
}

const ONE: i64 = 16;

impl Fix {
    /// The nearest sixteenth to device point (x, y). Far beyond any device coordinate the value
    /// saturates, and one that isn't a number is 0.
    pub(crate) fn new(x: f64, y: f64) -> Fix {
        const FAR: f64 = (1i64 << 44) as f64;
        let q = |v: f64| (v * ONE as f64 + 0.5).floor().clamp(-FAR, FAR) as i64;
        Fix { x: q(x), y: q(y) }
    }
}

/// How overlapping outlines fill (SetPolyFillMode: ALTERNATE fills between odd and even edges,
/// WINDING wherever the winding number isn't 0).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FillRule {
    Alternate,
    Winding,
}

/// An edge running down: from (x0, y0) to (x1, y1), y0 < y1, crossed in direction `dir`.
struct Edge {
    x0: i64,
    y0: i64,
    dx: i64,
    dy: i64,
    /// The rows whose centres it crosses.
    first: i64,
    end: i64,
    dir: i32,
}

/// The first row (or column) whose centre is at or past `v` sixteenths.
fn ceil_px(v: i64) -> i64 {
    v.saturating_add(ONE - 1) >> 4
}

impl Edge {
    fn new(a: Fix, b: Fix) -> Option<Edge> {
        let (top, bottom, dir) = match a.y.cmp(&b.y) {
            std::cmp::Ordering::Less => (a, b, 1),
            std::cmp::Ordering::Greater => (b, a, -1),
            std::cmp::Ordering::Equal => return None,
        };
        let (first, end) = (ceil_px(top.y), ceil_px(bottom.y));
        (first < end).then(|| Edge {
            x0: top.x,
            y0: top.y,
            dx: bottom.x.saturating_sub(top.x),
            dy: bottom.y.saturating_sub(top.y),
            first,
            end,
            dir,
        })
    }

    /// The first column whose centre is at or right of the edge in row `y`.
    fn column(&self, y: i64) -> i64 {
        // ceil((x0 + (16 y - y0) dx / dy) / 16), exactly.
        let down = i128::from(y.saturating_mul(ONE).saturating_sub(self.y0));
        let dy = i128::from(self.dy);
        let num = i128::from(self.x0)
            .saturating_mul(dy)
            .saturating_add(down.saturating_mul(i128::from(self.dx)));
        let den = dy.saturating_mul(i128::from(ONE));
        let floor = num.checked_div_euclid(den).unwrap_or(0);
        let up = i128::from(num.checked_rem_euclid(den).unwrap_or(0) != 0);
        i64::try_from(floor.saturating_add(up)).unwrap_or(0)
    }
}

/// The pixels of `polygons` (each closed from its last corner to its first) inside `clip`, as
/// disjoint rectangles from top to bottom; equal rows one below the other come as one.
pub(crate) fn fill_polygons(polygons: &[Vec<Fix>], rule: FillRule, clip: Span) -> Vec<Span> {
    let (cl, ct) = (i64::from(clip.0), i64::from(clip.1));
    let (cr, cb) = (i64::from(clip.2), i64::from(clip.3));
    let mut out: Vec<Span> = Vec::new();
    if cl >= cr || ct >= cb {
        return out;
    }
    let mut edges: Vec<Edge> = Vec::new();
    for poly in polygons {
        let Some(&last) = poly.last() else { continue };
        let mut from = last;
        for &to in poly {
            if let Some(e) = Edge::new(from, to).filter(|e| e.first < cb && e.end > ct) {
                edges.push(e);
            }
            from = to;
        }
    }
    edges.sort_unstable_by_key(|e| e.first);
    let mut waiting = edges.into_iter().peekable();
    let mut active: Vec<Edge> = Vec::new();
    let mut crossings: Vec<(i64, i32)> = Vec::new();
    // The rectangles still growing: out[grow..], all ending at row `y`.
    let mut grow = 0usize;
    let mut row: Vec<(i32, i32)> = Vec::new();
    let mut y = ct;
    while y < cb {
        while let Some(e) = waiting.next_if(|e| e.first <= y) {
            active.push(e);
        }
        active.retain(|e| e.end > y);
        if active.is_empty() {
            let Some(next) = waiting.peek() else { break };
            y = next.first.max(y.saturating_add(1));
            grow = out.len();
            continue;
        }
        crossings.clear();
        crossings.extend(active.iter().map(|e| (e.column(y), e.dir)));
        crossings.sort_unstable();
        row.clear();
        let mut count = 0i32;
        let mut start = 0i64;
        for &(x, dir) in &crossings {
            let inside = |n: i32| match rule {
                FillRule::Alternate => n & 1 != 0,
                FillRule::Winding => n != 0,
            };
            let was = inside(count);
            count = count.wrapping_add(match rule {
                FillRule::Alternate => 1,
                FillRule::Winding => dir,
            });
            match (was, inside(count)) {
                (false, true) => start = x,
                (true, false) => {
                    let (l, r) = (start.max(cl), x.min(cr));
                    if l < r
                        && let (Ok(l), Ok(r)) = (i32::try_from(l), i32::try_from(r))
                    {
                        match row.last_mut() {
                            Some(p) if p.1 >= l => p.1 = p.1.max(r),
                            _ => row.push((l, r)),
                        }
                    }
                }
                _ => {}
            }
        }
        let Ok(top) = i32::try_from(y) else { break };
        let bottom = top.saturating_add(1);
        let above = out.get_mut(grow..).unwrap_or_default();
        if above.len() == row.len()
            && above
                .iter()
                .zip(&row)
                .all(|(a, s)| a.3 == top && (a.0, a.2) == *s)
        {
            for a in above {
                a.3 = bottom;
            }
        } else {
            grow = out.len();
            out.extend(row.iter().map(|&(l, r)| (l, top, r, bottom)));
        }
        y = y.saturating_add(1);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn poly(p: &[(f64, f64)]) -> Vec<Fix> {
        p.iter().map(|&(x, y)| Fix::new(x, y)).collect()
    }

    const ALL: Span = (0, 0, 100, 100);

    #[test]
    fn left_and_top_edges_are_in_right_and_bottom_out() {
        let p = [poly(&[(2.0, 3.0), (6.0, 3.0), (6.0, 5.0), (2.0, 5.0)])];
        assert_eq!(fill_polygons(&p, FillRule::Winding, ALL), [(2, 3, 6, 5)]);
        let p = [poly(&[(1.5, 2.5), (6.5, 2.5), (6.5, 5.5), (1.5, 5.5)])];
        assert_eq!(fill_polygons(&p, FillRule::Alternate, ALL), [(2, 3, 7, 6)]);
    }

    #[test]
    fn overlaps_follow_the_rule_and_the_clip() {
        let a = poly(&[(0.0, 0.0), (10.0, 0.0), (10.0, 2.0), (0.0, 2.0)]);
        let b = poly(&[(4.0, 0.0), (6.0, 0.0), (6.0, 2.0), (4.0, 2.0)]);
        let both = [a, b];
        assert_eq!(
            fill_polygons(&both, FillRule::Winding, ALL),
            [(0, 0, 10, 2)]
        );
        assert_eq!(
            fill_polygons(&both, FillRule::Alternate, ALL),
            [(0, 0, 4, 2), (6, 0, 10, 2)]
        );
        assert_eq!(
            fill_polygons(&both, FillRule::Winding, (3, 1, 5, 9)),
            [(3, 1, 5, 2)]
        );
    }

    #[test]
    fn huge_corners_cost_no_more_than_the_clip_box() {
        let far = f64::from(i32::MAX);
        let p = [poly(&[(-far, -far), (far, -far), (far, far), (-far, far)])];
        assert_eq!(fill_polygons(&p, FillRule::Winding, ALL), [ALL]);
        // A far start above the clip and an empty run before the next polygon.
        let p = [
            poly(&[(1.0, 1.0), (2.0, 1.0), (2.0, 2.0), (1.0, 2.0)]),
            poly(&[(1.0, 90.0), (2.0, 90.0), (2.0, 91.0), (1.0, 91.0)]),
        ];
        assert_eq!(
            fill_polygons(&p, FillRule::Winding, ALL),
            [(1, 1, 2, 2), (1, 90, 2, 91)]
        );
        assert!(fill_polygons(&p, FillRule::Winding, (5, 5, 5, 50)).is_empty());
    }
}

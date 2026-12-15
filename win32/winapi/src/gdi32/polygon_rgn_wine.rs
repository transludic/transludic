// SPDX-License-Identifier: LGPL-2.1-or-later
//! Wine's polygon regions, ported (contained here so it can be replaced as a unit): the edge
//! table and its Bresenham walk, the active edge table and its winding subset, the scan-line
//! conversion into rectangles with each scan line's band coalesced into the one above
//! (dlls/win32u/region.c create_polypolygon_region, REGION_CreateEdgeTable,
//! REGION_InsertEdgeInET, REGION_loadAET, REGION_computeWAET, next_scanline, scan_convert,
//! REGION_Coalesce, bres_init_polygon, bres_incr_polygon) and NtGdiExtCreateRegion's transformed
//! rectangles (translate). Copyright the Wine project authors; LGPL-2.1-or-later.
// provenance-file: wine-port dlls/win32u/region.c create_polypolygon_region, REGION_CreateEdgeTable, REGION_InsertEdgeInET, REGION_loadAET, REGION_computeWAET, next_scanline, scan_convert, REGION_Coalesce, bres_init_polygon, bres_incr_polygon, translate, NtGdiExtCreateRegion (LGPL-2.1-or-later)

use crate::{
    POINT, RECT,
    region::{Region, RgnOp},
};

/// CreatePolyPolygonRgn's fill modes (wingdi.h).
const WINDING: i32 = 2;

/// bres_info: an edge's x on the current scan line and its integer Bresenham stepping.
#[derive(Clone, Copy, Default)]
struct Bres {
    minor_axis: i32,
    d: i32,
    m: i32,
    m1: i32,
    incr1: i32,
    incr2: i32,
}

/// bres_init_polygon (C's int arithmetic: wrapping; dy is never 0 here).
fn bres_init(dy: i32, x1: i32, x2: i32) -> Bres {
    let mut b = Bres {
        minor_axis: x1,
        ..Bres::default()
    };
    if dy == 0 {
        return b;
    }
    let dx = x2.wrapping_sub(x1);
    b.m = dx.checked_div(dy).unwrap_or(0);
    let two_dx = dx.wrapping_mul(2);
    let two_dy = dy.wrapping_mul(2);
    if dx < 0 {
        b.m1 = b.m.wrapping_sub(1);
        b.incr1 = two_dy.wrapping_mul(b.m1).wrapping_sub(two_dx);
        b.incr2 = two_dy.wrapping_mul(b.m).wrapping_sub(two_dx);
        b.d = two_dy
            .wrapping_mul(b.m)
            .wrapping_sub(two_dx)
            .wrapping_sub(two_dy);
    } else {
        b.m1 = b.m.wrapping_add(1);
        b.incr1 = two_dx.wrapping_sub(two_dy.wrapping_mul(b.m1));
        b.incr2 = two_dx.wrapping_sub(two_dy.wrapping_mul(b.m));
        b.d = two_dx.wrapping_sub(two_dy.wrapping_mul(b.m));
    }
    b
}

/// bres_incr_polygon.
fn bres_incr(b: &mut Bres) {
    let step = if b.m1 > 0 { b.d > 0 } else { b.d >= 0 };
    if step {
        b.minor_axis = b.minor_axis.wrapping_add(b.m1);
        b.d = b.d.wrapping_add(b.incr1);
    } else {
        b.minor_axis = b.minor_axis.wrapping_add(b.m);
        b.d = b.d.wrapping_add(b.incr2);
    }
}

/// edge_table_entry: the scan line it leaves at, its walk, its direction.
struct Edge {
    ymax: i32,
    bres: Bres,
    clockwise: bool,
    winding: bool,
}

/// EdgeTable: the edges by the scan line they start on (ascending), each bucket in x order.
struct EdgeTable {
    ymax: i32,
    ymin: i32,
    scanlines: Vec<(i32, Vec<usize>)>,
}

/// REGION_InsertEdgeInET: into its scan line's bucket, before the first edge at or right of it.
fn insert_edge(et: &mut EdgeTable, edges: &[Edge], e: usize, scanline: i32) {
    let at = et
        .scanlines
        .iter()
        .position(|(s, _)| *s >= scanline)
        .unwrap_or(et.scanlines.len());
    if et.scanlines.get(at).is_none_or(|(s, _)| *s > scanline) {
        et.scanlines.insert(at, (scanline, Vec::new()));
    }
    let Some((_, bucket)) = et.scanlines.get_mut(at) else {
        return;
    };
    let x = edges.get(e).map_or(0, |n| n.bres.minor_axis);
    let pos = bucket
        .iter()
        .position(|&o| edges.get(o).is_some_and(|n| n.bres.minor_axis >= x))
        .unwrap_or(bucket.len());
    bucket.insert(pos, e);
}

/// REGION_CreateEdgeTable: the non-horizontal edges of each polygon of at least 2 points (a
/// shorter one's count still moves the end pointer, not the point pointer, as in Wine). The
/// answer is the edges' summed heights, 0 when that overflows 32 bits.
fn create_edge_table(
    counts: &[i32],
    pt: impl Fn(isize) -> Option<POINT>,
    edges: &mut Vec<Edge>,
) -> Option<(EdgeTable, u32)> {
    let mut et = EdgeTable {
        ymax: i32::MIN,
        ymin: i32::MAX,
        scanlines: Vec::new(),
    };
    let mut total: u32 = 0;
    let mut pts: isize = 0;
    let mut end_pt: isize = -1;
    for &count in counts {
        end_pt = end_pt.wrapping_add(count as isize);
        if count < 2 {
            continue;
        }
        let mut prev = end_pt;
        for _ in 0..count {
            let curr = pts;
            pts = pts.wrapping_add(1);
            let (p, c) = (pt(prev)?, pt(curr)?);
            prev = curr;
            let (bottom, top, clockwise) = if p.y > c.y {
                (p, c, false)
            } else {
                (c, p, true)
            };
            if bottom.y == top.y {
                continue;
            }
            let dy = (bottom.y as u32).wrapping_sub(top.y as u32);
            let e = edges.len();
            edges.push(Edge {
                ymax: bottom.y.wrapping_sub(1),
                bres: bres_init(dy as i32, top.x, bottom.x),
                clockwise,
                winding: false,
            });
            let Some(sum) = total.checked_add(dy) else {
                return Some((et, 0));
            };
            total = sum;
            insert_edge(&mut et, edges, e, top.y);
            et.ymin = et.ymin.min(top.y);
            et.ymax = et.ymax.max(bottom.y);
        }
    }
    Some((et, total))
}

fn minor(edges: &[Edge], e: usize) -> i32 {
    edges.get(e).map_or(0, |n| n.bres.minor_axis)
}

/// REGION_loadAET: each new edge before the first active one at or right of it.
fn load_aet(aet: &mut Vec<usize>, new: &[usize], edges: &[Edge]) {
    for &e in new {
        let x = minor(edges, e);
        let pos = aet
            .iter()
            .position(|&a| minor(edges, a) >= x)
            .unwrap_or(aet.len());
        aet.insert(pos, e);
    }
}

/// REGION_computeWAET: the edges where the winding count enters or leaves the inside.
fn compute_waet(aet: &[usize], edges: &mut [Edge]) {
    let mut inside = true;
    let mut is_inside: i32 = 0;
    for &a in aet {
        let Some(edge) = edges.get_mut(a) else {
            continue;
        };
        is_inside = if edge.clockwise {
            is_inside.wrapping_add(1)
        } else {
            is_inside.wrapping_sub(1)
        };
        edge.winding = (!inside && is_inside == 0) || (inside && is_inside != 0);
        if edge.winding {
            inside = !inside;
        }
    }
}

/// next_scanline: edges ending at `y` leave, the others step; then an insertion sort by x.
/// True when an edge left or moved.
fn next_scanline(aet: &mut Vec<usize>, edges: &mut [Edge], y: i32) -> bool {
    let mut changed = false;
    aet.retain(|&a| {
        let Some(edge) = edges.get_mut(a) else {
            return false;
        };
        if edge.ymax == y {
            changed = true;
            false
        } else {
            bres_incr(&mut edge.bres);
            true
        }
    });
    for i in 0..aet.len() {
        let Some(&a) = aet.get(i) else { break };
        let x = minor(edges, a);
        let to = aet
            .get(..i)
            .and_then(|head| head.iter().position(|&o| minor(edges, o) > x));
        if let Some(j) = to {
            aet.remove(i);
            aet.insert(j, a);
            changed = true;
        }
    }
    changed
}

/// REGION_Coalesce: the current band joins the previous one when it sits right below it with
/// the same spans. The answer is where the next call's previous band starts.
fn coalesce(rects: &mut Vec<RECT>, prev_start: usize, cur_start: usize) -> usize {
    let end = rects.len();
    let prev_n = cur_start.saturating_sub(prev_start);
    let band_top = rects.get(cur_start).map(|r| r.top);
    let mut cur = cur_start;
    while cur < end && rects.get(cur).map(|r| r.top) == band_top {
        cur = cur.saturating_add(1);
    }
    let cur_n = cur.saturating_sub(cur_start);
    let mut ret = cur_start;
    if cur != end {
        // More than one band: the next previous band is the last one.
        let mut e = end.saturating_sub(1);
        while e > 0 && rects.get(e.saturating_sub(1)).map(|r| r.top) == rects.get(e).map(|r| r.top)
        {
            e = e.saturating_sub(1);
        }
        ret = e;
    }
    if cur_n != prev_n || cur_n == 0 {
        return ret;
    }
    let same_edge = rects.get(prev_start).map(|r| r.bottom) == rects.get(cur_start).map(|r| r.top);
    if !same_edge {
        return ret;
    }
    for k in 0..cur_n {
        let (p, c) = (
            rects.get(prev_start.saturating_add(k)),
            rects.get(cur_start.saturating_add(k)),
        );
        let differ = match (p, c) {
            (Some(p), Some(c)) => p.left != c.left || p.right != c.right,
            _ => true,
        };
        if differ {
            return ret;
        }
    }
    for k in 0..cur_n {
        let bottom = rects
            .get(cur_start.saturating_add(k))
            .map_or(0, |r| r.bottom);
        if let Some(p) = rects.get_mut(prev_start.saturating_add(k)) {
            p.bottom = bottom;
        }
    }
    // The current band's rectangles (cur_start..cur) go.
    if cur == end {
        rects.truncate(cur_start);
    } else {
        let mut i = 0usize;
        rects.retain(|_| {
            let keep = i < cur_start || i >= cur;
            i = i.saturating_add(1);
            keep
        });
    }
    if cur == end { prev_start } else { ret }
}

/// scan_convert (no clip rectangle): each scan line's spans between the active edges (every
/// other one, ALTERNATE; the winding subset's, WINDING) as rectangles one line high.
/// None when the rectangles can't be allocated (Wine: REGION_UnionRectWithRegion's grow fails).
fn scan_convert(et: &EdgeTable, edges: &mut [Edge], mode: i32) -> Option<Vec<RECT>> {
    let mut rects: Vec<RECT> = Vec::new();
    let mut pending = RECT::default();
    let mut aet: Vec<usize> = Vec::new();
    let mut sll = et.scanlines.iter().peekable();
    let (mut first, mut cur_band, mut prev_band) = (true, 0usize, 0usize);
    let mut y = et.ymin;
    while y < et.ymax {
        // No active edges: the rows up to the next edge-table row add nothing (Wine walks them
        // one by one, coalescing an unchanged region), so jump there.
        if aet.is_empty() {
            match sll.peek() {
                Some((s, _)) if *s > y => {
                    if !rects.is_empty() {
                        prev_band = rects.len();
                        cur_band = rects.len();
                    }
                    y = *s;
                    continue;
                }
                Some(_) => {}
                None => break,
            }
        }
        if let Some((_, new)) = sll.next_if(|(s, _)| *s == y) {
            load_aet(&mut aet, new, edges);
            if mode == WINDING {
                compute_waet(&aet, edges);
            }
        }
        for &a in &aet {
            let Some(edge) = edges.get(a) else { continue };
            let x = edge.bres.minor_axis;
            if mode != WINDING {
                if first {
                    pending.left = x;
                    pending.top = y;
                    pending.bottom = y.wrapping_add(1);
                } else if pending.left != x {
                    // A new rectangle only when it can't extend the previous one.
                    let merge = rects
                        .last()
                        .is_some_and(|l| l.top == y && l.right >= pending.left);
                    if !merge {
                        rects.try_reserve(1).ok()?;
                        rects.push(pending);
                    }
                    if let Some(l) = rects.last_mut() {
                        l.right = x;
                    }
                }
                first = !first;
            } else if edge.winding {
                if first {
                    pending.left = x;
                    pending.top = y;
                } else if pending.left != x {
                    pending.right = x;
                    pending.bottom = y.wrapping_add(1);
                    rects.try_reserve(1).ok()?;
                    rects.push(pending);
                }
                first = !first;
            }
        }
        if next_scanline(&mut aet, edges, y) && mode == WINDING {
            compute_waet(&aet, edges);
        }
        if !rects.is_empty() {
            prev_band = coalesce(&mut rects, prev_band, cur_band);
            cur_band = rects.len();
        }
        y = y.saturating_add(1);
    }
    Some(rects)
}

/// create_polypolygon_region (no clip rectangle): `counts` polygons of the points `pt` gives
/// (by index; None: the points ran out, which Wine would read past), filled by `mode`
/// (ALTERNATE 1, WINDING 2). One four-point polygon that is an axis-aligned rectangle is that
/// rectangle. None when a point can't be read, or the region would need more rectangles than
/// Wine allocates (alloc_region(nb_points / 2) -> init_region: over INT_MAX / sizeof(RECT) is
/// NULL), or they can't be allocated.
/// Why polypolygon_region made no region.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Refused {
    /// A point couldn't be read.
    BadPoint,
    /// More rectangles than Wine allocates, or they couldn't be allocated (Wine: NULL).
    TooBig,
}

pub(crate) fn polypolygon_region(
    counts: &[i32],
    mode: i32,
    pt: impl Fn(isize) -> Option<POINT>,
) -> Result<Region, Refused> {
    if let [count] = counts {
        let p = |i| pt(i);
        let four = *count == 4
            || (*count == 5 && {
                let (p4, p0) = (
                    p(4).ok_or(Refused::BadPoint)?,
                    p(0).ok_or(Refused::BadPoint)?,
                );
                p4.x == p0.x && p4.y == p0.y
            });
        if four {
            let [p0, p1, p2, p3] = [0, 1, 2, 3].map(&p);
            let (Some(p0), Some(p1), Some(p2), Some(p3)) = (p0, p1, p2, p3) else {
                return Err(Refused::BadPoint);
            };
            if (p0.y == p1.y && p1.x == p2.x && p2.y == p3.y && p3.x == p0.x)
                || (p0.x == p1.x && p1.y == p2.y && p2.x == p3.x && p3.y == p0.y)
            {
                return Ok(Region::from_rect_ordered(RECT {
                    left: p0.x.min(p2.x),
                    top: p0.y.min(p2.y),
                    right: p0.x.max(p2.x),
                    bottom: p0.y.max(p2.y),
                }));
            }
        }
    }
    let mut edges = Vec::new();
    let (et, total) = create_edge_table(counts, &pt, &mut edges).ok_or(Refused::BadPoint)?;
    // Wine: region.c init_region (n = nb_points / 2 rectangles; INT_MAX / sizeof(RECT)).
    const MAX_RECTS: u32 = 0x07ff_ffff; // INT_MAX / sizeof(RECT)
    if total.checked_div(2).unwrap_or(0) > MAX_RECTS {
        return Err(Refused::TooBig);
    }
    if total == 0 {
        return Ok(Region::empty());
    }
    Ok(Region {
        rects: scan_convert(&et, &mut edges, mode).ok_or(Refused::TooBig)?,
    })
}

/// translate: a point through an XFORM, rounded as GDI_ROUND (floor(x + 0.5)).
fn translate(p: POINT, xf: &[f32; 6]) -> POINT {
    let (x, y) = (f64::from(p.x), f64::from(p.y));
    let [m11, m12, m21, m22, dx, dy] = xf.map(f64::from);
    POINT {
        x: (x * m11 + y * m21 + dx + 0.5).floor() as i32,
        y: (x * m12 + y * m22 + dy + 0.5).floor() as i32,
    }
}

/// NtGdiExtCreateRegion with an XFORM: each rectangle's corners through it, as a WINDING
/// polygon, OR'd into the region.
pub(crate) fn transformed_rects(rects: &[RECT], xf: &[f32; 6]) -> Region {
    let mut out = Region::empty();
    for r in rects {
        let pts = [
            POINT {
                x: r.left,
                y: r.top,
            },
            POINT {
                x: r.right,
                y: r.top,
            },
            POINT {
                x: r.right,
                y: r.bottom,
            },
            POINT {
                x: r.left,
                y: r.bottom,
            },
        ]
        .map(|p| translate(p, xf));
        let poly = polypolygon_region(&[4], WINDING, |i| {
            usize::try_from(i).ok().and_then(|i| pts.get(i).copied())
        })
        .unwrap_or_default();
        out = out.combine(&poly, RgnOp::Or);
    }
    out
}

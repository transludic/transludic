// provenance: clean (the recorded rows of ticket 3625, probe doom30.c)
//! The round regions (CreateEllipticRgn, CreateRoundRectRgn), painting a region with a brush
//! that is given (FillRgn, FrameRgn) and ExtFloodFill.

#![allow(non_snake_case)]

use runtime::Context;

use crate::{
    POINT, RECT,
    gdi32::{self, HBRUSH, HDC, HGDIOBJ, HRGN, Object},
    region::Region,
};

const ERROR_INVALID_HANDLE: u32 = 6;
const FLOODFILLBORDER: u32 = 0;

/// The most rows or columns of a round shape, and the most pixels ExtFloodFill visits: far past
/// any screen, and a bound on what a program's numbers can make us reserve.
const MAX_ROUND: i64 = 1 << 16;
const MAX_FLOOD: usize = 1 << 28;

/// How far in from the box's left (and right) edge each row of an ellipse `w` by `h` begins
/// (`w`, `h` at least 2, at most MAX_ROUND): the midpoint ("Bresenham") walk of the ellipse's outline from the
/// ends of its horizontal axis towards the ends of the vertical one, a row taking its outermost
/// column. The walk that reproduces every recorded shape steps to the next row when
/// 2*err <= dy and to the next column when 2*err >= dx.
///
/// The algorithm is Alois Zingl's plotEllipseRect ("A Rasterizing Algorithm for Drawing
/// Curves", 2012, members.chello.at/easyfilter/Bresenham.pdf); what a row takes and the rows
/// a thin ellipse has left over are fitted to the recorded shapes.
fn ellipse_insets(w: i64, h: i64) -> Vec<i64> {
    let (a, b) = (w.saturating_sub(1), h.saturating_sub(1));
    let odd = b & 1;
    let (mut x0, mut x1) = (0i64, a);
    let mut y0 = b.saturating_add(1) >> 1;
    let mut y1 = y0.saturating_sub(odd);
    // (w and h are at most 2^16: all of this stays far inside an i64.)
    let mut dx = 4i64
        .saturating_mul(1i64.saturating_sub(a))
        .saturating_mul(b)
        .saturating_mul(b);
    let mut dy = 4i64
        .saturating_mul(odd.saturating_add(1))
        .saturating_mul(a)
        .saturating_mul(a);
    let mut err = dx
        .saturating_add(dy)
        .saturating_add(odd.saturating_mul(a).saturating_mul(a));
    let step_y = 8i64.saturating_mul(a).saturating_mul(a);
    let step_x = 8i64.saturating_mul(b).saturating_mul(b);
    let mut out: Vec<Option<i64>> = vec![None; usize::try_from(h).unwrap_or(0)];
    let mut put = |x: i64, y: i64| {
        if let Some(row) = usize::try_from(y).ok().and_then(|y| out.get_mut(y)) {
            *row = Some(row.map_or(x, |old| old.min(x)));
        }
    };
    let mut steps = w.saturating_add(h).saturating_add(2);
    while x0 <= x1 && steps > 0 {
        steps = steps.saturating_sub(1);
        put(x0, y0);
        put(x0, y1);
        let e2 = err.saturating_mul(2);
        if e2 <= dy {
            y0 = y0.saturating_add(1);
            y1 = y1.saturating_sub(1);
            dy = dy.saturating_add(step_y);
            err = err.saturating_add(dy);
        }
        if e2 >= dx {
            x0 = x0.saturating_add(1);
            x1 = x1.saturating_sub(1);
            dx = dx.saturating_add(step_x);
            err = err.saturating_add(dx);
        }
    }
    // A thin ellipse runs out of columns before it has all its rows: those keep the last one.
    let last = x0.saturating_sub(1).max(0);
    out.into_iter().map(|row| row.unwrap_or(last)).collect()
}

/// The region of CreateRoundRectRgn: the corners in order, without the right and bottom edge,
/// with corners that are quarters of an ellipse `ew` by `eh` (cut to the box). The rectangles
/// are one per row of the ellipse, the middle one as tall as the straight part, and are not
/// merged when neighbours are equally wide. None: the shape is past MAX_ROUND.
fn round_region(x1: i32, y1: i32, x2: i32, y2: i32, ew: i64, eh: i64) -> Option<Region> {
    let (left, right) = (x1.min(x2), x1.max(x2).saturating_sub(1));
    let (top, bottom) = (y1.min(y2), y1.max(y2).saturating_sub(1));
    // (Shrinking a box of no width turns it inside out: it is put in order once more.)
    let (left, right) = (left.min(right), left.max(right));
    let (top, bottom) = (top.min(bottom), top.max(bottom));
    let (l, t, r, b) = (
        i64::from(left),
        i64::from(top),
        i64::from(right),
        i64::from(bottom),
    );
    let w = ew.saturating_abs().min(r.saturating_sub(l));
    let h = eh.saturating_abs().min(b.saturating_sub(t));
    let plain = Region::from_rect(RECT {
        left,
        top,
        right,
        bottom,
    });
    if plain.rects.is_empty() || w < 2 || h < 2 {
        return Some(plain);
    }
    if w > MAX_ROUND || h > MAX_ROUND {
        return None;
    }
    let narrow = |v: i64| i32::try_from(v).unwrap_or(if v < 0 { i32::MIN } else { i32::MAX });
    let middle = h >> 1;
    let rects = (0i64..)
        .zip(ellipse_insets(w, h))
        .map(|(row, inset)| {
            let from_top = t.saturating_add(row);
            let from_bottom = b.saturating_sub(h).saturating_add(row);
            let y0 = if row <= middle { from_top } else { from_bottom };
            let y1 = if row < middle { from_top } else { from_bottom }.saturating_add(1);
            RECT {
                left: narrow(l.saturating_add(inset)),
                top: narrow(y0),
                right: narrow(r.saturating_sub(inset)),
                bottom: narrow(y1),
            }
        })
        .collect();
    Some(Region { rects })
}

fn add_round(what: &str, region: Option<Region>) -> HRGN {
    let Some(region) = region else {
        crate::faked::faked!(
            kind: "refused",
            "gdi32",
            "a round region with corners of more than 65536 rows or columns: NULL"
        );
        log::warn!("{what}: shape too large");
        return HRGN::null();
    };
    gdi32::lock().objects.add(Object::Region(region))
}

/// The region inside the ellipse in the box.
///
/// Wine: the recorded rows "CreateEllipticRgn ...".
#[win32_derive::dllexport(nolock)]
pub fn CreateEllipticRgn(_ctx: &mut Context, x1: i32, y1: i32, x2: i32, y2: i32) -> HRGN {
    let ew = i64::from(x2).saturating_sub(i64::from(x1));
    let eh = i64::from(y2).saturating_sub(i64::from(y1));
    add_round("CreateEllipticRgn", round_region(x1, y1, x2, y2, ew, eh))
}

/// The region inside the box with rounded corners, `w` by `h` being the corner ellipse.
///
/// Wine: the recorded rows "CreateRoundRectRgn ...".
#[win32_derive::dllexport(nolock)]
pub fn CreateRoundRectRgn(
    _ctx: &mut Context,
    x1: i32,
    y1: i32,
    x2: i32,
    y2: i32,
    w: i32,
    h: i32,
) -> HRGN {
    add_round(
        "CreateRoundRectRgn",
        round_region(x1, y1, x2, y2, i64::from(w), i64::from(h)),
    )
}

fn known_dc(hdc: HDC) -> bool {
    let known = gdi32::lock().dcs.get(hdc).is_some();
    if !known {
        crate::kernel32::set_last_error(ERROR_INVALID_HANDLE);
    }
    known
}

fn region_of(hrgn: HRGN) -> Option<Region> {
    match gdi32::lock().objects.get(hrgn) {
        Some(Object::Region(r)) => Some(r.clone()),
        _ => None,
    }
}

/// Fills the logical region `r` with `brush` under the DC's ROP2 and clip. `hdc` is known.
fn paint(ctx: &mut Context, hdc: HDC, brush: HGDIOBJ, r: &Region) -> bool {
    let (mapping, rop2, pixels) = {
        let gdi = gdi32::lock();
        let Some(dc) = gdi.dcs.get(hdc) else {
            return false;
        };
        (dc.mapping, dc.rop2(), dc.bitmap().pixels)
    };
    if r.rects.is_empty() {
        return true;
    }
    if pixels == 0 {
        crate::faked::faked!(
            "gdi32",
            "FillRgn/FrameRgn into a bitmap without pixels (a screen DC's, a new memory DC's 1x1 default): nothing drawn"
        );
        return true;
    }
    for rc in &r.rects {
        let a = mapping.lp_to_dp(POINT {
            x: rc.left,
            y: rc.top,
        });
        let b = mapping.lp_to_dp(POINT {
            x: rc.right,
            y: rc.bottom,
        });
        let (x0, x1) = (a.x.min(b.x), a.x.max(b.x));
        let (y0, y1) = (a.y.min(b.y), a.y.max(b.y));
        if x0 < x1 && y0 < y1 {
            super::bounds::add_clipped_bounds(
                hdc,
                RECT {
                    left: x0,
                    top: y0,
                    right: x1,
                    bottom: y1,
                },
            );
            super::fill::fill_rect_with(&mut ctx.memory, hdc, brush, (x0, y0, x1, y1), rop2);
        }
    }
    true
}

/// Fills the region with the given brush. FALSE for an unknown DC (ERROR_INVALID_HANDLE), and
/// with the last error left alone for a handle that is no region or no brush.
///
/// Wine: the recorded rows "FillRgn ...".
#[win32_derive::dllexport(nolock)]
pub fn FillRgn(ctx: &mut Context, hdc: HDC, hrgn: HRGN, hbr: HBRUSH) -> bool {
    if !known_dc(hdc) || gdi32::logbrush_of(hbr).is_none() {
        return false;
    }
    let Some(r) = region_of(hrgn) else {
        return false;
    };
    paint(ctx, hdc, hbr, &r)
}

/// A band of a region: top, bottom and its columns, left to right.
type Band = (i32, i32, Vec<(i32, i32)>);

/// The columns in both of two sorted lists of disjoint spans.
fn both(a: &[(i32, i32)], b: &[(i32, i32)]) -> Vec<(i32, i32)> {
    let (mut i, mut j) = (0usize, 0usize);
    let mut out = Vec::new();
    while let (Some(&(al, ar)), Some(&(bl, br))) = (a.get(i), b.get(j)) {
        let (left, right) = (al.max(bl), ar.min(br));
        if left < right {
            out.push((left, right));
        }
        if ar < br {
            i = i.saturating_add(1);
        } else {
            j = j.saturating_add(1);
        }
    }
    out
}

/// The columns of `a` that aren't in `b` (both sorted and disjoint).
fn without(a: &[(i32, i32)], b: &[(i32, i32)]) -> Vec<(i32, i32)> {
    let mut j = 0usize;
    let mut out = Vec::new();
    for &(left, right) in a {
        let mut at = left;
        while let Some(&(bl, br)) = b.get(j) {
            if br > at {
                if bl >= right {
                    break;
                }
                if bl > at {
                    out.push((at, bl));
                }
                at = br;
                if br >= right {
                    break;
                }
            }
            j = j.saturating_add(1);
        }
        if at < right {
            out.push((at, right));
        }
    }
    out
}

/// The columns of the band that holds row `y`, none between bands.
fn spans_of(bands: &[Band], y: i32) -> &[(i32, i32)] {
    let i = bands.partition_point(|band| band.1 <= y);
    match bands.get(i) {
        Some((top, _, spans)) if *top <= y => spans,
        _ => &[],
    }
}

/// The points of `r` with a neighbour `w` to the left or right, or `h` above or below, outside
/// it (`w`, `h` not negative), in one walk down the region's bands: combining whole regions
/// takes time quadratic in their rows.
fn frame_of(r: &Region, w: i32, h: i32) -> Region {
    // (A region's rectangles are in order, top to bottom and left to right.)
    let mut bands: Vec<Band> = Vec::new();
    for rc in &r.rects {
        if rc.left >= rc.right || rc.top >= rc.bottom {
            continue;
        }
        match bands.last_mut() {
            Some(band) if band.0 == rc.top && band.1 == rc.bottom => {
                band.2.push((rc.left, rc.right))
            }
            _ => bands.push((rc.top, rc.bottom, vec![(rc.left, rc.right)])),
        }
    }
    // Where any of the rows y - h, y and y + h changes.
    let mut ys: Vec<i32> = bands
        .iter()
        .flat_map(|band| [band.0, band.1])
        .flat_map(|y| [y.saturating_sub(h), y, y.saturating_add(h)])
        .collect();
    ys.sort_unstable();
    ys.dedup();
    let mut out: Vec<Band> = Vec::new();
    for (&y0, &y1) in ys.iter().zip(ys.iter().skip(1)) {
        let row = spans_of(&bands, y0);
        if row.is_empty() {
            continue;
        }
        let moved = |d: i32| -> Vec<(i32, i32)> {
            row.iter()
                .map(|&(l, r)| (l.saturating_add(d), r.saturating_add(d)))
                .collect()
        };
        let inner = both(&both(row, &moved(w)), &moved(w.saturating_neg()));
        let inner = both(&inner, spans_of(&bands, y0.saturating_sub(h)));
        let inner = both(&inner, spans_of(&bands, y0.saturating_add(h)));
        let spans = without(row, &inner);
        if spans.is_empty() {
            continue;
        }
        match out.last_mut() {
            Some(last) if last.1 == y0 && last.2 == spans => last.1 = y1,
            _ => out.push((y0, y1, spans)),
        }
    }
    let rects = out
        .into_iter()
        .flat_map(|(top, bottom, spans)| {
            spans.into_iter().map(move |(left, right)| RECT {
                left,
                top,
                right,
                bottom,
            })
        })
        .collect();
    Region { rects }
}

/// Draws the region's edge, `w` wide at the sides and `h` high at top and bottom: the points of
/// the region that have a neighbour `w` to the left or right, or `h` above or below, outside it.
/// FALSE for an empty region.
///
/// Wine: the recorded rows "FrameRgn ...".
#[win32_derive::dllexport(nolock)]
pub fn FrameRgn(ctx: &mut Context, hdc: HDC, hrgn: HRGN, hbr: HBRUSH, w: i32, h: i32) -> bool {
    if !known_dc(hdc) || gdi32::logbrush_of(hbr).is_none() {
        return false;
    }
    let Some(r) = region_of(hrgn) else {
        return false;
    };
    if r.rects.is_empty() {
        return false;
    }
    let frame = frame_of(&r, w.saturating_abs(), h.saturating_abs());
    paint(ctx, hdc, hbr, &frame)
}

/// The device spans (left, row, right) of the pixels connected to (`x`, `y`) by their sides
/// for which `inside` holds; `w` by `h` is the bitmap.
fn connected(
    w: i64,
    h: i64,
    (x, y): (i64, i64),
    inside: impl Fn(i64, i64) -> bool,
) -> Vec<(i64, i64, i64)> {
    let index = |x: i64, y: i64| {
        if x < 0 || y < 0 || x >= w || y >= h {
            return None;
        }
        usize::try_from(y.checked_mul(w)?.checked_add(x)?).ok()
    };
    let cells = usize::try_from(w.saturating_mul(h)).unwrap_or(0);
    let mut seen = vec![false; cells.min(MAX_FLOOD)];
    let mut spans = Vec::new();
    let mut todo = vec![(x, y)];
    while let Some((x, y)) = todo.pop() {
        let open = |seen: &[bool], x: i64| {
            index(x, y).is_some_and(|i| seen.get(i) == Some(&false)) && inside(x, y)
        };
        if !open(&seen, x) {
            continue;
        }
        let (mut left, mut right) = (x, x.saturating_add(1));
        while open(&seen, left.saturating_sub(1)) {
            left = left.saturating_sub(1);
        }
        while open(&seen, right) {
            right = right.saturating_add(1);
        }
        for x in left..right {
            if let Some(s) = index(x, y).and_then(|i| seen.get_mut(i)) {
                *s = true;
            }
        }
        spans.push((left, y, right));
        for ny in [y.saturating_sub(1), y.saturating_add(1)] {
            let mut in_run = false;
            for x in left..right {
                let open =
                    index(x, ny).is_some_and(|i| seen.get(i) == Some(&false)) && inside(x, ny);
                if open && !in_run {
                    todo.push((x, ny));
                }
                in_run = open;
            }
        }
    }
    spans
}

/// Fills with the DC's brush from (x, y): with FLOODFILLBORDER the area bounded by `color`,
/// with FLOODFILLSURFACE (and any other type) the area of that colour. FALSE when (x, y) isn't
/// such a pixel or is outside the bitmap or clip region.
///
/// Wine: the recorded rows "ExtFloodFill ...".
#[win32_derive::dllexport(nolock)]
pub fn ExtFloodFill(
    ctx: &mut Context,
    hdc: HDC,
    x: i32,
    y: i32,
    color: u32,
    fill_type: u32,
) -> bool {
    if !known_dc(hdc) {
        return false;
    }
    let (start, rop2, bmp, bk, pin) = {
        let mut state = gdi32::lock();
        let Some(dc) = state.dcs.get(hdc) else {
            return false;
        };
        let start = dc.mapping.lp_to_dp(POINT { x, y });
        let (rop2, bk, bmp) = (dc.rop2(), dc.bk_color, dc.bitmap().clone());
        let pin = state.pin_pixels(&[bmp.pixels]);
        (start, rop2, bmp, bk, pin)
    };
    let spans = (|| {
        let (w, h) = (i64::from(bmp.width), i64::from(bmp.height));
        if bmp.pixels == 0 || usize::try_from(w.saturating_mul(h)).map_or(true, |n| n > MAX_FLOOD) {
            crate::faked::faked!(
                "gdi32",
                "ExtFloodFill of a bitmap without pixels or of more than 2^28 pixels: FALSE"
            );
            return None;
        }
        let target = super::fill::pixel_color(hdc, &bmp, color, bk, false)?;
        let bpp = u32::from(bmp.bit_count);
        let mask = if bpp == 32 { 0x00ff_ffff } else { u32::MAX };
        let stride = bmp.stride() as usize;
        let pixels = crate::guest::bytes(&ctx.memory, bmp.pixels, bmp.pixels_len())?;
        let clip = super::draw_clip::DrawClip::of(hdc);
        let rows: Vec<_> = (0..bmp.height)
            .map(|y| clip.row(i32::try_from(y).unwrap_or(i32::MAX)))
            .collect();
        let inside = |x: i64, y: i64| {
            let (Ok(column), Ok(line)) = (usize::try_from(x), usize::try_from(y)) else {
                return false;
            };
            let allowed =
                i32::try_from(x).is_ok_and(|x| rows.get(line).is_some_and(|row| row.contains(x)));
            // (A bottom-up DIB's first row in memory is its last on screen.)
            let at = if bmp.is_bottom_up {
                usize::try_from(h.saturating_sub(y).saturating_sub(1)).unwrap_or(0)
            } else {
                line
            }
            .saturating_mul(stride);
            let Some(bytes) = pixels.get(at..at.saturating_add(stride)) else {
                return false;
            };
            let same = super::fill::get_px(bytes, column, bpp) & mask == target & mask;
            allowed && same == (fill_type != FLOODFILLBORDER)
        };
        Some(connected(
            w,
            h,
            (i64::from(start.x), i64::from(start.y)),
            inside,
        ))
    })();
    let filled = spans.as_ref().is_some_and(|s| !s.is_empty());
    for (left, row, right) in spans.unwrap_or_default() {
        // (All inside the bitmap, so these fit.)
        let (Ok(left), Ok(row), Ok(right)) = (
            i32::try_from(left),
            i32::try_from(row),
            i32::try_from(right),
        ) else {
            continue;
        };
        let rect = (left, row, right, row.saturating_add(1));
        super::bounds::add_clipped_bounds(
            hdc,
            RECT {
                left,
                top: row,
                right,
                bottom: rect.3,
            },
        );
        super::fill::fill_rect(&mut ctx.memory, hdc, rect, rop2);
    }
    pin.release(ctx);
    filled
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::region::RgnOp;

    /// The same frame by combining whole regions.
    fn combined(r: &Region, w: i32, h: i32) -> Region {
        let inner = r
            .combine(&r.offset(w, 0), RgnOp::And)
            .combine(&r.offset(-w, 0), RgnOp::And)
            .combine(&r.offset(0, h), RgnOp::And)
            .combine(&r.offset(0, -h), RgnOp::And);
        r.combine(&inner, RgnOp::Diff)
    }

    #[test]
    fn the_frame_is_what_combining_the_moved_regions_gives() {
        let rect = |left, top, right, bottom| RECT {
            left,
            top,
            right,
            bottom,
        };
        let ring = Region::from_rect(rect(0, 0, 30, 20))
            .combine(&Region::from_rect(rect(8, 5, 14, 9)), RgnOp::Diff);
        let apart = Region::from_rects(&[rect(0, 0, 5, 5), rect(9, 2, 12, 20), rect(3, 30, 8, 33)]);
        let round = round_region(0, 0, 41, 27, 41, 27).unwrap_or_default();
        for r in [ring, apart, round] {
            assert!(!r.rects.is_empty(), "setup: the shape");
            for (w, h) in [(0, 0), (1, 1), (3, 2), (0, 4), (5, 0), (50, 50)] {
                assert_eq!(frame_of(&r, w, h), combined(&r, w, h), "{w},{h} of {r:?}");
            }
        }
    }
}

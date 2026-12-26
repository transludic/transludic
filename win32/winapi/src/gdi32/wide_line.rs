// SPDX-License-Identifier: Apache-2.0
//! Wide (geometric) lines: the outline of a figure drawn with a pen of some width, with its
//! joins, end caps and dashes, as polygons for scan_fill.rs.
//!
//! The rules are Microsoft's "Geometric Wide Lines" (learn.microsoft.com/windows-hardware/
//! drivers/display/geometric-wide-lines): the figure is taken back to world coordinates, the
//! parts under a dash pattern's gaps are cut out, what is left is widened with caps and joins as
//! if it had no style, and the outline goes through the world-to-device transform again. The
//! pattern starts anew at each figure. A miter join is beveled once the miter length passes the
//! limit times the width (SetMiterLimit).
//!
//! Every segment, join and cap is its own polygon, all wound the same way, so filling them by
//! winding number paints their union once. Two that touch have the same corners there, so no
//! pixel falls between them.
//!
//! What the page leaves open is as a run of Wine 12.0-rc1 has it (testdata/pen_pictures.wine.txt,
//! testdata/pen_rules.wine.txt): which pixels a round end has, how far a square one reaches, and what of
//! a dash without length is drawn.
// provenance-default: clean learn.microsoft.com "Geometric Wide Lines", ExtCreatePen, SetMiterLimit; Wine dlls/gdi32/tests/dib.c (wide pen hashes); the recordings

use super::scan_fill::{Fix, Span};
use crate::POINT;

/// A point in device or world units.
pub(crate) type P = (f64, f64);

/// Connected lines in device units; a closed one also joins its last point to its first.
#[derive(Clone, Debug)]
pub(crate) struct Figure {
    pub points: Vec<P>,
    pub closed: bool,
}

impl Figure {
    /// Its points as the nearest pixels.
    pub(crate) fn pixels(&self) -> Vec<POINT> {
        let near = |&(x, y): &P| POINT {
            x: x.round() as i32,
            y: y.round() as i32,
        };
        self.points.iter().map(near).collect()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Cap {
    Round,
    Square,
    Flat,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Join {
    Round,
    Bevel,
    Miter,
}

/// The linear part of a world-to-device transform: x' = a x + c y, y' = b x + d y.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Linear {
    pub a: f64,
    pub b: f64,
    pub c: f64,
    pub d: f64,
}

impl Linear {
    /// The transform that changes nothing.
    pub(crate) const SAME: Linear = Linear {
        a: 1.0,
        b: 0.0,
        c: 0.0,
        d: 1.0,
    };

    fn apply(&self, (x, y): P) -> P {
        (self.a * x + self.c * y, self.b * x + self.d * y)
    }

    /// The way back; None when the transform flattens the plane.
    fn inverse(&self) -> Option<Linear> {
        let det = self.a * self.d - self.b * self.c;
        (det.is_finite() && det.abs() > 1e-12).then(|| Linear {
            a: self.d / det,
            b: -self.b / det,
            c: -self.c / det,
            d: self.a / det,
        })
    }

    /// Half the width and height, in pixels, of a circle of radius 1.
    pub(crate) fn unit_extent(&self) -> P {
        (self.a.hypot(self.c), self.b.hypot(self.d))
    }

    /// The pixels one world unit covers, in the direction that covers most.
    pub(crate) fn scale(&self) -> f64 {
        self.a.hypot(self.b).max(self.c.hypot(self.d))
    }
}

/// A wide pen, in world units. With `to_device` the identity these are pixels, and a whole number
/// of them has round ends that are the same on every side (`WidePen::pixels`).
#[derive(Clone, Debug)]
pub(crate) struct WidePen {
    /// Half its width.
    pub half: f64,
    pub cap: Cap,
    pub join: Join,
    pub miter_limit: f64,
    /// Dash, gap, dash, gap...: an even number of lengths, or none for a solid line.
    pub dashes: Vec<f64>,
    pub to_device: Linear,
}

/// The widest pen whose round ends are worked out pixel by pixel; a wider one, larger than the
/// screen, has them from a polygon within a sixteenth of a pixel of the circle.
const MOST_PIXELS: f64 = 4096.0;

impl WidePen {
    /// The pen's width if it is a whole number of pixels, the same in all directions.
    fn pixels(&self) -> Option<f64> {
        let Linear { a, b, c, d } = self.to_device;
        let width = self.half * 2.0;
        ((a, b, c, d) == (1.0, 0.0, 0.0, 1.0)
            && width.fract() == 0.0
            && (1.0..=MOST_PIXELS).contains(&width))
        .then_some(width)
    }

    /// How far a square cap goes past the line's end: half the width, in whole pixels if the
    /// width is.
    fn square_reach(&self) -> f64 {
        self.pixels().map_or(self.half, |w| (w / 2.0).floor())
    }
}

/// The outline of a round end `w` pixels wide (a whole number), from the centre of the pixel it is
/// put on: `w` rows of `w` columns, the middle one or the one after the middle on that pixel. A
/// column or row counts half a pixel less far from the middle than its centre is, along the
/// longer of the two ways, and belongs to the end inside the circle through the outermost
/// centres (the recording's "round ends"; the same for every width from 2 to 48).
fn round_end(w: f64) -> Vec<Fix> {
    let across = w - 1.0; // from the first centre to the last, in halves: the circle's radius
    let inside = |x: f64, y: f64| {
        let (x, y) = ((2.0 * x - across).abs(), (2.0 * y - across).abs());
        let (long, short) = (x.max(y) - 1.0, x.min(y));
        long <= 0.0 || long * long + short * short < across * across
    };
    // The left edge's corners, from the top down to the middle row.
    let middle = (across / 2.0).floor();
    let mut corners: Vec<P> = Vec::new();
    let (mut left, mut row) = (middle, 0.0);
    while row <= middle {
        let before = left;
        while left > 0.0 && inside(left - 1.0, row) {
            left -= 1.0;
        }
        if row == 0.0 {
            corners.push((left, row));
        } else if left != before {
            corners.extend([(before, row), (left, row)]);
        }
        row += 1.0;
    }
    // The other three quarters mirror this one.
    let lower = corners.iter().rev().map(|&(x, y)| (x, w - y));
    let half: Vec<P> = corners.iter().copied().chain(lower).collect();
    let other = half.iter().rev().map(|&(x, y)| (w - x, y));
    let centre = (w / 2.0).floor() + 0.5;
    half.iter()
        .copied()
        .chain(other)
        .map(|(x, y)| Fix::new(x - centre, y - centre))
        .collect()
}

fn unit(a: P, b: P) -> P {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len = dx.hypot(dy);
    if len > 0.0 {
        (dx / len, dy / len)
    } else {
        (0.0, 0.0)
    }
}

/// `p` moved `t` along `d`.
fn along(p: P, d: P, t: f64) -> P {
    (p.0 + d.0 * t, p.1 + d.1 * t)
}

/// The points left once each that repeats the one before it is dropped: a segment without length
/// has no direction and joins nothing (dib.c "wide pen - empty segments").
fn without_repeats(points: &[P], closed: bool) -> Vec<P> {
    let mut out: Vec<P> = Vec::with_capacity(points.len());
    for &p in points {
        if out.last() != Some(&p) {
            out.push(p);
        }
    }
    while closed && out.len() > 1 && out.first() == out.last() {
        out.pop();
    }
    out
}

/// The cosine of half the turn from direction `d0` to `d1`: the pen's width over the miter length.
fn half_turn(d0: P, d1: P) -> f64 {
    let dot = d0.0 * d1.0 + d0.1 * d1.1;
    ((1.0 + dot) / 2.0).max(0.0).sqrt()
}

/// Where the outer sides of the lines arriving at `at` in direction `d0` and leaving in `d1` end,
/// `half` from it: on the side the line turns away from.
fn outer(at: P, d0: P, d1: P, half: f64) -> (P, P) {
    let cross = d0.0 * d1.1 - d0.1 * d1.0;
    let side = if cross > 0.0 { -half } else { half };
    (
        along(at, (-d0.1, d0.0), side),
        along(at, (-d1.1, d1.0), side),
    )
}

/// The corners of `pen`'s miter join at `at`: None for another join, and past the miter limit.
fn miter(pen: &WidePen, at: P, d0: P, d1: P) -> Option<[P; 4]> {
    let turn = half_turn(d0, d1);
    if pen.join != Join::Miter || turn <= 1e-6 || 1.0 / turn > pen.miter_limit {
        return None;
    }
    let (a, b) = outer(at, d0, d1, pen.half);
    // Both sides' normals together point to the tip, 1 / (1 + cos) of their sum away.
    let reach = 1.0 / (2.0 * turn * turn);
    let tip = (
        at.0 + (a.0 - at.0 + b.0 - at.0) * reach,
        at.1 + (a.1 - at.1 + b.1 - at.1) * reach,
    );
    Some([at, a, tip, b])
}

struct Outline<'a> {
    pen: &'a WidePen,
    polygons: Vec<Vec<Fix>>,
    /// The pen's round end: by pixels, or a regular polygon in world units.
    round: Round,
}

enum Round {
    Pixels(Vec<Fix>),
    Circle(Vec<P>),
}

impl Outline<'_> {
    /// Adds the polygon with world corners `corners`, wound the way all the others are.
    fn add(&mut self, corners: &[P]) {
        let poly = corners
            .iter()
            .map(|&p| {
                let (x, y) = self.pen.to_device.apply(p);
                Fix::new(x, y)
            })
            .collect();
        self.wind(poly);
    }

    /// Adds `poly`, turned round if it is wound the other way.
    fn wind(&mut self, mut poly: Vec<Fix>) {
        let mut twice = 0i128;
        if let Some(&last) = poly.last() {
            let mut from = last;
            for &to in &poly {
                let part = i128::from(from.x)
                    .saturating_mul(i128::from(to.y))
                    .saturating_sub(i128::from(to.x).saturating_mul(i128::from(from.y)));
                twice = twice.saturating_add(part);
                from = to;
            }
        }
        match twice.signum() {
            0 => return,
            -1 => poly.reverse(),
            _ => {}
        }
        self.polygons.push(poly);
    }

    /// A round end, join or dot at `at`; a whole number of pixels wide it is on the nearest pixel.
    fn disc(&mut self, at: P) {
        match &self.round {
            Round::Pixels(edge) => {
                let c = Fix::new((at.0 + 0.5).floor(), (at.1 + 0.5).floor());
                let poly = edge
                    .iter()
                    .map(|e| Fix {
                        x: c.x.saturating_add(e.x),
                        y: c.y.saturating_add(e.y),
                    })
                    .collect();
                self.wind(poly);
            }
            Round::Circle(circle) => {
                let corners: Vec<P> = circle.iter().map(|c| (at.0 + c.0, at.1 + c.1)).collect();
                self.add(&corners);
            }
        }
    }

    /// The line from `a` to `b` in direction `d`. Its ends' middles are corners too, as they are of
    /// the joins there.
    fn segment(&mut self, a: P, b: P, d: P) {
        let n = (-d.1, d.0);
        let h = self.pen.half;
        self.add(&[
            along(a, n, h),
            along(b, n, h),
            b,
            along(b, n, -h),
            along(a, n, -h),
            a,
        ]);
    }

    /// The end at `at` of a line that arrives there in direction `d`.
    fn cap(&mut self, at: P, d: P) {
        match self.pen.cap {
            Cap::Round => self.disc(at),
            Cap::Square => self.segment(at, along(at, d, self.pen.square_reach()), d),
            Cap::Flat => {}
        }
    }

    /// A dash without length at `at`, in a line of direction `d`: its two caps.
    fn dot(&mut self, at: P, d: P) {
        match self.pen.cap {
            Cap::Round => self.disc(at),
            Cap::Square => {
                let reach = self.pen.square_reach();
                self.segment(along(at, d, -reach), along(at, d, reach), d);
            }
            Cap::Flat => {}
        }
    }

    /// The corner at `at` between directions `d0`, of a line `length` long, and `d1`.
    ///
    /// Next to a bevel or miter the arriving line ends a pixel before the corner, both its sides,
    /// and the leaving one starts at it: the join lies between those two outer points, and the
    /// corner's other sides run from there to the inner ones. The lines cover these sides unless
    /// one is shorter than the pen is wide or, before a dash that starts right at the corner, isn't
    /// drawn. Between lines along the axes all the points are whole pixels, a half one up, as the
    /// lines' own edges come out. Recorded for every turn: testdata/pen_rules.wine.txt "dashes at
    /// corners", "rectangles whose dashes start at corners". (A curve's steps can be shorter than a
    /// pixel; before the first one of a dash is a gap.)
    fn join(&mut self, at: P, (d0, length): (P, f64), d1: P) {
        let pen = self.pen;
        let turn = half_turn(d0, d1);
        let (a, b) = outer(at, d0, d1, pen.half);
        if pen.join == Join::Round {
            if pen.half * pen.to_device.scale() * (1.0 - turn) > 1.0 / 32.0 {
                self.disc(at);
            } else {
                self.add(&[at, a, b]);
            }
            return;
        }
        if turn > 1.0 - 1e-12 {
            return; // straight on
        }
        let ahead = pen.to_device.apply(d0);
        let back = (1.0 / ahead.0.hypot(ahead.1)).min(length);
        let (c, e) = outer(at, d0, d1, -pen.half);
        let (a, c) = (along(a, d0, -back), along(c, d0, -back));
        let axial = |d: P| d.0 == 0.0 || d.1 == 0.0;
        let whole = pen.pixels().is_some() && axial(d0) && axial(d1);
        let put = |p: P| {
            if whole {
                ((p.0 + 0.5).floor(), (p.1 + 0.5).floor())
            } else {
                p
            }
        };
        let tip = miter(pen, at, d0, d1).map(|[_, _, tip, _]| put(tip));
        let [at, a, b, c, e] = [at, a, b, c, e].map(put);
        match tip {
            Some(tip) => self.add(&[at, a, tip, b]),
            None => self.add(&[at, a, b]),
        }
        // (In two, as the sides cross at a slight turn, and what is wound the other way would take
        // away from the lines.)
        self.add(&[a, at, e]);
        self.add(&[at, b, c, e]);
    }

    /// Widens one unbroken line or closed figure in world units. A dash that starts where one line
    /// of its figure ends has the direction of that one, `before`: its first corner is there, and
    /// its first cap lies along it.
    fn widen(&mut self, points: &[P], closed: bool, before: Option<P>) {
        let points = without_repeats(points, closed);
        let Some(&first) = points.first() else { return };
        if points.len() == 1 {
            match (before, self.pen.cap) {
                (Some(d), _) => self.dot(first, d),
                // A line of no length has no direction a square cap could lie along: only a
                // round one is drawn.
                (None, Cap::Round) => self.disc(first),
                (None, _) => {}
            }
            return;
        }
        let mut start = before;
        // Where the line has come to, and in which direction and how far from the last corner.
        let mut last = before.map(|d| (first, (d, f64::INFINITY)));
        let close = closed.then_some(first);
        for &to in points.iter().skip(1).chain(close.iter()) {
            let from = last.map_or(first, |l| l.0);
            let d = unit(from, to);
            match last {
                Some((_, line)) => self.join(from, line, d),
                None => start = Some(d),
            }
            self.segment(from, to, d);
            last = Some((to, (d, (to.0 - from.0).hypot(to.1 - from.1))));
        }
        let (Some(start), Some((end, line))) = (start, last) else {
            return;
        };
        if closed {
            self.join(first, line, start);
        } else {
            self.cap(first, (-start.0, -start.1));
            self.cap(end, line.0);
        }
    }
}

/// Left, top, right and bottom.
type Box4 = (f64, f64, f64, f64);

/// The part of the device segment `a`..`b` inside the box, as fractions of its length.
fn visible(a: P, b: P, (l, t, r, m): Box4) -> Option<(f64, f64)> {
    let (mut t0, mut t1) = (0.0f64, 1.0f64);
    for (p, d, lo, hi) in [(a.0, b.0 - a.0, l, r), (a.1, b.1 - a.1, t, m)] {
        if d == 0.0 {
            if p < lo || p > hi {
                return None;
            }
            continue;
        }
        let (u, v) = ((lo - p) / d, (hi - p) / d);
        t0 = t0.max(u.min(v));
        t1 = t1.min(u.max(v));
    }
    (t0 <= t1).then_some((t0, t1))
}

/// Where a dash pattern stands: entry `index` with `left` of it still to go.
struct DashState<'a> {
    dashes: &'a [f64],
    total: f64,
    index: usize,
    left: f64,
}

impl DashState<'_> {
    fn new(dashes: &[f64]) -> DashState<'_> {
        DashState {
            dashes,
            total: dashes.iter().sum(),
            index: 0,
            left: dashes.first().copied().unwrap_or(0.0),
        }
    }

    /// Whether this is a dash (the even entries), not a gap.
    fn on(&self) -> bool {
        self.index & 1 == 0
    }

    /// The entry that is used up is over at `at`, on a line of direction `d`: a dash ends there, or
    /// is there if it has no length.
    fn turn(&mut self, cut: &mut Cut, at: P, d: P) {
        if self.on() && cut.dash.points.is_empty() {
            cut.start_dash(at, d);
        }
        if self.on() {
            cut.end_dash();
        }
        self.next();
    }

    fn next(&mut self) {
        self.index = self
            .index
            .saturating_add(1)
            .checked_rem(self.dashes.len())
            .unwrap_or(0);
        self.left = self.dashes.get(self.index).copied().unwrap_or(0.0);
    }

    /// Moves on by `length` without drawing.
    fn skip(&mut self, length: f64) {
        let mut rest = length.rem_euclid(self.total); // (neither is negative)
        // (At most one turn of the pattern; the count also stops a pattern of nothing.)
        for _ in 0..=self.dashes.len() {
            if rest < self.left {
                self.left -= rest;
                return;
            }
            rest -= self.left;
            self.next();
        }
    }
}

/// What a dash pattern leaves of a figure: connected points.
#[derive(Default)]
struct Dash {
    points: Vec<P>,
    /// For one that starts where a line of the figure ends, or has no length: that line's direction.
    before: Option<P>,
}

/// The dashes cut so far and the one being cut, which has no points between two.
#[derive(Default)]
struct Cut {
    done: Vec<Dash>,
    dash: Dash,
}

impl Cut {
    fn end_dash(&mut self) {
        if !self.dash.points.is_empty() {
            self.done.push(std::mem::take(&mut self.dash));
        }
    }

    /// Starts a dash at `at`, where a line of direction `d` ends or the dash does.
    fn start_dash(&mut self, at: P, d: P) {
        self.dash = Dash {
            points: vec![at],
            before: Some(d),
        };
    }
}

/// Whether the tip of `pen`'s miter join at `at` can reach the box `clip` (device units).
fn miter_reaches(pen: &WidePen, clip: Box4, at: P, d0: P, d1: P) -> bool {
    let Some(corners) = miter(pen, at, d0, d1) else {
        return false;
    };
    let corners = corners.map(|p| pen.to_device.apply(p));
    let past = |outside: fn(P, Box4) -> bool| corners.iter().all(|&p| outside(p, clip));
    !(past(|p, c| p.0 < c.0)
        || past(|p, c| p.0 > c.2)
        || past(|p, c| p.1 < c.1)
        || past(|p, c| p.1 > c.3))
}

/// `points` cut into its dashes, each a line of its own; a dash that runs through a closed
/// figure's start is one line. A dash has its corner and caps also where only its first point is on
/// a line. Only what can reach `clip` (device units) is kept: the parts of the line within a pen's
/// reach of it, and at a corner whose miter comes there a bit of both its lines, too short to show
/// anything else.
fn cut_dashes(points: &[P], closed: bool, pen: &WidePen, clip: Box4) -> Vec<Dash> {
    let mut state = DashState::new(&pen.dashes);
    // What rounding may leave of an entry at a corner.
    let speck = state.total * 1e-9;
    let mut cut = Cut::default();
    let mut from_start = false;
    let Some(&first) = points.first() else {
        return cut.done;
    };
    // A line's own pixels and its caps' lie within 1.42 half widths of it.
    let margin = pen.half * pen.to_device.scale() * 1.5 + 2.0;
    let near = (
        clip.0 - margin,
        clip.1 - margin,
        clip.2 + margin,
        clip.3 + margin,
    );
    let stub = pen.half * 0.05;
    let corner = |at: P, d0: P, d1: P| miter_reaches(pen, clip, at, d0, d1);
    let ring = points.iter().chain(closed.then_some(&first));
    let next = ring.clone().skip(2).map(Some).chain([None]);
    // The first line's direction, for a closed figure's last corner, which is its first.
    let start_dir = points.get(1).map_or((0.0, 0.0), |&p| unit(first, p));
    let mut at_corner = closed
        && points
            .last()
            .is_some_and(|&p| corner(first, unit(p, first), start_dir));
    let mut begun = false;
    let mut windows: Vec<(f64, f64)> = Vec::with_capacity(3);
    for ((&from, &to), after) in ring.clone().zip(ring.clone().skip(1)).zip(next) {
        let length = (to.0 - from.0).hypot(to.1 - from.1);
        let d = unit(from, to);
        windows.clear();
        if at_corner {
            windows.push((0.0, stub.min(length)));
        }
        let seen = visible(pen.to_device.apply(from), pen.to_device.apply(to), near);
        windows.extend(seen.map(|(a, b)| (a * length, b * length)));
        at_corner = match after {
            Some(&p) => corner(to, d, unit(to, p)),
            None => closed && corner(to, d, start_dir),
        };
        if at_corner {
            windows.push(((length - stub).max(0.0), length));
        }
        windows.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        let mut s = 0.0;
        for &(t0, t1) in &windows {
            if t0 > s {
                // Out of reach up to here.
                cut.end_dash();
                state.skip(t0 - s);
                s = t0;
            }
            while t1 - s > speck {
                if state.left <= speck {
                    state.turn(&mut cut, along(from, d, s), d);
                    continue;
                }
                let e = (s + state.left).min(t1);
                if state.on() {
                    if cut.dash.points.is_empty() {
                        from_start |= !begun && s == 0.0;
                        cut.dash.points.push(along(from, d, s));
                    }
                    let to_corner = length - e <= speck;
                    let at = if to_corner { to } else { along(from, d, e) };
                    cut.dash.points.push(at);
                }
                begun = true;
                state.left = if e < t1 { 0.0 } else { state.left - (e - s) };
                s = e;
            }
        }
        begun = true;
        if length - s > speck {
            cut.end_dash();
            state.skip(length - s);
            continue;
        }
        // A dash that starts right here belongs to this line as well as the next.
        for _ in 0..=state.dashes.len() {
            if state.left > speck {
                break;
            }
            state.turn(&mut cut, to, d);
            if state.on() && state.left > speck {
                cut.start_dash(to, d);
            }
        }
    }
    match cut.done.first_mut() {
        Some(head) if closed && from_start && !cut.dash.points.is_empty() => {
            cut.dash.points.extend(head.points.iter().skip(1));
            *head = cut.dash;
        }
        _ => cut.end_dash(),
    }
    cut.done
}

/// The corners, from the centre, of a regular polygon standing in for `pen`'s circle.
fn circle(pen: &WidePen) -> Vec<P> {
    let radius = pen.half * pen.to_device.scale();
    // Enough corners to stay within a sixteenth of a pixel of the circle, with one at each of its
    // four ends.
    let quarter = if radius > 0.125 {
        (std::f64::consts::FRAC_PI_4 / (1.0 - 1.0 / (16.0 * radius)).max(0.0).acos())
            .ceil()
            .clamp(2.0, 180.0)
    } else {
        2.0
    };
    let corners = 4.0 * quarter;
    (0..corners as u32)
        .map(|i| {
            let (s, c) = (f64::from(i) * std::f64::consts::TAU / corners).sin_cos();
            (pen.half * c, pen.half * s)
        })
        .collect()
}

/// The outline of `figures` drawn with `pen`, to be filled by winding number. Lines that can't
/// reach the pixels of `clip` may be left out. None when the transform has no inverse.
pub(crate) fn widen(figures: &[Figure], pen: &WidePen, clip: Span) -> Option<Vec<Vec<Fix>>> {
    let back = pen.to_device.inverse()?;
    let round = match pen.pixels() {
        Some(w) => Round::Pixels(round_end(w)),
        None => Round::Circle(circle(pen)),
    };
    let mut out = Outline {
        pen,
        polygons: Vec::new(),
        round,
    };
    let clip = (
        f64::from(clip.0),
        f64::from(clip.1),
        f64::from(clip.2),
        f64::from(clip.3),
    );
    // A pattern finer than half a pixel can't be told from a solid line.
    let dashed = pen.dashes.iter().sum::<f64>() * pen.to_device.scale() > 0.5;
    for figure in figures {
        let world: Vec<P> = without_repeats(&figure.points, figure.closed)
            .iter()
            .map(|&p| back.apply(p))
            .collect();
        if dashed && world.len() > 1 {
            for dash in cut_dashes(&world, figure.closed, pen, clip) {
                out.widen(&dash.points, false, dash.before);
            }
        } else {
            out.widen(&world, figure.closed, None);
        }
    }
    Some(out.polygons)
}

/// Points along the ellipse with centre `c` and radii `r`, from angle `start` through `sweep`
/// (radians, growing from the x axis towards the y axis), both ends included, close enough
/// together that the lines between them stay within a sixteenth of a pixel of the curve.
pub(crate) fn ellipse_points(c: P, r: P, start: f64, sweep: f64) -> Vec<P> {
    let big = r.0.abs().max(r.1.abs());
    let step = if big > 0.125 {
        2.0 * (1.0 - 1.0 / (16.0 * big)).max(0.0).acos()
    } else {
        1.0
    };
    let n = (sweep.abs() / step).ceil().clamp(4.0, 4096.0);
    (0..=n as u32)
        .map(|i| {
            let (s, cs) = (start + sweep * f64::from(i) / n).sin_cos();
            (c.0 + r.0 * cs, c.1 + r.1 * s)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::scan_fill::{FillRule, fill_polygons};
    use super::*;

    fn pen(width: f64, cap: Cap, join: Join, dashes: &[f64]) -> WidePen {
        WidePen {
            half: width / 2.0,
            cap,
            join,
            miter_limit: 10.0,
            dashes: dashes.to_vec(),
            to_device: Linear::SAME,
        }
    }

    fn pixels(points: &[P], closed: bool, pen: &WidePen, clip: Span) -> Vec<Span> {
        let f = [Figure {
            points: points.to_vec(),
            closed,
        }];
        fill_polygons(&widen(&f, pen, clip).unwrap(), FillRule::Winding, clip)
    }

    const ALL: Span = (0, 0, 300, 300);

    /// dib.c "wide pen": the ends of a 7 wide CreatePen line reach 1, 2, 3, 3, 3, 2 and 1
    /// pixels past its end points.
    #[test]
    fn round_caps_of_a_seven_pixel_line() {
        let p = pen(7.0, Cap::Round, Join::Round, &[]);
        assert_eq!(
            pixels(&[(100.0, 10.0), (200.0, 10.0)], false, &p, ALL),
            [
                (99, 7, 202, 8),
                (98, 8, 203, 9),
                (97, 9, 204, 12),
                (98, 12, 203, 13),
                (99, 13, 202, 14)
            ]
        );
    }

    /// dib.c "wide pen - flat caps, mitred" and "- square caps, bevelled".
    #[test]
    fn caps_and_joins_of_the_wine_polyline() {
        let line = [
            (100.0, 100.0),
            (200.0, 100.0),
            (200.0, 200.0),
            (100.0, 200.0),
        ];
        let p = pen(9.0, Cap::Flat, Join::Miter, &[]);
        assert_eq!(
            pixels(&line, false, &p, ALL),
            [
                (100, 96, 205, 105),
                (196, 105, 205, 196),
                (100, 196, 205, 205)
            ]
        );
        let p = pen(16.0, Cap::Square, Join::Bevel, &[]);
        let rows = pixels(&line, false, &p, ALL);
        assert_eq!(rows.first(), Some(&(92, 92, 200, 93)));
        assert_eq!(rows.get(1), Some(&(92, 93, 201, 94)));
        assert_eq!(rows.last(), Some(&(92, 207, 201, 208)));
    }

    #[test]
    fn a_miter_past_the_limit_is_beveled() {
        let line = [(10.0, 50.0), (60.0, 50.0), (10.0, 60.0)];
        let mut p = pen(8.0, Cap::Flat, Join::Miter, &[]);
        let right = |p: &WidePen| {
            pixels(&line, false, p, ALL)
                .iter()
                .map(|r| r.2)
                .max()
                .unwrap()
        };
        p.miter_limit = 20.0;
        assert!(right(&p) > 90, "a sharp corner reaches far: {}", right(&p));
        p.miter_limit = 5.0;
        assert!(right(&p) <= 62, "beveled: {}", right(&p));
    }

    #[test]
    fn dashes_run_on_round_a_corner_and_are_cut_to_the_clip() {
        let p = pen(1.0, Cap::Flat, Join::Bevel, &[4.0, 2.0]);
        let line = [(0.0, 5.0), (9.0, 5.0), (9.0, 15.0)];
        assert_eq!(
            pixels(&line, false, &p, ALL),
            [(0, 5, 4, 6), (6, 5, 10, 6), (9, 8, 10, 12), (9, 14, 10, 15)]
        );
        // Four billion pixels long, and only the clip box is worked on: x = 0 is 2 into the
        // pattern.
        let far = 2.0e9;
        assert_eq!(
            pixels(&[(-far, 5.0), (far, 5.0)], false, &p, (0, 0, 12, 9)),
            [(0, 5, 2, 6), (4, 5, 8, 6), (10, 5, 12, 6)]
        );
    }

    #[test]
    fn a_dot_and_a_scaled_pen() {
        let mut p = pen(5.0, Cap::Round, Join::Round, &[]);
        let dot = [(20.0, 20.0), (20.0, 20.0)];
        assert_eq!(
            pixels(&dot, false, &p, ALL).first(),
            Some(&(19, 18, 22, 19))
        );
        p.cap = Cap::Flat;
        assert!(pixels(&dot, false, &p, ALL).is_empty());
        // One world unit is 3 pixels across and 1 down: the pen is 15 by 5 pixels.
        p.to_device.a = 3.0;
        assert_eq!(
            pixels(&[(50.0, 10.0), (50.0, 20.0)], false, &p, ALL),
            [(43, 10, 58, 20)]
        );
        assert_eq!(
            pixels(&[(50.0, 10.0), (80.0, 10.0)], false, &p, ALL),
            [(50, 8, 80, 13)]
        );
        p.to_device.a = 0.0;
        assert!(widen(&[], &p, ALL).is_none());
    }

    /// A join only adds: what any step of a curve covers by itself is there with the others too,
    /// however slight the turns are.
    #[test]
    fn joins_take_no_pixel_from_a_curve() {
        let curve = ellipse_points((48.0, 48.0), (30.0, 20.5), 0.0, -std::f64::consts::TAU);
        for join in [Join::Miter, Join::Bevel] {
            for width in [3.0, 4.0, 5.0, 9.0] {
                let p = pen(width, Cap::Flat, join, &[]);
                let whole = pixels(&curve, true, &p, ALL);
                let there = |x: i32, y: i32| {
                    let covers = |s: &Span| (s.0..s.2).contains(&x) && (s.1..s.3).contains(&y);
                    whole.iter().any(covers)
                };
                for step in curve.windows(2) {
                    for s in pixels(step, false, &p, ALL) {
                        for y in s.1..s.3 {
                            let gone = (s.0..s.2).find(|&x| !there(x, y));
                            assert_eq!(gone, None, "{join:?} {width}, row {y}");
                        }
                    }
                }
            }
        }
    }
}

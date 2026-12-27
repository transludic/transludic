// SPDX-License-Identifier: Apache-2.0
//! Drawing with pens other than a solid one a pixel wide: which way a DC's pen draws, and lines,
//! outlines and outlined shapes drawn that way (LineTo, Polyline, Rectangle, RoundRect, Arc).
//!
//! CreatePen's styles hold for widths up to one device unit; wider, all but PS_NULL and
//! PS_INSIDEFRAME are solid, with round caps and joins. ExtCreatePen's geometric pens take
//! their style, caps, joins and brush at any width (CreatePen, ExtCreatePen). A width is in
//! logical units and goes through the DC's mapping; width 0 is always one pixel. Under a mapping
//! with one scale for all directions it is a whole number of pixels.
//!
//! What Microsoft's pages leave open is as a run of Wine 12.0-rc1 has it, recorded in
//! testdata/pen_pictures.wine.txt and testdata/pen_rules.wine.txt ("recorded" below).
//!
//! The shapes come in device units as figures (wide_line.rs); scan_fill.rs finds their pixels,
//! which are painted once whatever the overlaps, so every ROP2 mixes them once.
// provenance-default: clean learn.microsoft.com CreatePen, ExtCreatePen, SetBkMode, SetROP2, SetMiterLimit, SetArcDirection, "Geometric Wide Lines"; Wine dlls/gdi32/tests/dib.c; the recordings

use crate::{
    POINT, RECT,
    region::{Region, RgnOp},
};

use super::{
    Bitmap, HDC, HPEN,
    draw_clip::DrawClip,
    fill::{R2_BLACK, R2_NOP, R2_NOT, R2_WHITE, pixel_color, rop2_masks},
    hatch::Hatch,
    mapping::Mapping,
    pen::{PS_ALTERNATE, PS_NULL, PS_SOLID, PS_STYLE_MASK, PenLog},
    pen_dash::{DashPen, lengths, less_caps},
    scan_fill::{FillRule, Fix, Span, fill_polygons},
    wide_line::{Cap, Figure, Join, Linear, P, WidePen, ellipse_points, widen},
};

const PS_INSIDEFRAME: u32 = 6;
const PS_USERSTYLE: u32 = 7;
const PS_TYPE_MASK: u32 = 0x000f_0000;
const PS_GEOMETRIC: u32 = 0x0001_0000;
const PS_ENDCAP_MASK: u32 = 0x0000_0f00;
const PS_ENDCAP_SQUARE: u32 = 0x0000_0100;
const PS_ENDCAP_FLAT: u32 = 0x0000_0200;
const PS_JOIN_MASK: u32 = 0x0000_f000;
const PS_JOIN_BEVEL: u32 = 0x0000_1000;
const PS_JOIN_MITER: u32 = 0x0000_2000;
const BS_SOLID: u32 = 0;
const BS_HATCHED: u32 = 2;
const R2_COPYPEN: u32 = 13;

/// How a pen draws under a mapping.
#[derive(Clone, Debug)]
pub(crate) enum PenKind {
    Null,
    /// Solid (or PS_ALTERNATE) and one pixel wide: the callers' own loops.
    Hairline,
    /// One pixel wide, in dashes and gaps of these lengths.
    Dashed(Vec<u32>),
    Wide(WidePen),
}

fn linear(mapping: &Mapping) -> Linear {
    let m = mapping.world_to_vport();
    Linear {
        a: m.m11.into(),
        b: m.m12.into(),
        c: m.m21.into(),
        d: m.m22.into(),
    }
}

/// The scale of `m` if it is the same in all directions: a turn or a mirroring and one scale.
fn even_scale(m: &Linear) -> Option<f64> {
    let (sx, sy) = (m.a.hypot(m.b), m.c.hypot(m.d));
    let same = |x: f64, y: f64| (x - y).abs() <= 1e-6 * sx.max(sy);
    // (XFORM's numbers are floats; the two axes must be as long and at right angles.)
    (sx > 0.0 && same(sx, sy) && same((m.a * m.c + m.b * m.d) / sx, 0.0)).then_some(sx)
}

fn is_geometric(log: &PenLog) -> bool {
    log.ext && log.style & PS_TYPE_MASK == PS_GEOMETRIC
}

/// How pen `log` draws under `mapping`, with the DC's miter limit.
pub(crate) fn pen_kind(log: &PenLog, mapping: &Mapping, miter_limit: f32) -> PenKind {
    let style = log.style & PS_STYLE_MASK;
    let solid = matches!(style, PS_SOLID | PS_INSIDEFRAME);
    if style == PS_NULL {
        return PenKind::Null;
    }
    let geometric = is_geometric(log);
    let to_device = linear(mapping);
    let even = even_scale(&to_device);
    let scale = to_device.scale();
    // Up to one device unit after rounding.
    let thin = log.width == 0 || f64::from(log.width) * scale < 1.5;
    if !geometric && (log.ext || thin) || (solid && thin && log.brush_style == BS_SOLID) {
        return if solid || style == PS_ALTERNATE {
            PenKind::Hairline
        } else {
            PenKind::Dashed(lengths(style, &log.entries, None))
        };
    }
    // The units the pen is worked out in: pixels, a whole number wide, when one scale does for
    // all directions, else world units. (A pen narrower than a pixel is drawn a pixel wide.)
    let world = f64::from(log.width);
    let (width, unit, to_device) = match even {
        Some(scale) => ((world * scale + 0.5).floor().max(1.0), scale, Linear::SAME),
        None => {
            let least = if scale > 0.0 { 1.0 / scale } else { 1.0 };
            (world.max(least), 1.0, to_device)
        }
    };
    if !geometric {
        return PenKind::Wide(WidePen {
            half: width / 2.0,
            cap: Cap::Round,
            join: Join::Round,
            miter_limit: miter_limit.into(),
            dashes: Vec::new(),
            to_device,
        });
    }
    let user = style == PS_USERSTYLE;
    // A user style's lengths are in logical units (ExtCreatePen), the others' count pen widths.
    let one = if user { unit } else { width };
    let mut dashes: Vec<f64> = lengths(style, &log.entries, Some(1))
        .into_iter()
        .map(|l| f64::from(l) * one)
        .collect();
    let one_pixel = even.is_some() && width == 1.0;
    if one_pixel && log.brush_style == BS_SOLID {
        // Dashes of a line a pixel wide, which caps make no longer (recorded).
        return PenKind::Dashed(dashes.iter().map(|l| l.round() as u32).collect());
    }
    let cap = match log.style & PS_ENDCAP_MASK {
        _ if one_pixel => Cap::Flat,
        PS_ENDCAP_SQUARE => Cap::Square,
        PS_ENDCAP_FLAT => Cap::Flat,
        _ => Cap::Round,
    };
    if cap != Cap::Flat && !user {
        less_caps(&mut dashes, width);
    }
    PenKind::Wide(WidePen {
        half: width / 2.0,
        cap,
        join: match log.style & PS_JOIN_MASK {
            PS_JOIN_BEVEL => Join::Bevel,
            PS_JOIN_MITER => Join::Miter,
            _ => Join::Round,
        },
        miter_limit: miter_limit.into(),
        dashes,
        to_device,
    })
}

/// Whether `log` draws nothing, or a solid line a pixel wide, as most pens do: a shape's own loops
/// and box do for it. (A geometric pen's box is larger, however narrow it is: bounds.rs.)
pub(crate) fn is_plain(log: &PenLog, mapping: &Mapping) -> bool {
    let style = log.style & PS_STYLE_MASK;
    (style == PS_SOLID && !log.ext && (log.width == 0 || log.width == 1 && mapping.is_identity()))
        || match pen_kind(log, mapping, 1.0) {
            PenKind::Null => true,
            PenKind::Hairline => !is_geometric(log),
            PenKind::Dashed(_) | PenKind::Wide(_) => false,
        }
}

/// What a wide pen paints with.
enum Paint {
    Solid((u32, u32)),
    Hatch(Hatch),
    Pattern(std::sync::Arc<super::pattern::Pattern>),
}

/// A DC's pen and target, read once for a drawing call.
struct Stroke {
    hdc: HDC,
    bmp: std::sync::Arc<Bitmap>,
    pen: HPEN,
    log: PenLog,
    kind: PenKind,
    rop2: u32,
    text: u32,
    bk: u32,
    opaque: bool,
    org: POINT,
    clip: DrawClip,
    /// SetArcDirection's AD_CLOCKWISE.
    clockwise: bool,
    /// Keeps `bmp`'s pixels until the drawing is done (H55).
    pin: Option<super::PixelPin>,
}

impl Stroke {
    fn of(hdc: HDC) -> Option<Stroke> {
        let (pen, color) = super::lock()
            .dcs
            .get(hdc)
            .map(|dc| (dc.pen.0, dc.pen.1.0))?;
        // (A new DC's pen has no handle: its default, solid and one pixel wide.)
        let log =
            super::pen::logpen_of(pen).unwrap_or_else(|| PenLog::cosmetic(PS_SOLID, 0, color));
        let clip = DrawClip::of(hdc);
        let mut gdi = super::lock();
        let dc = gdi.dcs.get(hdc)?;
        let mut stroke = Stroke {
            hdc,
            bmp: dc.bitmap.1.clone(),
            pen,
            kind: pen_kind(&log, &dc.mapping, dc.miter_limit),
            log,
            rop2: dc.rop2(),
            text: dc.text_color,
            bk: dc.bk_color,
            opaque: dc.bk_mode == super::text::OPAQUE,
            org: dc.brush_org,
            clip,
            clockwise: dc.arc_direction == super::dc::AD_CLOCKWISE,
            pin: None,
        };
        // (Last under the lock: a pin that is dropped takes it.)
        stroke.pin = Some(gdi.pin_pixels(&[stroke.bmp.pixels]));
        Some(stroke)
    }

    /// The drawing is done: frees the pixels if their bitmap went in the meantime.
    fn done(self, memory: &mut runtime::Memory) {
        if let Some(pin) = self.pin {
            pin.release_mem(memory);
        }
    }

    /// The box of pixels that can be drawn on.
    fn bounds(&self) -> Span {
        let side = |v: u32| i32::try_from(v).unwrap_or(i32::MAX);
        let (w, h) = (side(self.bmp.width), side(self.bmp.height));
        match self.clip.extents() {
            Some(c) => (c.left.max(0), c.top.max(0), c.right.min(w), c.bottom.min(h)),
            None => (0, 0, w, h),
        }
    }

    /// The masks `color` is mixed with; None when the bitmap has no pixel for it.
    fn masks(&self, color: u32) -> Option<(u32, u32)> {
        let pixel = if matches!(self.rop2, R2_BLACK | R2_NOT | R2_WHITE) {
            0
        } else {
            let pixel = pixel_color(self.hdc, &self.bmp, color, self.bk, true);
            if pixel.is_none() {
                crate::faked::faked!(
                    "gdi32",
                    "pen or hatch into a bitmap of 8 bits or fewer without a colour table: nothing drawn"
                );
            }
            pixel?
        };
        Some(rop2_masks(self.rop2, pixel))
    }

    /// The masks of the space between hatch lines or of a CreatePen pen's gaps: None in
    /// TRANSPARENT mode.
    fn background(&self) -> Option<(u32, u32)> {
        self.opaque.then(|| self.masks(self.bk)).flatten()
    }

    fn paint(&self) -> Option<Paint> {
        match self.log.brush_style {
            BS_SOLID => self.masks(self.log.color).map(Paint::Solid),
            BS_HATCHED => {
                let line = self.masks(self.log.color)?;
                match Hatch::new(self.log.hatch, line, self.background()) {
                    Some(h) => Some(Paint::Hatch(h)),
                    None => Some(Paint::Solid(line)),
                }
            }
            _ => super::ext_pen::pen_pattern(self.pen).map(Paint::Pattern),
        }
    }

    /// Paints `spans` with the pen's brush.
    fn paint_spans(&self, memory: &mut runtime::Memory, spans: &[Span]) {
        let Some(paint) = self.paint() else { return };
        let rects: Vec<Span> = spans.iter().flat_map(|s| self.clip.rects(*s)).collect();
        match paint {
            Paint::Solid((and, xor)) => {
                for r in rects {
                    super::fill::solid_rect(memory, &self.bmp, r, and, xor);
                }
            }
            Paint::Hatch(h) => h.paint(memory, &self.bmp, &rects, self.org),
            Paint::Pattern(p) => super::pattern::pattern_fill(
                memory,
                self.hdc,
                &self.bmp,
                &p,
                &rects,
                self.rop2,
                self.org,
                (self.text, self.bk),
            ),
        }
    }

    /// The pixels a wide pen covers along `figures`.
    fn cover(&self, pen: &WidePen, figures: &[Figure]) -> Vec<Span> {
        let bounds = self.bounds();
        let Some(outline) = widen(figures, pen, bounds) else {
            crate::faked::faked!(
                "gdi32",
                "wide pen under a transform that can't be inverted: nothing drawn"
            );
            return Vec::new();
        };
        fill_polygons(&outline, FillRule::Winding, bounds)
    }

    /// Draws lines a pixel wide.
    fn thin(&self, memory: &mut runtime::Memory, lengths: &[u32], figures: &[Figure]) {
        let Some(dash) = self.masks(self.log.color) else {
            return;
        };
        // "SetBkMode does not affect lines drawn using a pen created by the ExtCreatePen function."
        let gap = if self.log.ext {
            None
        } else {
            self.background()
        };
        let pen = DashPen::new(lengths, dash, gap);
        for f in figures {
            pen.draw(memory, &self.bmp, &self.clip, &f.pixels(), f.closed);
        }
    }

    /// The pixels a wide or geometric pen covers along `figures`; None for another one.
    fn edge(&self, figures: &[Figure]) -> Option<Vec<Span>> {
        let lengths: &[u32] = match &self.kind {
            PenKind::Wide(pen) => return Some(self.cover(pen, figures)),
            PenKind::Hairline if is_geometric(&self.log) => &[],
            PenKind::Dashed(lengths) if is_geometric(&self.log) => lengths,
            _ => return None,
        };
        let pen = DashPen::new(lengths, (0, 0), None);
        let spans = figures
            .iter()
            .flat_map(|f| pen.pixels(&self.bmp, &f.pixels(), f.closed));
        Some(spans.collect())
    }

    fn lines(&self, memory: &mut runtime::Memory, figures: &[Figure]) {
        if self.rop2 == R2_NOP {
            return;
        }
        match &self.kind {
            PenKind::Null => {}
            PenKind::Hairline => {
                let style = self.log.style & PS_STYLE_MASK;
                self.thin(memory, &lengths(style, &[], None), figures);
            }
            PenKind::Dashed(lengths) => self.thin(memory, lengths, figures),
            PenKind::Wide(pen) => {
                let spans = self.cover(pen, figures);
                self.paint_spans(memory, &spans);
            }
        }
    }

    /// Fills the inside of closed `figures` with the DC's brush and draws them with the pen. The
    /// inside has its left and top edges, which show in the gaps of a dashed pen. The pixels of a
    /// wide or geometric pen aren't filled first unless its mix replaces them, so that every mix
    /// reaches each pixel once (recorded: "a geometric pixel's inside", "wide dashes and the inside
    /// by mix").
    fn shape(&self, memory: &mut runtime::Memory, figures: &[Figure], rule: FillRule) {
        if self.rop2 == R2_NOP {
            return;
        }
        let polygons: Vec<Vec<Fix>> = figures
            .iter()
            .map(|f| f.points.iter().map(|&(x, y)| Fix::new(x, y)).collect())
            .collect();
        let mut inside = fill_polygons(&polygons, rule, self.bounds());
        let Some(mut edge) = self.edge(figures) else {
            self.brush(memory, &inside);
            self.lines(memory, figures);
            return;
        };
        if self.rop2 != R2_COPYPEN {
            let covered = region(&edge);
            inside = spans(&region(&inside).combine(&covered, RgnOp::Diff));
            edge = spans(&covered);
        }
        self.brush(memory, &inside);
        self.paint_spans(memory, &edge);
    }

    /// Fills `spans` with the DC's brush.
    fn brush(&self, memory: &mut runtime::Memory, spans: &[Span]) {
        for &span in spans {
            super::fill::fill_rect(memory, self.hdc, span, self.rop2);
        }
    }
}

fn region(spans: &[Span]) -> Region {
    let rects: Vec<RECT> = spans
        .iter()
        .map(|&(left, top, right, bottom)| RECT {
            left,
            top,
            right,
            bottom,
        })
        .collect();
    Region::from_rects(&rects)
}

fn spans(region: &Region) -> Vec<Span> {
    region
        .rects
        .iter()
        .map(|r| (r.left, r.top, r.right, r.bottom))
        .collect()
}

/// Draws `figures` with `hdc`'s pen, whatever its kind.
pub(crate) fn stroke_figures(memory: &mut runtime::Memory, hdc: HDC, figures: &[Figure]) {
    if let Some(s) = Stroke::of(hdc) {
        s.lines(memory, figures);
        s.done(memory);
    }
}

/// A figure through whole device points.
pub(crate) fn figure(points: &[POINT], closed: bool) -> Figure {
    Figure {
        points: points
            .iter()
            .map(|p| (f64::from(p.x), f64::from(p.y)))
            .collect(),
        closed,
    }
}

/// How far inside its rectangle a shape is drawn with a wide PS_INSIDEFRAME pen of device width `w`,
/// to stay in it (CreatePen): from the first pixel, and from the last.
fn inside(w: i32) -> (i32, i32) {
    (w >> 1, w.saturating_sub(1) >> 1)
}

/// The box a shape given by the device rectangle `r` (right and bottom excluded) is drawn along
/// with `kind`, a pen of `style`: its outermost pixels, or for a wide PS_INSIDEFRAME pen those
/// further in. A pen wider than the rectangle keeps its width and the sides change places
/// (recorded: "inside frames").
fn frame(style: u32, kind: &PenKind, r: RECT) -> RECT {
    let last = RECT {
        left: r.left,
        top: r.top,
        right: r.right.saturating_sub(1),
        bottom: r.bottom.saturating_sub(1),
    };
    let PenKind::Wide(pen) = kind else {
        return last;
    };
    if style & PS_STYLE_MASK != PS_INSIDEFRAME {
        return last;
    }
    let (ux, uy) = pen.to_device.unit_extent();
    let pixels = |u: f64| ((2.0 * pen.half * u).round() as i32).max(1);
    let ((l, right), (t, b)) = (inside(pixels(ux)), inside(pixels(uy)));
    RECT {
        left: last.left.saturating_add(l),
        top: last.top.saturating_add(t),
        right: last.right.saturating_sub(right),
        bottom: last.bottom.saturating_sub(b),
    }
}

/// `frame`'s sides as an outline's coordinates: left, top, right, bottom.
fn frame_sides(style: u32, kind: &PenKind, r: RECT) -> (P, P) {
    let f = frame(style, kind, r);
    (
        (f.left.into(), f.top.into()),
        (f.right.into(), f.bottom.into()),
    )
}

/// Rectangle with a pen that isn't plain: `r` is its device rectangle, not empty. The outline runs
/// all the way round in the DC's arc direction (SetArcDirection), counterclockwise from the top
/// right corner or clockwise from the bottom right one (recorded), and a rectangle of one pixel has
/// none with a pen that thin (dib.c "rectangles"). A geometric pen's inside is that of `shape`,
/// however narrow the pen; a cosmetic one's lies within all four edges, so that a gap on the left
/// or top stays as it is (recorded: "cosmetic pens").
pub(crate) fn rectangle(memory: &mut runtime::Memory, hdc: HDC, r: RECT) {
    let Some(s) = Stroke::of(hdc) else { return };
    let ((l, t), (right, b)) = frame_sides(s.log.style, &s.kind, r);
    let mut points = vec![(right, t), (l, t), (l, b), (right, b)];
    if s.clockwise {
        points.reverse();
    }
    let outline = Figure {
        points,
        closed: true,
    };
    if matches!(s.kind, PenKind::Wide(_)) || is_geometric(&s.log) {
        s.shape(memory, &[outline], FillRule::Alternate);
        s.done(memory);
        return;
    }
    let (right, bottom) = (r.right.saturating_sub(1), r.bottom.saturating_sub(1));
    let (left, top) = (r.left.saturating_add(1), r.top.saturating_add(1));
    if left < right && top < bottom {
        s.brush(memory, &[(left, top, right, bottom)]);
    }
    s.lines(memory, &[outline]);
    s.done(memory);
}

/// Rectangle in GM_ADVANCED: the polygon through its mapped `corners`, from the given left top one
/// over the right top one, whatever the arc direction, and not drawn further in with a
/// PS_INSIDEFRAME pen (recorded: "rectangles in GM_ADVANCED").
pub(crate) fn rectangle_corners(memory: &mut runtime::Memory, hdc: HDC, corners: &[POINT; 4]) {
    if let Some(s) = Stroke::of(hdc) {
        s.shape(memory, &[figure(corners, true)], FillRule::Alternate);
        s.done(memory);
    }
}

/// RoundRect with a wide pen: `r` is its device rectangle, `corner` the width and height of the
/// ellipse its corners are quarters of. False for another pen, which draws the caller's outline.
pub(crate) fn wide_round_rect(
    memory: &mut runtime::Memory,
    hdc: HDC,
    r: RECT,
    corner: P,
    clockwise: bool,
) -> bool {
    use std::f64::consts::FRAC_PI_2;
    let Some(s) = Stroke::of(hdc).filter(|s| matches!(s.kind, PenKind::Wide(_))) else {
        return false;
    };
    let ((l, t), (right, b)) = frame_sides(s.log.style, &s.kind, r);
    let inset = (l - f64::from(r.left), t - f64::from(r.top));
    let rx = ((corner.0 - 1.0) / 2.0 - inset.0)
        .min((right - l) / 2.0)
        .max(0.0);
    let ry = ((corner.1 - 1.0) / 2.0 - inset.1)
        .min((b - t) / 2.0)
        .max(0.0);
    // Counterclockwise from the top right corner's end: each corner a quarter turn back.
    let mut points = Vec::new();
    for (c, start) in [
        ((right - rx, t + ry), 0.0),
        ((l + rx, t + ry), 3.0),
        ((l + rx, b - ry), 2.0),
        ((right - rx, b - ry), 1.0),
    ] {
        points.extend(ellipse_points(c, (rx, ry), start * FRAC_PI_2, -FRAC_PI_2));
    }
    if clockwise {
        points.reverse();
    }
    let outline = Figure {
        points,
        closed: true,
    };
    s.shape(memory, &[outline], FillRule::Alternate);
    s.done(memory);
    true
}

/// Arc with a wide pen: the ellipse in device rectangle `r`, from the ray through `from` to the
/// one through `to`. False for another pen, which draws the caller's points. A PS_INSIDEFRAME pen
/// wider than the rectangle draws nothing (recorded: "inside frames"). One only
/// higher than it does draw; no test holds that, as our curve's pixels differ from Wine's (3463), and
/// Wine damages its heap there with pens some 6 pixels too wide.
pub(crate) fn wide_arc(
    memory: &mut runtime::Memory,
    hdc: HDC,
    r: RECT,
    (from, to): (POINT, POINT),
    clockwise: bool,
) -> bool {
    use std::f64::consts::TAU;
    let Some(s) = Stroke::of(hdc).filter(|s| matches!(s.kind, PenKind::Wide(_))) else {
        return false;
    };
    let ((l, t), (right, b)) = frame_sides(s.log.style, &s.kind, r);
    if right < l {
        return true;
    }
    let c = ((l + right) / 2.0, (t + b) / 2.0);
    let radius = ((right - l) / 2.0, (b - t).abs() / 2.0);
    // Where a ray meets the ellipse, as its parameter.
    let angle = |p: POINT| {
        let x = (f64::from(p.x) - c.0) * radius.1;
        let y = (f64::from(p.y) - c.1) * radius.0;
        y.atan2(x)
    };
    let start = angle(from);
    // Down is positive, so clockwise is the way angles grow. The same ray twice is the whole
    // ellipse (Arc).
    let mut sweep = (angle(to) - start).rem_euclid(TAU);
    if !clockwise {
        sweep -= TAU;
    }
    let whole = sweep.abs() < 1e-9 || sweep.abs() > TAU - 1e-9;
    if whole {
        sweep = if clockwise { TAU } else { -TAU };
    }
    let mut points = ellipse_points(c, radius, start, sweep);
    if whole {
        points.pop();
    }
    let arc = Figure {
        points,
        closed: whole,
    };
    s.lines(memory, &[arc]);
    s.done(memory);
    true
}

/// The box a shape in device rectangle `r` marks with `log`, a pen that isn't plain, in DC `dc`: it
/// reaches past what it is drawn along, which for a PS_INSIDEFRAME pen lies further in unless
/// the shape is `cornered` (rectangle_corners).
pub(crate) fn pen_box(dc: &super::DC, log: &PenLog, r: RECT, cornered: bool) -> RECT {
    let along = if cornered || log.style & PS_STYLE_MASK != PS_INSIDEFRAME {
        r
    } else {
        let f = frame(log.style, &pen_kind(log, &dc.mapping, dc.miter_limit), r);
        // (The sides of a rectangle narrower than the pen change places.)
        RECT {
            left: f.left.min(f.right),
            top: f.top.min(f.bottom),
            right: f.left.max(f.right).saturating_add(1),
            bottom: f.top.max(f.bottom).saturating_add(1),
        }
    };
    let by = super::bounds::pen_bounds_inflate(dc, Some(log));
    RECT {
        left: along.left.saturating_sub(by),
        top: along.top.saturating_sub(by),
        right: along.right.saturating_add(by),
        bottom: along.bottom.saturating_add(by),
    }
}

/// Whether `pen` isn't plain under DC `hdc`'s `mapping`, and the box RoundRect or Arc marks with
/// it in device rectangle `r`: pen_box's when it isn't.
pub(crate) fn marked_box(hdc: HDC, r: RECT, pen: HPEN, mapping: &Mapping) -> (bool, RECT) {
    let Some(log) = super::pen::logpen_of(pen).filter(|log| !is_plain(log, mapping)) else {
        return (false, r);
    };
    let marked = super::lock()
        .dcs
        .get(hdc)
        .map_or(r, |dc| pen_box(dc, &log, r, false));
    (true, marked)
}

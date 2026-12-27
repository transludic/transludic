// SPDX-License-Identifier: Apache-2.0
//! Styled cosmetic lines: 1 pixel wide lines of dashes and gaps.
//!
//! A cosmetic line's style is measured in style units, which the display makes 3 pixels long, and
//! moves on by a pixel for each step along the line's longer axis ("Styled Cosmetic Lines" and
//! GDIINFO, learn.microsoft.com: "The dots in the predefined line style PS_DOT are each one unit
//! long"). PS_DASH is then 18 pixels and a gap of 6, starting anew with each line and running on
//! round the corners of a figure, the end point of each line left out: the hashes of the pixels
//! Windows draws in Wine's dlls/gdi32/tests/dib.c ("clipped dashed ...", "rectangles") show it.
//! The gaps have the background colour in OPAQUE mode and stay as they are in TRANSPARENT, and
//! always with an ExtCreatePen pen ("SetBkMode does not affect lines drawn using a pen created by the
//! ExtCreatePen function").
// provenance-default: clean learn.microsoft.com "Styled Cosmetic Lines", GDIINFO, CreatePen, ExtCreatePen, SetBkMode; Wine dlls/gdi32/tests/dib.c

use crate::POINT;

use super::{Bitmap, draw_clip::DrawClip, scan_fill::Span};

/// The pixels in a style unit.
const UNIT: u32 = 3;

const PS_DASH: u32 = 1;
const PS_DOT: u32 = 2;
const PS_DASHDOT: u32 = 3;
const PS_DASHDOTDOT: u32 = 4;
const PS_USERSTYLE: u32 = 7;
const PS_ALTERNATE: u32 = 8;

/// The dashes and gaps of `style`, in turn: an even number of lengths, empty for a solid line.
/// Lengths are pixels for a cosmetic pen and world units for a geometric one of `width` units,
/// whose predefined styles count pen widths (3 to 1 for a dash and its gap, 1 to 1 for a dot:
/// dib.c "dashed wide brushed pen"). An odd user style starts its second turn with a gap
/// (ExtCreatePen).
pub(crate) fn lengths(style: u32, entries: &[u32], geometric: Option<u32>) -> Vec<u32> {
    let (units, one): (&[u32], u32) = match (style, geometric) {
        (PS_DASH, None) => (&[6, 2], UNIT),
        (PS_DOT, None) => (&[1, 1], UNIT),
        (PS_DASHDOT, None) => (&[3, 2, 1, 2], UNIT),
        (PS_DASHDOTDOT, None) => (&[3, 1, 1, 1, 1, 1], UNIT),
        (PS_ALTERNATE, None) => (&[1, 1], 1),
        (PS_USERSTYLE, None) => (entries, UNIT),
        (PS_DASH, Some(w)) => (&[3, 1], w),
        (PS_DOT, Some(w)) => (&[1, 1], w),
        (PS_DASHDOT, Some(w)) => (&[3, 1, 1, 1], w),
        (PS_DASHDOTDOT, Some(w)) => (&[3, 1, 1, 1, 1, 1], w),
        (PS_USERSTYLE, Some(_)) => (entries, 1),
        _ => (&[], 1),
    };
    let turns = if units.len() & 1 == 0 { 1 } else { 2 };
    std::iter::repeat_n(units, turns)
        .flatten()
        .map(|u| u.saturating_mul(one))
        .collect()
}

/// The dashes and gaps `lengths` of a predefined style with caps on every dash, `width` long
/// together: the caps are part of a dash's length and its gap stays, so a dot is its caps alone. (Recorded:
/// testdata/pen_pictures.wine.txt "geometric dashes by cap". A user style's lengths don't count
/// the caps.)
pub(crate) fn less_caps(lengths: &mut [f64], width: f64) {
    for (i, l) in lengths.iter_mut().enumerate() {
        *l = if i & 1 == 0 {
            (*l - width).max(0.0)
        } else {
            *l + width
        };
    }
}

/// The dashes of a cosmetic pen and the masks its pixels are mixed with.
pub(crate) struct DashPen {
    /// Where each dash or gap ends, from the pattern's start.
    ends: Vec<u64>,
    dash: (u32, u32),
    gap: Option<(u32, u32)>,
}

impl DashPen {
    /// `lengths` from `lengths()`; a pattern of no length at all is solid.
    pub(crate) fn new(lengths: &[u32], dash: (u32, u32), gap: Option<(u32, u32)>) -> DashPen {
        let mut ends = Vec::with_capacity(lengths.len());
        let mut at = 0u64;
        for &l in lengths {
            at = at.saturating_add(u64::from(l));
            ends.push(at);
        }
        if at == 0 {
            ends.clear();
        }
        DashPen { ends, dash, gap }
    }

    /// The masks of the pixel `step` steps into the figure.
    fn at(&self, step: u64) -> Option<(u32, u32)> {
        let Some(place) = self.ends.last().and_then(|t| step.checked_rem(*t)) else {
            return Some(self.dash);
        };
        let entry = self.ends.partition_point(|&end| end <= place);
        if entry & 1 == 0 {
            Some(self.dash)
        } else {
            self.gap
        }
    }

    /// Draws the lines through `points` (device units), from the pattern's start; closed: and
    /// back to the first point.
    pub(crate) fn draw(
        &self,
        memory: &mut runtime::Memory,
        bmp: &Bitmap,
        clip: &DrawClip,
        points: &[POINT],
        closed: bool,
    ) {
        self.walk(bmp, points, closed, |x, y, (and, xor)| {
            if clip.contains(x, y) {
                let pixel = (x, y, x.saturating_add(1), y.saturating_add(1));
                super::fill::solid_rect(memory, bmp, pixel, and, xor);
            }
        });
    }

    /// The pixels `draw` reaches in `bmp`, neighbours in a row together. One that the lines come by
    /// twice is there twice.
    pub(crate) fn pixels(&self, bmp: &Bitmap, points: &[POINT], closed: bool) -> Vec<Span> {
        let mut spans: Vec<Span> = Vec::new();
        self.walk(bmp, points, closed, |x, y, _| {
            let after = x.saturating_add(1);
            match spans.last_mut() {
                Some(s) if s.1 == y && s.2 == x => s.2 = after,
                Some(s) if s.1 == y && s.0 == after => s.0 = x,
                _ => spans.push((x, y, after, y.saturating_add(1))),
            }
        });
        spans
    }

    /// Calls `pixel` with each pixel of `bmp` on the lines of `draw` and its masks.
    fn walk(
        &self,
        bmp: &Bitmap,
        points: &[POINT],
        closed: bool,
        mut pixel: impl FnMut(i32, i32, (u32, u32)),
    ) {
        let (w, h) = (i64::from(bmp.width), i64::from(bmp.height));
        let mut steps = 0u64;
        let first = closed.then(|| points.first()).flatten();
        for (a, b) in points.iter().zip(points.iter().skip(1).chain(first)) {
            super::dc::for_each_line_point_stepped(*a, *b, w, h, |x, y, step| {
                let step = steps.saturating_add(u64::try_from(step).unwrap_or(0));
                let (Ok(x), Ok(y)) = (i32::try_from(x), i32::try_from(y)) else {
                    return;
                };
                if let Some(masks) = self.at(step) {
                    pixel(x, y, masks);
                }
            });
            steps = steps.saturating_add(u64::from(a.x.abs_diff(b.x).max(a.y.abs_diff(b.y))));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn predefined_and_user_styles() {
        assert_eq!(lengths(PS_DASH, &[], None), [18, 6]);
        assert_eq!(lengths(PS_DOT, &[], None), [3, 3]);
        assert_eq!(lengths(PS_DASHDOT, &[], None), [9, 6, 3, 6]);
        assert_eq!(lengths(PS_DASHDOTDOT, &[], None), [9, 3, 3, 3, 3, 3]);
        assert_eq!(lengths(PS_DASHDOT, &[], Some(5)), [15, 5, 5, 5]);
        assert_eq!(
            lengths(PS_USERSTYLE, &[4, 1, 2], Some(9)),
            [4, 1, 2, 4, 1, 2]
        );
        assert_eq!(lengths(PS_USERSTYLE, &[4, 1], None), [12, 3]);
        assert!(lengths(0, &[], None).is_empty());
    }

    #[test]
    fn a_dash_with_caps_is_as_long_as_one_without() {
        let mut dashdot = [15.0, 5.0, 5.0, 5.0];
        less_caps(&mut dashdot, 5.0);
        assert_eq!(dashdot, [10.0, 10.0, 0.0, 10.0]);
    }

    #[test]
    fn places_in_the_pattern() {
        let (on, off) = ((1, 2), (3, 4));
        let pen = DashPen::new(&[2, 1], on, Some(off));
        let got: Vec<_> = (0..6).map(|s| pen.at(s)).collect();
        let (d, g) = (Some(on), Some(off));
        assert_eq!(got, [d, d, g, d, d, g]);
        assert_eq!(DashPen::new(&[2, 1], on, None).at(2), None);
        assert_eq!(DashPen::new(&[0, 0], on, None).at(7), Some(on));
        assert_eq!(DashPen::new(&[], on, None).at(u64::MAX), Some(on));
    }
}

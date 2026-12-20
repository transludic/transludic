//! A GDI region as Windows and Wine keep one: rectangles sorted top to bottom, then left to
//! right, in "bands" (runs of rectangles sharing a top and bottom), with no two rectangles in a
//! band touching and no two adjacent bands that could be one. Wine: dlls/win32u/region.c
//! (REGION_RegionOp with REGION_Coalesce). Every operation here rebuilds that canonical form
//! from scratch, so a region's rectangles (GetRegionData's) are the ones Wine's would be.

use crate::RECT;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Region {
    /// The rectangles, in canonical order; empty for an empty region.
    pub rects: Vec<RECT>,
}

/// CombineRgn's modes (RGN_AND .. RGN_COPY, Wine include/wingdi.h).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum RgnOp {
    And = 1,
    Or = 2,
    Xor = 3,
    Diff = 4,
}

/// Merge sorted, possibly overlapping x intervals into disjoint, non-touching ones.
fn merge(mut spans: Vec<(i32, i32)>) -> Vec<(i32, i32)> {
    spans.sort();
    let mut out: Vec<(i32, i32)> = Vec::new();
    for (l, r) in spans {
        if l >= r {
            continue;
        }
        match out.last_mut() {
            Some(last) if l <= last.1 => last.1 = last.1.max(r),
            _ => out.push((l, r)),
        }
    }
    out
}

/// The x intervals of `rects` covering the band [y0, y1) (each rect covers all or none of it).
fn spans_at(rects: &[RECT], y0: i32, y1: i32) -> Vec<(i32, i32)> {
    merge(
        rects
            .iter()
            .filter(|r| r.top <= y0 && r.bottom >= y1)
            .map(|r| (r.left, r.right))
            .collect(),
    )
}

/// Combine two disjoint interval lists by `op`.
fn combine_spans(a: &[(i32, i32)], b: &[(i32, i32)], op: RgnOp) -> Vec<(i32, i32)> {
    let mut xs: Vec<i32> = a.iter().chain(b).flat_map(|&(l, r)| [l, r]).collect();
    xs.sort();
    xs.dedup();
    let inside = |s: &[(i32, i32)], x: i32| s.iter().any(|&(l, r)| l <= x && x < r);
    let mut out = Vec::new();
    for (&x0, &x1) in xs.iter().zip(xs.iter().skip(1)) {
        let (ia, ib) = (inside(a, x0), inside(b, x0));
        let keep = match op {
            RgnOp::And => ia && ib,
            RgnOp::Or => ia || ib,
            RgnOp::Xor => ia != ib,
            RgnOp::Diff => ia && !ib,
        };
        if keep {
            out.push((x0, x1));
        }
    }
    merge(out)
}

impl Region {
    pub fn empty() -> Region {
        Region::default()
    }

    /// A rectangle's region; an empty or inverted one is empty (Wine: CreateRectRgn orders the
    /// coordinates first, see `from_rect_ordered`).
    pub fn from_rect(r: RECT) -> Region {
        if r.left >= r.right || r.top >= r.bottom {
            return Region::empty();
        }
        Region { rects: vec![r] }
    }

    /// CreateRectRgn's: the coordinates are put in order first (Wine: dlls/win32u/region.c
    /// NtGdiSetRectRgn).
    pub fn from_rect_ordered(r: RECT) -> Region {
        Region::from_rect(RECT {
            left: r.left.min(r.right),
            top: r.top.min(r.bottom),
            right: r.left.max(r.right),
            bottom: r.top.max(r.bottom),
        })
    }

    /// The region covered by any of `rects` (ExtCreateRegion's union), in canonical form.
    pub fn from_rects(rects: &[RECT]) -> Region {
        Region::build(rects, &[], RgnOp::Or)
    }

    /// The canonical region of `a op b`.
    fn build(a: &[RECT], b: &[RECT], op: RgnOp) -> Region {
        let valid = |r: &&RECT| r.left < r.right && r.top < r.bottom;
        let a: Vec<RECT> = a.iter().filter(valid).copied().collect();
        let b: Vec<RECT> = b.iter().filter(valid).copied().collect();
        let mut ys: Vec<i32> = a.iter().chain(&b).flat_map(|r| [r.top, r.bottom]).collect();
        ys.sort();
        ys.dedup();
        let mut bands: Vec<(i32, i32, Vec<(i32, i32)>)> = Vec::new();
        for (&y0, &y1) in ys.iter().zip(ys.iter().skip(1)) {
            let spans = combine_spans(&spans_at(&a, y0, y1), &spans_at(&b, y0, y1), op);
            if spans.is_empty() {
                continue;
            }
            // Coalesce with the band above when it touches and has the same spans.
            if let Some(last) = bands.last_mut() {
                if last.1 == y0 && last.2 == spans {
                    last.1 = y1;
                    continue;
                }
            }
            bands.push((y0, y1, spans));
        }
        let rects = bands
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

    /// CombineRgn(dst, self, other, op).
    pub fn combine(&self, other: &Region, op: RgnOp) -> Region {
        Region::build(&self.rects, &other.rects, op)
    }

    /// The bounding rectangle (all zero for an empty region, as Wine's extents).
    pub fn bounds(&self) -> RECT {
        if self.rects.is_empty() {
            return RECT::default();
        }
        RECT {
            left: self.rects.iter().map(|r| r.left).min().unwrap_or(0),
            top: self.rects.first().map_or(0, |r| r.top),
            right: self.rects.iter().map(|r| r.right).max().unwrap_or(0),
            bottom: self.rects.last().map_or(0, |r| r.bottom),
        }
    }

    pub fn offset(&self, dx: i32, dy: i32) -> Region {
        Region {
            rects: self
                .rects
                .iter()
                .map(|r| RECT {
                    left: r.left.saturating_add(dx),
                    top: r.top.saturating_add(dy),
                    right: r.right.saturating_add(dx),
                    bottom: r.bottom.saturating_add(dy),
                })
                .collect(),
        }
    }

    /// The region mirrored in a `width`-wide area, x becoming width - x (Wine:
    /// dlls/win32u/region.c REGION_MirrorRegion, for LAYOUT_RTL DCs).
    pub fn mirror(&self, width: i32) -> Region {
        let rects: Vec<RECT> = self
            .rects
            .iter()
            .map(|r| RECT {
                left: width.saturating_sub(r.right),
                top: r.top,
                right: width.saturating_sub(r.left),
                bottom: r.bottom,
            })
            .collect();
        Region::from_rects(&rects)
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        self.rects
            .iter()
            .any(|r| r.left <= x && x < r.right && r.top <= y && y < r.bottom)
    }

    /// GetRegionData's RGNDATA: an RGNDATAHEADER (dwSize 32, iType RDH_RECTANGLES, nCount,
    /// nRgnSize, rcBound) and the rectangles. Wine: dlls/win32u/region.c NtGdiGetRegionData
    /// (nRgnSize is the rectangles' bytes).
    pub fn rgndata(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.rects.len().saturating_mul(16).saturating_add(32));
        let n = self.rects.len() as u32;
        out.extend_from_slice(&32u32.to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes()); // RDH_RECTANGLES
        out.extend_from_slice(&n.to_le_bytes());
        out.extend_from_slice(&n.saturating_mul(16).to_le_bytes());
        let b = self.bounds();
        for v in [b.left, b.top, b.right, b.bottom] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        for r in &self.rects {
            for v in [r.left, r.top, r.right, r.bottom] {
                out.extend_from_slice(&v.to_le_bytes());
            }
        }
        out
    }

    /// ExtCreateRegion's reading of an RGNDATA (`bytes`, at least the header): None when it
    /// isn't one Wine takes (dlls/win32u/region.c NtGdiExtCreateRegion: dwSize must be at least
    /// sizeof(RGNDATAHEADER); another iType is only warned about, "XP doesn't care about the
    /// type"; nCount rectangles follow at Buffer, offset 32).
    pub fn from_rgndata(bytes: &[u8]) -> Option<Region> {
        let word = |i: usize| -> Option<u32> {
            let at = i.checked_mul(4)?;
            Some(u32::from_le_bytes(
                bytes.get(at..at.checked_add(4)?)?.try_into().ok()?,
            ))
        };
        if word(0)? < 32 {
            return None;
        }
        if word(1)? != 1 {
            log::warn!("region data of type {} read as RDH_RECTANGLES", word(1)?);
        }
        let n = word(2)? as usize;
        let mut rects = Vec::with_capacity(n.min(4096));
        for k in 0..n {
            let at = k.checked_mul(4)?.checked_add(8)?;
            let w = |i: usize| word(at.checked_add(i)?);
            rects.push(RECT {
                left: w(0)? as i32,
                top: w(1)? as i32,
                right: w(2)? as i32,
                bottom: w(3)? as i32,
            });
        }
        Some(Region::from_rects(&rects))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT {
            left,
            top,
            right,
            bottom,
        }
    }

    /// NtGdiExtCreateRegion (dlls/win32u/region.c) takes a header of at least
    /// sizeof(RGNDATAHEADER), the rectangles after those 32 bytes, and an iType other than
    /// RDH_RECTANGLES ("XP doesn't care about the type"); a smaller dwSize is refused.
    #[test]
    fn rgndata_header_as_wine() {
        let data = |size: u32, ty: u32| {
            let mut b = vec![];
            for w in [size, ty, 1, 16, 0, 0, 8, 8, 0, 0, 8, 8] {
                b.extend_from_slice(&w.to_le_bytes());
            }
            b
        };
        assert!(Region::from_rgndata(&data(32, 1)).is_some());
        assert!(
            Region::from_rgndata(&data(40, 1)).is_some(),
            "a larger header"
        );
        assert!(Region::from_rgndata(&data(32, 2)).is_some(), "another type");
        assert!(Region::from_rgndata(&data(31, 1)).is_none());
    }

    /// Wine's dlls/ddraw/tests/ddraw1.c test_clipper_blt: (0,0)-(320,240) OR
    /// (320,240)-(640,480) is two rectangles in two bands, bounded by (0,0)-(640,480).
    #[test]
    fn or_of_diagonal_rects_is_two_bands() {
        let a = Region::from_rect(r(0, 0, 320, 240));
        let b = Region::from_rect(r(320, 240, 640, 480));
        let u = a.combine(&b, RgnOp::Or);
        assert_eq!(u.rects, vec![r(0, 0, 320, 240), r(320, 240, 640, 480)]);
        assert_eq!(u.bounds(), r(0, 0, 640, 480));
        let data = u.rgndata();
        assert_eq!(data.len(), 32 + 32);
        assert_eq!(Region::from_rgndata(&data), Some(u));
    }
}

//! What a drawing call may touch: the DC's clip region (clip_region.rs, device units) on top of
//! its bitmap, which every writer already clips to. Wine's dibdrv draws each primitive through
//! get_clipped_rects(dib, rect, pdev->clip), pdev->clip being the DC's total region (the visible
//! area, a memory DC's bitmap, and the clip region): dlls/win32u/dibdrv/dc.c get_clipped_rects
//! and dibdrv_SetDeviceClipping. Every gdi32 writer calls this one helper (issue 1488).
// provenance-default: wine-informed dlls/win32u/dibdrv/dc.c get_clipped_rects, dibdrv_SetDeviceClipping

use crate::{RECT, gdi32::HDC, region::Region};

/// A DC's clip for drawing: None when it has no clip region (only the bitmap clips).
pub(crate) struct DrawClip(Option<Region>);

/// The clip's spans (left, right) in one device row: None when the DC has no clip region.
pub(crate) struct RowClip(Option<Vec<(i32, i32)>>);

impl DrawClip {
    /// `hdc`'s clip (no allocation when it has no clip region).
    pub(crate) fn of(hdc: HDC) -> DrawClip {
        // (Every drawing path asks for the clip: drawing on a metafile DC is logged here.)
        super::metafile::note_unrecorded(hdc, false);
        DrawClip(super::clip_region::dc_clip(hdc))
    }

    /// This clip cut to `region` as well (device units).
    pub(crate) fn and(self, region: Region) -> DrawClip {
        DrawClip(Some(match self.0 {
            Some(r) => r.combine(&region, crate::region::RgnOp::And),
            None => region,
        }))
    }

    /// No clip region: everything the bitmap holds may be drawn.
    pub(crate) fn none() -> DrawClip {
        DrawClip(None)
    }

    pub(crate) fn is_set(&self) -> bool {
        self.0.is_some()
    }

    /// The clip region's extents; None without one.
    pub(crate) fn extents(&self) -> Option<RECT> {
        self.0.as_ref().map(|r| r.bounds())
    }

    /// Whether device pixel (x, y) may be drawn.
    pub(crate) fn contains(&self, x: i32, y: i32) -> bool {
        self.0.as_ref().is_none_or(|r| r.contains(x, y))
    }

    /// The parts of the ordered device rectangle (left, top, right, bottom) inside the clip,
    /// top to bottom: the rectangle itself without a clip region. Wine: get_clipped_rects
    /// (each region rectangle intersected with it, the empty ones left out).
    pub(crate) fn rects(&self, (l, t, r, b): (i32, i32, i32, i32)) -> Vec<(i32, i32, i32, i32)> {
        let Some(region) = &self.0 else {
            return vec![(l, t, r, b)];
        };
        region
            .rects
            .iter()
            .filter_map(|c: &RECT| {
                let o = (l.max(c.left), t.max(c.top), r.min(c.right), b.min(c.bottom));
                (o.0 < o.2 && o.1 < o.3).then_some(o)
            })
            .collect()
    }

    /// The clip's spans in device row `y`.
    pub(crate) fn row(&self, y: i32) -> RowClip {
        RowClip(self.0.as_ref().map(|r| {
            r.rects
                .iter()
                .filter(|c| c.top <= y && y < c.bottom)
                .map(|c| (c.left, c.right))
                .collect()
        }))
    }
}

impl RowClip {
    /// Whether column `x` of the row may be drawn.
    pub(crate) fn contains(&self, x: i32) -> bool {
        self.0
            .as_ref()
            .is_none_or(|s| s.iter().any(|&(l, r)| l <= x && x < r))
    }
}

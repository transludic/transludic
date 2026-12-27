// SPDX-License-Identifier: Apache-2.0
//! The six hatches of CreateHatchBrush and BS_HATCHED pens: 8 x 8 pixel patterns laid from the
//! DC's brush origin, their lines in the brush's colour, the rest in the DC's background colour
//! (OPAQUE) or left alone (TRANSPARENT), under the DC's ROP2.
//!
//! Which pixels carry the lines comes from the hash of the pixels Windows draws in Wine's
//! dlls/gdi32/tests/dib.c ("hatch brushes"): of the 4096 ways to place a horizontal, a vertical
//! and two diagonal lines in 8 x 8 pixels, one gives it: row 3, column 4, x = y and x + y = 7.
// provenance-default: clean learn.microsoft.com CreateHatchBrush, SetBkMode, SetBrushOrgEx; Wine dlls/gdi32/tests/dib.c "hatch brushes"

use crate::{POINT, bitmap_format::Bitmap};

use super::{
    HDC, LogBrush,
    draw_clip::DrawClip,
    fill::{R2_NOP, get_px, pixel_color, rop2_masks, set_px},
    scan_fill::Span,
};

/// The last hatch style with lines (HS_DIAGCROSS).
const HS_DIAGCROSS: u32 = 5;

/// Whether the hatch `style` (HS_HORIZONTAL 0, HS_VERTICAL 1, HS_FDIAGONAL 2 "\", HS_BDIAGONAL
/// 3 "/", HS_CROSS 4, HS_DIAGCROSS 5) has a line at (x, y) of its 8 x 8 pixels.
fn has_line(style: u32, x: u32, y: u32) -> bool {
    let (across, down) = (y == 3, x == 4);
    let (falling, rising) = (x == y, x.saturating_add(y) == 7);
    match style {
        0 => across,
        1 => down,
        2 => falling,
        3 => rising,
        4 => across || down,
        _ => falling || rising,
    }
}

/// A hatch ready to paint: the AND and XOR masks of a line's pixel and of one between lines
/// (None: it stays).
pub(crate) struct Hatch {
    pub style: u32,
    pub line: (u32, u32),
    pub between: Option<(u32, u32)>,
}

impl Hatch {
    /// None for a style without lines.
    pub(crate) fn new(style: u32, line: (u32, u32), between: Option<(u32, u32)>) -> Option<Hatch> {
        (style <= HS_DIAGCROSS).then_some(Hatch {
            style,
            line,
            between,
        })
    }

    /// The masks of the pattern's row `y`, its leftmost pixel first.
    fn row(&self, y: u32) -> [Option<(u32, u32)>; 8] {
        [0, 1, 2, 3, 4, 5, 6, 7].map(|x| {
            if has_line(self.style, x, y) {
                Some(self.line)
            } else {
                self.between
            }
        })
    }

    /// Paints `rects` (inside the DC's clip) of `bmp`, the pattern's corner at `org`.
    pub(crate) fn paint(
        &self,
        memory: &mut runtime::Memory,
        bmp: &Bitmap,
        rects: &[Span],
        org: POINT,
    ) {
        let bpp = u32::from(bmp.bit_count);
        if bmp.pixels == 0 || !matches!(bpp, 1 | 4 | 8 | 16 | 24 | 32) {
            crate::faked::faked!(
                "gdi32",
                "hatched fill into a bitmap without pixels or of an unknown depth: nothing drawn"
            );
            return;
        }
        // (A host surface's alpha byte stays opaque, as in solid fills.)
        let alpha = if bpp == 32 && !bmp.bgrx && !bmp.bitfields {
            0xff00_0000
        } else {
            0
        };
        #[cfg(test)]
        super::bitmap::test_in_draw();
        let (width, height) = (i64::from(bmp.width), i64::from(bmp.height));
        let stride = bmp.stride() as usize;
        let Some(pixels) = crate::guest::bytes_mut(memory, bmp.pixels, bmp.pixels_len()) else {
            return;
        };
        for &(l, t, r, b) in rects {
            let (l, r) = (i64::from(l).max(0), i64::from(r).min(width));
            for y in i64::from(t).max(0)..i64::from(b).min(height) {
                let line = if bmp.is_bottom_up {
                    height.saturating_sub(y).saturating_sub(1)
                } else {
                    y
                };
                let at = usize::try_from(line).unwrap_or(0).saturating_mul(stride);
                let Some(line) = pixels.get_mut(at..at.saturating_add(stride)) else {
                    continue;
                };
                let row = self.row((y.wrapping_sub(i64::from(org.y)) & 7) as u32);
                for x in l..r {
                    let i = (x.wrapping_sub(i64::from(org.x)) & 7) as usize;
                    let Some((and, xor)) = row.get(i).copied().flatten() else {
                        continue;
                    };
                    let x = x as usize;
                    set_px(line, x, bpp, ((get_px(line, x, bpp) & and) ^ xor) | alpha);
                }
            }
        }
    }
}

/// Fills the device rectangle `rect` (left, top, right, bottom, in order) of `hdc`'s bitmap
/// `bmp` with the hatched brush `brush` under `rop2`, inside the clip region.
pub(crate) fn fill_hatched(
    memory: &mut runtime::Memory,
    hdc: HDC,
    bmp: &Bitmap,
    brush: LogBrush,
    rect: Span,
    rop2: u32,
) {
    let Some((bk, opaque, org)) = super::lock()
        .dcs
        .get(hdc)
        .map(|dc| (dc.bk_color, dc.bk_mode == super::text::OPAQUE, dc.brush_org))
    else {
        return;
    };
    if rop2 == R2_NOP {
        return;
    }
    let masks = |color| pixel_color(hdc, bmp, color, bk, true).map(|p| rop2_masks(rop2, p));
    let Some(line) = masks(brush.color) else {
        crate::faked::faked!(
            "gdi32",
            "hatched fill into a bitmap of 8 bits or fewer without a colour table: nothing drawn"
        );
        return;
    };
    let between = if opaque { masks(bk) } else { None };
    if let Some(hatch) = Hatch::new(brush.hatch, line, between) {
        hatch.paint(memory, bmp, &DrawClip::of(hdc).rects(rect), org);
    }
}

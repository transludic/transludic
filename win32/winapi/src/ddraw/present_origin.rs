//! Where a primary surface shows on the host canvas. A primary is the whole screen; while the
//! canvas shows the host window's client area (a DDSCL_NORMAL primary of a windowed program:
//! user32::canvas_origin), the canvas's (0,0) is the client area's screen origin, so the
//! primary's pixels from there are what the canvas shows (on Windows the client area shows that
//! part of the screen).

/// The (x, y) shift for a client area whose screen origin is `origin`, or None for none. Each
/// axis on its own: a negative one (the window partly off the screen's left or top edge) is 0.
pub(super) fn shift(origin: (i32, i32)) -> Option<(usize, usize)> {
    let clamp = |v: i32| usize::try_from(v).unwrap_or(0);
    let (ox, oy) = (clamp(origin.0), clamp(origin.1));
    ((ox, oy) != (0, 0)).then_some((ox, oy))
}

/// from_origin within `pixels` itself (a frame's own buffer, which then goes back for the next
/// frame instead of a copy being made): every byte moves to a lower address or stays, so rows
/// moved top-down never overwrite one still to be read.
pub(super) fn shift_in_place(
    pixels: &mut [u8],
    row: usize,
    height: usize,
    bpp: usize,
    ox: usize,
    oy: usize,
) {
    let skip = ox.saturating_mul(bpp).min(row);
    let keep = row.saturating_sub(skip);
    let len = pixels.len();
    for y in 0..height {
        let dst = y.saturating_mul(row);
        let src = y
            .checked_add(oy)
            .filter(|&v| v < height)
            .map(|v| v.saturating_mul(row).saturating_add(skip))
            .filter(|&s| s.saturating_add(keep) <= len && dst.saturating_add(keep) <= len);
        let n = src.map_or(0, |s| {
            pixels.copy_within(s..s.saturating_add(keep), dst);
            keep
        });
        let end = dst.saturating_add(row).min(len);
        if let Some(rest) = pixels.get_mut(dst.saturating_add(n).min(end)..end) {
            rest.fill(0);
        }
    }
}

/// `pixels` (`height` rows of `row` bytes, `bpp` bytes a pixel) moved so the pixel at (ox, oy)
/// is at (0,0), the same size, the rows and columns past the edge 0.
pub(super) fn from_origin(
    pixels: &[u8],
    row: usize,
    height: usize,
    bpp: usize,
    ox: usize,
    oy: usize,
) -> Vec<u8> {
    let mut out = Vec::with_capacity(row.saturating_mul(height));
    let skip = ox.saturating_mul(bpp).min(row);
    let keep = row.saturating_sub(skip);
    for y in 0..height {
        let line = y
            .checked_add(oy)
            .filter(|&v| v < height)
            .map(|v| v.saturating_mul(row).saturating_add(skip))
            .and_then(|start| pixels.get(start..start.saturating_add(keep)));
        let n = line.map_or(0, |l| {
            out.extend_from_slice(l);
            l.len()
        });
        out.extend(std::iter::repeat_n(0u8, row.saturating_sub(n)));
    }
    out
}

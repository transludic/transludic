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

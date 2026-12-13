//! Where a primary surface shows on the host canvas. A primary is the whole screen; while the
//! canvas shows the host window's client area (a DDSCL_NORMAL primary of a windowed program:
//! user32::canvas_origin), the canvas's (0,0) is the client area's screen origin, so the
//! primary's pixels from there are what the canvas shows (on Windows the client area shows that
//! part of the screen).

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
    let mut out = vec![0u8; row.saturating_mul(height)];
    let skip = ox.saturating_mul(bpp).min(row);
    let keep = row - skip; // (skip <= row)
    for (y, dst) in out.chunks_mut(row.max(1)).enumerate() {
        let Some(src_y) = y.checked_add(oy).filter(|&v| v < height) else {
            break;
        };
        let start = src_y.saturating_mul(row).saturating_add(skip);
        if let (Some(src), Some(d)) = (
            pixels.get(start..start.saturating_add(keep)),
            dst.get_mut(..keep),
        ) {
            d.copy_from_slice(src);
        }
    }
    out
}

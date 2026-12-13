//! Where a primary surface shows on the host canvas. A primary is the whole screen; while the
//! canvas shows the host window's client area (a DDSCL_NORMAL primary of a windowed program:
//! user32::canvas_origin), the canvas's (0,0) is the client area's screen origin, so the
//! primary's pixels from there are what the canvas shows (on Windows the client area shows that
//! part of the screen).

/// `pixels` (`height` rows of `row` bytes, `bpp` bytes a pixel) moved so the pixel at (ox, oy)
/// is at (0,0), the same size, the rows and columns past the edge 0. (Red: unchanged.)
#[cfg_attr(not(test), allow(dead_code))] // (red: not used yet)
pub(super) fn from_origin(
    pixels: &[u8],
    row: usize,
    height: usize,
    bpp: usize,
    ox: usize,
    oy: usize,
) -> Vec<u8> {
    let _ = (row, height, bpp, ox, oy);
    pixels.to_vec()
}

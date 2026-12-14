//! present_origin::from_origin: a windowed primary's canvas starts at the client area's screen
//! origin (u32coord).

use super::present_origin::from_origin;

/// A 4x3 8-bit primary seen from (1, 2): row 2 from column 1, then zeros.
#[test]
fn moves_the_origin_and_clears_past_the_edge() {
    let px: Vec<u8> = (0..12).collect();
    assert_eq!(
        from_origin(&px, 4, 3, 1, 1, 2),
        [9, 10, 11, 0, 0, 0, 0, 0, 0, 0, 0, 0]
    );
}

/// 4 bytes a pixel: whole pixels move; (0,0) is the identity; an origin past the surface leaves
/// nothing.
#[test]
fn moves_whole_pixels() {
    let px: Vec<u8> = (0..16).collect(); // 2x2, 4 bytes a pixel
    assert_eq!(
        from_origin(&px, 8, 2, 4, 1, 0),
        [4, 5, 6, 7, 0, 0, 0, 0, 12, 13, 14, 15, 0, 0, 0, 0]
    );
    assert_eq!(from_origin(&px, 8, 2, 4, 0, 0), px);
    assert_eq!(from_origin(&px, 8, 2, 4, 5, 5), [0; 16]);
}

/// The shift for a client origin: each axis on its own, a negative one (a window partly off the
/// screen's left or top) clamped to 0 while the other still shifts; none at (0,0).
#[test]
fn clamps_each_axis() {
    use super::present_origin::shift;
    assert_eq!(shift((14, 33)), Some((14, 33)));
    assert_eq!(shift((-5, 33)), Some((0, 33)));
    assert_eq!(shift((14, -5)), Some((14, 0)));
    assert_eq!(shift((-5, -5)), None);
    assert_eq!(shift((0, 0)), None);
}

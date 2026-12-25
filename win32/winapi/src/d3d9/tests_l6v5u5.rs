//! D3DFMT_L6V5U5 signed 5-bit U/V conversion must clamp -16 without i8 overflow wrap.

use super::fmt;
use super::format::{convert, gl_format};

const GRAY: [[u8; 4]; 256] = [[0; 4]; 256];

#[test]
fn l6v5u5_negative_16_saturates_instead_of_wrapping() {
    let f = gl_format(fmt::L6V5U5).expect("L6V5U5 supported");
    // U = -16 (0x10), V = -16 (0x10 << 5), L = 63 (0x3f << 10)
    let word: u16 = 0x10 | (0x10 << 5) | (0x3f << 10);
    let src = word.to_le_bytes();
    let dst = convert(&f, &src, 2, 1, 1, &GRAY);
    // -16 -> -128 (0x80 as u8), NOT +121 (0x79).
    assert_eq!(dst[0] as i8, -128);
    assert_eq!(dst[1] as i8, -128);
    assert_eq!(dst[2], 127);
    assert_eq!(dst[3], 127);

    // U = +15 (0x0f), V = -15 (0x11 << 5), L = 0
    let word2: u16 = 0x0f | (0x11 << 5);
    let dst2 = convert(&f, &word2.to_le_bytes(), 2, 1, 1, &GRAY);
    assert_eq!(dst2[0] as i8, 127);
    assert_eq!(dst2[1] as i8, -127);
    assert_eq!(dst2[2], 0);
}

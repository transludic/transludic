//! 24/32-bit integer and 32-bit float PCM read as samples, not as pairs of i16 (issue 1780).
//! Expected values are the formats' definitions as Wine's mixer reads them (dlls/dsound/mixer.c
//! get24: the 3 bytes as the top of a 32-bit sample; get32; getieee32: the float, 1.0 full
//! scale), on the mixer's 16-bit scale.

use super::edge_tests::buffer;
use super::*;
use crate::test_util::context;

const DATA: u32 = 0x4000;

fn frame(bytes: &[u8], channels: u32, bits: u32, float: bool) -> (i32, i32) {
    let mut ctx = context();
    crate::guest::write_bytes(&mut ctx.memory, DATA, bytes);
    let mut b = buffer(bytes.len() as u32, channels, bits);
    b.addr = DATA;
    b.format.float = float;
    b.frame_at(&ctx.memory, 0)
}

#[test]
fn twenty_four_bit() {
    // Left 0x7fff80 (near full scale), right 0x800000 (-full scale).
    let f = frame(&[0x80, 0xff, 0x7f, 0x00, 0x00, 0x80], 2, 24, false);
    assert_eq!(f, (0x7fff, -0x8000));
    // Mono -1 (0xffffff): just under zero.
    assert_eq!(frame(&[0xff, 0xff, 0xff], 1, 24, false), (-1, -1));
}

#[test]
fn thirty_two_bit_int() {
    let mut b = Vec::new();
    b.extend(0x4000_0000i32.to_le_bytes());
    b.extend(i32::MIN.to_le_bytes());
    assert_eq!(frame(&b, 2, 32, false), (0x4000, -0x8000));
}

#[test]
fn float() {
    let mut b = Vec::new();
    b.extend(0.5f32.to_le_bytes());
    b.extend((-2.0f32).to_le_bytes());
    // Half scale; out of range clipped.
    assert_eq!(frame(&b, 2, 32, true), (0x4000, -0x8000));
}

#[test]
fn mixable_formats_as_wine() {
    let f = |bits, float| {
        WaveFormat {
            channels: 1,
            bits,
            rate: 22050,
            float,
        }
        .mixable()
    };
    assert!(f(8, false) && f(16, false) && f(24, false) && f(32, false) && f(32, true));
    assert!(!f(64, false) && !f(64, true) && !f(16, true));
}

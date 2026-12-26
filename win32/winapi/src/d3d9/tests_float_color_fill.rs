//! Unit tests for float-format `ColorFill` (`R16F`, `G16R16F`, `A16B16G16R16F`,
//! `R32F`, `G32R32F`, `A32B32G32R32F`) and `f32_to_f16` conversion.

use super::{f32_to_f16, fill_value, format::fmt};

#[test]
fn f32_to_f16_handles_special_and_normalized_values() {
    assert_eq!(f32_to_f16(0.0), 0x0000);
    assert_eq!(f32_to_f16(-0.0), 0x8000);
    assert_eq!(f32_to_f16(1.0), 0x3c00);
    assert_eq!(f32_to_f16(-1.0), 0xbc00);
    assert_eq!(f32_to_f16(0.5), 0x3800);
    assert_eq!(f32_to_f16(f32::INFINITY), 0x7c00);
    assert_eq!(f32_to_f16(f32::NEG_INFINITY), 0xfc00);
    assert_ne!(f32_to_f16(f32::NAN) & 0x03ff, 0);
    // 0xad / 255.0 -> 0x396d (Wine d3d9/tests/visual.c test_color_fill).
    assert_eq!(f32_to_f16(0xad as f32 / 255.0), 0x396d);
}

#[test]
fn fill_value_packs_all_float_formats_from_d3dcolor() {
    let color = 0xdead_beefu32;
    let r = 0xad as f32 / 255.0;
    let g = 0xbe as f32 / 255.0;
    let b = 0xef as f32 / 255.0;
    let a = 0xde as f32 / 255.0;

    let (sz, v) = fill_value(fmt::R32F, color).unwrap();
    assert_eq!(sz, 4);
    assert_eq!(f32::from_le_bytes(v[0..4].try_into().unwrap()), r);

    let (sz, v) = fill_value(fmt::G32R32F, color).unwrap();
    assert_eq!(sz, 8);
    assert_eq!(f32::from_le_bytes(v[0..4].try_into().unwrap()), r);
    assert_eq!(f32::from_le_bytes(v[4..8].try_into().unwrap()), g);

    let (sz, v) = fill_value(fmt::A32B32G32R32F, color).unwrap();
    assert_eq!(sz, 16);
    assert_eq!(f32::from_le_bytes(v[0..4].try_into().unwrap()), r);
    assert_eq!(f32::from_le_bytes(v[4..8].try_into().unwrap()), g);
    assert_eq!(f32::from_le_bytes(v[8..12].try_into().unwrap()), b);
    assert_eq!(f32::from_le_bytes(v[12..16].try_into().unwrap()), a);

    let (sz, v) = fill_value(fmt::R16F, color).unwrap();
    assert_eq!(sz, 2);
    assert_eq!(u16::from_le_bytes(v[0..2].try_into().unwrap()), 0x396d);

    let (sz, v) = fill_value(fmt::G16R16F, color).unwrap();
    assert_eq!(sz, 4);
    let r16 = u16::from_le_bytes(v[0..2].try_into().unwrap());
    let g16 = u16::from_le_bytes(v[2..4].try_into().unwrap());
    assert_eq!(r16, 0x396d);
    assert!((g16 as i32 - 0x39f5).abs() <= 1, "g16={g16:#x}");

    let (sz, v) = fill_value(fmt::A16B16G16R16F, color).unwrap();
    assert_eq!(sz, 8);
    let b16 = u16::from_le_bytes(v[4..6].try_into().unwrap());
    let a16 = u16::from_le_bytes(v[6..8].try_into().unwrap());
    assert_eq!(b16, 0x3b7f);
    assert_eq!(a16, 0x3af7);
    assert!((a16 as i32 - 0x3af6).abs() <= 1, "a16={a16:#x}");
}

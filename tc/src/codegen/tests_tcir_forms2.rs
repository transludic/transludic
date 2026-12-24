//! The last ordinary instructions of 32-bit Windows code the IR refused (deusex-web issue 2958):
//! each kept its whole function in Rust mode, by the S0 scan of the games' modules.

use super::tests_tcir_bswap::translated;

/// `<form>; ret` is lowered, for each encoding.
#[test]
fn the_ir_takes_the_remaining_ordinary_forms() {
    for form in [
        // rcl by 1, an immediate (9 is the width + 1 of a byte) and cl; rcr by cl.
        &[0xd1, 0xd0][..],
        &[0x66, 0xd1, 0xd0],
        &[0xd0, 0xd0],
        &[0xd1, 0x11],
        &[0xc1, 0xd0, 0x05],
        &[0xc0, 0xd0, 0x09],
        &[0xd3, 0xd0],
        &[0xd3, 0xd8],
        &[0xd2, 0xd8],
        // Shifts of a byte or a word by at least its width: shl al, 8; sar word [ecx], 16;
        // shr al, 31.
        &[0xc0, 0xe0, 0x08],
        &[0x66, 0xc1, 0x39, 0x10],
        &[0xc0, 0xe8, 0x1f],
        // pushaw, popaw.
        &[0x66, 0x60],
        &[0x66, 0x61],
        // 3DNow!'s prefetch and prefetchw [ecx].
        &[0x0f, 0x0d, 0x01],
        &[0x0f, 0x0d, 0x09],
        // loop, loope, loopne and jcxz on cx, to the ret.
        &[0x67, 0xe2, 0x00],
        &[0x67, 0xe1, 0x00],
        &[0x67, 0xe0, 0x00],
        &[0x67, 0xe3, 0x00],
        // push imm16 and push imm8 as a word.
        &[0x66, 0x68, 0x34, 0x12],
        &[0x66, 0x6a, 0x80],
    ] {
        assert_eq!(translated(form).1, Ok(()), "{form:x?}");
    }
}

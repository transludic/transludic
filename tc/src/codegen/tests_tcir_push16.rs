//! tc IR translation of the 16-bit pushes and pops in 32-bit code (Intel SDM vol. 2B PUSH,
//! POP with the operand-size prefix: one word, esp moves by 2).

use super::tests_tcir_bswap::translated;

/// `<form>; ret` is lowered for each encoding: push r16 (66 50+rw), push r/m16 (66 ff /6,
/// memory and register), push imm16 (66 68 iw), push imm8 (66 6a ib), pop r16 (66 58+rw),
/// pop r/m16 (66 8f /0, memory and register).
#[test]
fn the_ir_takes_the_16_bit_pushes_and_pops() {
    for form in [
        &[0x66, 0x50][..],
        &[0x66, 0x54],
        &[0x66, 0xff, 0x34, 0x8a],
        &[0x66, 0xff, 0x74, 0x24, 0x02],
        &[0x66, 0xff, 0xf1],
        &[0x66, 0x68, 0x34, 0x12],
        &[0x66, 0x6a, 0x80],
        &[0x66, 0x58],
        &[0x66, 0x5c],
        &[0x66, 0x8f, 0x04, 0x24],
        &[0x66, 0x8f, 0x44, 0x24, 0x02],
        &[0x66, 0x8f, 0xc1],
    ] {
        assert_eq!(translated(form), Ok(()), "{form:x?}");
    }
}

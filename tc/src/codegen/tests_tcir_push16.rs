//! tc's two translations of the 16-bit pushes and pops in 32-bit code (Intel SDM vol. 2B PUSH,
//! POP with the operand-size prefix: one word, esp moves by 2). Rust mode has them as
//! ctx.push16_flat / ctx.pop16_flat (issue 903); the IR refused them, which kept a function
//! with one in Rust mode, and takes them now.

use super::tests_tcir_bswap::translated;

/// `<form>; ret` is lowered for each encoding: push r16 (66 50+rw), push r/m16 (66 ff /6,
/// memory and register), push imm16 (66 68 iw), push imm8 (66 6a ib), pop r16 (66 58+rw),
/// pop r/m16 (66 8f /0, memory and register). Rust mode's text is the word push or pop.
#[test]
fn the_ir_takes_the_16_bit_pushes_and_pops() {
    for (form, rust_call) in [
        (&[0x66, 0x50][..], "ctx.push16_flat("),
        (&[0x66, 0x54], "ctx.push16_flat("),
        (&[0x66, 0xff, 0x34, 0x8a], "ctx.push16_flat("),
        (&[0x66, 0xff, 0x74, 0x24, 0x02], "ctx.push16_flat("),
        (&[0x66, 0xff, 0xf1], "ctx.push16_flat("),
        (&[0x66, 0x68, 0x34, 0x12], "ctx.push16_flat("),
        (&[0x66, 0x6a, 0x80], "ctx.push16_flat("),
        (&[0x66, 0x58], "ctx.pop16_flat()"),
        (&[0x66, 0x5c], "ctx.pop16_flat()"),
        (&[0x66, 0x8f, 0x04, 0x24], "ctx.pop16_flat()"),
        (&[0x66, 0x8f, 0x44, 0x24, 0x02], "ctx.pop16_flat()"),
        (&[0x66, 0x8f, 0xc1], "ctx.pop16_flat()"),
    ] {
        let (rust, ir) = translated(form);
        assert_eq!(ir, Ok(()), "{form:x?}");
        assert!(!rust.contains("translation_gap"), "{form:x?}: {rust}");
        assert!(rust.contains(rust_call), "{form:x?}: {rust}");
    }
}

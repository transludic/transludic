//! tc IR translation of pushfw and popfw (66 9c, 66 9d; Intel SDM vol. 2B PUSHF, POPF with a
//! 16-bit operand: the low 16 bits of EFLAGS and a word of the stack), in Windows and flat DOS
//! modules (the values: jit tests_tcexec_dos.rs).

use super::tests_tcir_bswap::{translated, translated_in};

/// `pushfw; ret` and `popfw; ret` are lowered in a Windows module and in a flat DOS one.
#[test]
fn the_ir_takes_pushfw_and_popfw() {
    for op in [&[0x66, 0x9c][..], &[0x66, 0x9d]] {
        assert_eq!(translated(op), Ok(()), "{op:x?}");
        assert_eq!(translated_in(op, true), Ok(()), "{op:x?}, flat DOS");
    }
}

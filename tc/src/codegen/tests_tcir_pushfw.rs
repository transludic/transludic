//! tc's two translations of pushfw and popfw (66 9c, 66 9d; Intel SDM vol. 2B PUSHF, POPF with a
//! 16-bit operand: the low 16 bits of EFLAGS and a word of the stack). Rust mode has them (issue
//! 903), and so has the IR, in a flat DOS program too, where they carry the virtual interrupt flag
//! (issue 893; the values: jit tests_tcexec_dos.rs).

use super::tests_tcir_bswap::{translated, translated_in};

/// `pushfw; ret` and `popfw; ret` are lowered in a Windows module and in a flat DOS one, and Rust
/// mode's text is the word push and pop, in the DOS module with runtime::dos's flag.
#[test]
fn the_ir_takes_pushfw_and_popfw() {
    for (op, call, dos_call) in [
        (
            &[0x66, 0x9c][..],
            "ctx.push16_flat(",
            "runtime::dos::if_bit()",
        ),
        (
            &[0x66, 0x9d],
            "ctx.pop16_flat()",
            "runtime::dos::set_if_at(",
        ),
    ] {
        let (rust, ir) = translated(op);
        assert_eq!(ir, Ok(()), "{call}");
        assert!(!rust.contains("translation_gap"), "{rust}");
        assert!(rust.contains(call) && !rust.contains(dos_call), "{rust}");
        let (rust, ir) = translated_in(op, true);
        assert_eq!(ir, Ok(()), "{call}, flat DOS");
        assert!(rust.contains(call) && rust.contains(dos_call), "{rust}");
    }
}

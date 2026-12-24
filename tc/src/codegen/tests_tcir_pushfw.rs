//! tc's two translations of pushfw and popfw (66 9c, 66 9d; Intel SDM vol. 2B PUSHF, POPF with a
//! 16-bit operand: the low 16 bits of EFLAGS and a word of the stack). Rust mode has them (issue
//! 903); the IR refused them, which kept a function with one in Rust mode, and takes them now,
//! but for a flat DOS program's, which carry the virtual interrupt flag (issue 893).

use super::tests_tcir_bswap::{translated, translated_in};
use iced_x86::Mnemonic;

/// `pushfw; ret` and `popfw; ret` are lowered in a Windows module, and Rust mode's text is the
/// word push and pop. In a flat DOS module the function stays in Rust mode, refused at the
/// instruction, where the text has runtime::dos's flag.
#[test]
fn the_ir_takes_pushfw_and_popfw() {
    for (op, m, call, dos_call) in [
        (
            &[0x66, 0x9c][..],
            Mnemonic::Pushf,
            "ctx.push16_flat(",
            "runtime::dos::if_bit()",
        ),
        (
            &[0x66, 0x9d],
            Mnemonic::Popf,
            "ctx.pop16_flat()",
            "runtime::dos::set_if_at(",
        ),
    ] {
        let (rust, ir) = translated(op);
        assert_eq!(ir, Ok(()), "{m:?}");
        assert!(!rust.contains("translation_gap"), "{rust}");
        assert!(rust.contains(call) && !rust.contains(dos_call), "{rust}");
        let (rust, ir) = translated_in(op, true);
        assert_eq!(ir.map_err(|(_, at)| at), Err(Some((0x1000, m))), "{m:?}");
        assert!(rust.contains(call) && rust.contains(dos_call), "{rust}");
    }
}

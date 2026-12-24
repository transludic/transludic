//! tc's two translations of smsw into a register (0f 01 /4): the constant CR0 a Windows program
//! sees, all of it in a 32-bit register and its low word in a 16-bit one. Rust mode has it
//! (codegen misc.rs); the IR refused it, which kept a function with one in Rust mode, and takes
//! it now. The memory form stays in Rust mode.

use super::tests_tcir_bswap::translated;
use iced_x86::Mnemonic;

#[test]
fn the_ir_takes_smsw_into_a_register() {
    for n in 0..8u8 {
        for (op, value) in [
            (&[0x0f, 0x01, 0xe0 + n][..], "0x80010033u32"),
            (&[0x66, 0x0f, 0x01, 0xe0 + n], "0x33u16"),
        ] {
            let (rust, ir) = translated(op);
            assert_eq!(ir, Ok(()), "{op:x?}");
            assert!(!rust.contains("translation_gap"), "{rust}");
            assert!(rust.contains(value), "{op:x?}: {rust}");
        }
    }
    // smsw [eax]
    let (rust, ir) = translated(&[0x0f, 0x01, 0x20]);
    assert_eq!(
        ir.map_err(|(_, at)| at),
        Err(Some((0x1000, Mnemonic::Smsw)))
    );
    assert!(!rust.contains("translation_gap"), "{rust}");
}

//! tc IR translation of smsw into a register (0f 01 /4): the constant CR0 a Windows program
//! sees, all of it in a 32-bit register and its low word in a 16-bit one. The memory form is
//! refused.

use super::tests_tcir_bswap::translated;
use iced_x86::Mnemonic;

#[test]
fn the_ir_takes_smsw_into_a_register() {
    for n in 0..8u8 {
        for op in [&[0x0f, 0x01, 0xe0 + n][..], &[0x66, 0x0f, 0x01, 0xe0 + n]] {
            assert_eq!(translated(op), Ok(()), "{op:x?}");
        }
    }
    // smsw [eax]
    assert_eq!(
        translated(&[0x0f, 0x01, 0x20]).map_err(|(_, at)| at),
        Err(Some((0x1000, Mnemonic::Smsw)))
    );
}

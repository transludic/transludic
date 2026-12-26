//! The interpreter's far return in 32-bit code (issue 2875). Expected values are the Intel SDM's
//! (vol. 2B RET, far return to the same privilege level):
//! - OperandSize = 16 (66 CB, 66 CA iw; iced Retfw/Retfw_imm16): EIP <- Pop() AND 0000FFFFH;
//!   CS <- Pop() (16-bit), then ESP <- ESP + imm16. 4 bytes of pops.
//! - OperandSize = 32 (CB, CA iw; Retfd/Retfd_imm16): EIP <- Pop(); CS <- Pop() (32-bit pop, the
//!   upper 16 bits discarded), then ESP <- ESP + imm16. 8 bytes of pops.

use super::isa::{Flow, step};
use crate::{CPU, Context, Memory};

/// A nonzero code selector, so a return to (cs << 16) | ip differs from ip.
const CS: u16 = 0x1b;

/// Runs the far return `code` with esp 0x8000 and the stack words `stack` from there; returns
/// (eip, esp) after it.
fn far_return(code: &[u8], stack: &[u16]) -> (u32, u32) {
    let mut c = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(0x1_0000),
        crate::CodeMap::EMPTY,
        crate::CodeMap::EMPTY,
    );
    c.cpu.regs.cs = CS;
    c.cpu.regs.esp = 0x8000;
    for (k, &w) in stack.iter().enumerate() {
        c.memory.write::<u16>(0x8000 + 2 * k as u32, w);
    }
    let i = iced_x86::Decoder::with_ip(32, code, 0x1000, iced_x86::DecoderOptions::NONE).decode();
    assert_eq!(i.mnemonic(), iced_x86::Mnemonic::Retf, "{code:02x?}");
    let to = match step(&mut c, &i) {
        Flow::Ret(t) => t,
        _ => panic!("{code:02x?}: not a return"),
    };
    (to, c.cpu.regs.esp)
}

#[test]
fn retfw_pops_ip16_and_cs16() {
    // [esp] IP 0x1234, [esp+2] CS: the 16:16 far pointer retfw pops. [esp+4..8] is CS, 0: the
    // dword a 32-bit far return would read as its selector, so the 32-bit reading doesn't stop
    // on the selector check and the eip and esp differences show.
    let stack = [0x1234, CS, CS, 0];
    let code = [0x66, 0xcb];
    assert_eq!(
        iced_x86::Decoder::new(32, &code, 0).decode().code(),
        iced_x86::Code::Retfw
    );
    assert_eq!(far_return(&code, &stack), (0x1234, 0x8004));
}

#[test]
fn retfw_imm16_releases_its_arguments() {
    // retfw 8: 4 bytes of pops, then 8 more.
    let stack = [0xbeef, CS, CS, 0];
    let code = [0x66, 0xca, 0x08, 0x00];
    assert_eq!(
        iced_x86::Decoder::new(32, &code, 0).decode().code(),
        iced_x86::Code::Retfw_imm16
    );
    assert_eq!(far_return(&code, &stack), (0xbeef, 0x800c));
}

#[test]
fn retfd_pops_eip32_and_cs32() {
    // The 32-bit forms are unchanged: eip 0x0040_1234, the selector dword (CS, 0) after it.
    let stack = [0x1234, 0x0040, CS, 0];
    assert_eq!(far_return(&[0xcb], &stack), (0x0040_1234, 0x8008));
    assert_eq!(
        far_return(&[0xca, 0x08, 0x00], &stack),
        (0x0040_1234, 0x8010)
    );
}

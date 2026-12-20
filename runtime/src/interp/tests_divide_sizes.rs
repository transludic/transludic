//! div/idiv dividends per operand size (issue 1737): an 8-bit divide takes AX, a 16-bit one
//! DX:AX, a 32-bit one EDX:EAX (Intel SDM vol. 2A DIV/IDIV, table 3-15/3-50), so the upper
//! halves of EAX and EDX never reach a 16-bit dividend, and stay as they were. A quotient too
//! large for its register, or a zero divisor, is #DE; with no handler (these tests) an overflow
//! completes truncated and a zero divisor panics (runtime::default_divide_error).
//! Translated code builds its 16-bit dividend with the same Registers::get_dx_ax (tc math.rs).

use super::isa::{Flow, step};
use iced_x86::{Decoder, DecoderOptions, Instruction};

fn decode(bytes: &[u8]) -> Instruction {
    Decoder::with_ip(32, bytes, 0x1000, DecoderOptions::NONE).decode()
}

#[test]
fn get_dx_ax_ignores_the_upper_halves() {
    let mut ctx = crate::test_context();
    ctx.cpu.regs.eax = 0xabcd_0010;
    ctx.cpu.regs.edx = 0x1234_0002;
    assert_eq!(ctx.cpu.regs.get_dx_ax(), 0x0002_0010);
}

#[test]
fn div16_divides_dx_ax_only() {
    let mut ctx = crate::test_context();
    // div cx: DX:AX = 0000:0010h / 3 = 5 rem 1, junk in EAX[31:16] and EDX[31:16].
    ctx.cpu.regs.eax = 0xabcd_0010;
    ctx.cpu.regs.edx = 0x1234_0000;
    ctx.cpu.regs.ecx = 0xffff_0003;
    assert!(matches!(
        step(&mut ctx, &decode(&[0x66, 0xf7, 0xf1])),
        Flow::Next
    ));
    assert_eq!(ctx.cpu.regs.eax, 0xabcd_0005);
    assert_eq!(ctx.cpu.regs.edx, 0x1234_0001);
}

#[test]
fn idiv16_divides_dx_ax_only() {
    let mut ctx = crate::test_context();
    // idiv cx: DX:AX = 0000:0007h / 2 = 3 rem 1.
    // (EAX[31:16] = 3 in the dividend would make it 3_0007h, whose quotient overflows.)
    ctx.cpu.regs.eax = 0x0003_0007;
    ctx.cpu.regs.edx = 0x8000_0000;
    ctx.cpu.regs.ecx = 2;
    assert!(matches!(
        step(&mut ctx, &decode(&[0x66, 0xf7, 0xf9])),
        Flow::Next
    ));
    assert_eq!(ctx.cpu.regs.eax, 0x0003_0003);
    assert_eq!(ctx.cpu.regs.edx, 0x8000_0001);
    // idiv cx: DX:AX = FFFF:FFF9h (-7) / 2 = -3 rem -1.
    ctx.cpu.regs.eax = 0x0000_fff9;
    ctx.cpu.regs.edx = 0x0000_ffff;
    assert!(matches!(
        step(&mut ctx, &decode(&[0x66, 0xf7, 0xf9])),
        Flow::Next
    ));
    assert_eq!(ctx.cpu.regs.eax, 0x0000_fffd);
    assert_eq!(ctx.cpu.regs.edx, 0x0000_ffff);
}

#[test]
fn div8_divides_ax() {
    let mut ctx = crate::test_context();
    // div cl: AX = 0107h (263) / 2 = 131 (AL) rem 1 (AH); EAX[31:16] untouched.
    ctx.cpu.regs.eax = 0xdead_0107;
    ctx.cpu.regs.ecx = 2;
    assert!(matches!(step(&mut ctx, &decode(&[0xf6, 0xf1])), Flow::Next));
    assert_eq!(ctx.cpu.regs.eax, 0xdead_0183);
}

#[test]
fn div32_divides_edx_eax() {
    let mut ctx = crate::test_context();
    // div ecx: EDX:EAX = 1:0000_0010h / 10h = 1000_0001h rem 0.
    ctx.cpu.regs.eax = 0x10;
    ctx.cpu.regs.edx = 1;
    ctx.cpu.regs.ecx = 0x10;
    assert!(matches!(step(&mut ctx, &decode(&[0xf7, 0xf1])), Flow::Next));
    assert_eq!((ctx.cpu.regs.eax, ctx.cpu.regs.edx), (0x1000_0001, 0));
}

#[test]
fn div16_overflow_is_a_divide_error() {
    let mut ctx = crate::test_context();
    // div cx: DX:AX = 0003:0001h / 2 = 18000h, too large for AX: #DE, unhandled, so the
    // quotient's low bits and the remainder.
    ctx.cpu.regs.eax = 0x5555_0001;
    ctx.cpu.regs.edx = 0x7777_0003;
    ctx.cpu.regs.ecx = 2;
    assert!(matches!(
        step(&mut ctx, &decode(&[0x66, 0xf7, 0xf1])),
        Flow::Next
    ));
    assert_eq!(ctx.cpu.regs.eax, 0x5555_8000);
    assert_eq!(ctx.cpu.regs.edx, 0x7777_0001);
}

#[test]
#[should_panic(expected = "attempt to divide by zero at 0x1000")]
fn div16_by_zero_is_a_divide_error() {
    let mut ctx = crate::test_context();
    ctx.cpu.regs.eax = 0x5555_0001;
    ctx.cpu.regs.ecx = 0xffff_0000;
    step(&mut ctx, &decode(&[0x66, 0xf7, 0xf1]));
}

#[test]
#[should_panic(expected = "attempt to divide by zero at 0x1000")]
fn div8_by_zero_is_a_divide_error() {
    let mut ctx = crate::test_context();
    ctx.cpu.regs.eax = 0x0107;
    ctx.cpu.regs.ecx = 0xff00;
    step(&mut ctx, &decode(&[0xf6, 0xf1]));
}

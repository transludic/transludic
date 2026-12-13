//! The interpreter's div/idiv: divide errors (issue 1528) go to Context::divide_error; these run
//! with no handler installed (runtime::default_divide_error), so a zero divisor panics and an
//! overflowing quotient completes truncated. Expected values: Intel SDM vol. 2A DIV/IDIV.

use super::isa::{Flow, step};
use iced_x86::{Decoder, DecoderOptions, Instruction};

fn decode(bytes: &[u8]) -> Instruction {
    Decoder::with_ip(32, bytes, 0x1000, DecoderOptions::NONE).decode()
}

#[test]
fn idiv_in_range() {
    let mut ctx = crate::test_context();
    // idiv ebp: -7 / 2 = -3 rem -1.
    ctx.cpu.regs.edx = 0xffff_ffff;
    ctx.cpu.regs.eax = (-7i32) as u32;
    ctx.cpu.regs.ebp = 2;
    assert!(matches!(step(&mut ctx, &decode(&[0xf7, 0xfd])), Flow::Next));
    assert_eq!(ctx.cpu.regs.eax, (-3i32) as u32);
    assert_eq!(ctx.cpu.regs.edx, (-1i32) as u32);
}

#[test]
fn div_overflow_without_a_handler_truncates() {
    let mut ctx = crate::test_context();
    // div ecx: 1_0000_0005h / 1 doesn't fit EAX (#DE); unhandled, the low bits.
    ctx.cpu.regs.edx = 1;
    ctx.cpu.regs.eax = 5;
    ctx.cpu.regs.ecx = 1;
    assert!(matches!(step(&mut ctx, &decode(&[0xf7, 0xf1])), Flow::Next));
    assert_eq!((ctx.cpu.regs.eax, ctx.cpu.regs.edx), (5, 0));
    // idiv cl: AX = 8000h / -1 = +32768, out of AL's range (and once a Rust overflow panic).
    ctx.cpu.regs.eax = 0x8000;
    ctx.cpu.regs.ecx = 0xff;
    assert!(matches!(step(&mut ctx, &decode(&[0xf6, 0xf9])), Flow::Next));
    assert_eq!(ctx.cpu.regs.eax & 0xffff, 0x0000);
}

#[test]
#[should_panic(expected = "attempt to divide by zero at 0x1000")]
fn div_by_zero_without_a_handler_panics() {
    let mut ctx = crate::test_context();
    ctx.cpu.regs.ecx = 0;
    step(&mut ctx, &decode(&[0xf7, 0xf1]));
}

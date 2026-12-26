//! F6 and x87 hand-over unit tests in the interpreter.

use iced_x86::{Decoder, DecoderOptions};

use super::isa::step;
use super::tests::{context, serial};

fn decode32(bytes: &[u8]) -> iced_x86::Instruction {
    Decoder::with_ip(32, bytes, 0x1000, DecoderOptions::NONE).decode()
}

/// F6: with live x87 values on the stack, running an MMX instruction sets TOP = 0 (Intel SDM
/// Vol. 1 §9.6) and a subsequent `emms` leaves a plain empty stack (`st_top = 8`, TOP = 0,
/// tag word = 0xffff) so 8 further pushes succeed without overflowing.
#[test]
fn emms_after_mmx_resets_top_to_zero_and_plain_empty() {
    let _serial = serial();
    let mut ctx = context(&[0xc3]);
    // Push 3 x87 values -> st_top = 5.
    ctx.cpu.fpu.push(1.0);
    ctx.cpu.fpu.push(2.0);
    ctx.cpu.fpu.push(3.0);
    assert_eq!(ctx.cpu.fpu.st_top, 5);

    // movq mm0, [0x20000] (0f 6f 05 00 00 02 00); emms (0f 77); fnstenv [0x20010] (d9 35 ...)
    ctx.memory.write::<u64>(0x2_0000, 0x1122_3344_5566_7788);
    step(
        &mut ctx,
        &decode32(&[0x0f, 0x6f, 0x05, 0x00, 0x00, 0x02, 0x00]),
    );
    step(&mut ctx, &decode32(&[0x0f, 0x77]));
    step(&mut ctx, &decode32(&[0xd9, 0x35, 0x10, 0x00, 0x02, 0x00]));

    let sw = ctx.memory.read::<u16>(0x2_0014);
    let tw = ctx.memory.read::<u16>(0x2_0018);
    assert_eq!((sw >> 11) & 7, 0, "TOP after MMX + EMMS must be 0");
    assert_eq!(tw, 0xffff, "tag word after EMMS must be all-empty (0xffff)");
    assert_eq!(
        ctx.cpu.fpu.st_top, 8,
        "plain empty stack expected (st_top=8)"
    );

    // All 8 slots are now free: 8 pushes must succeed cleanly.
    for k in 1..=8 {
        ctx.cpu.fpu.push(k as f64);
    }
    assert_eq!(ctx.cpu.fpu.st_top, 0);
    assert_eq!(*ctx.cpu.fpu.st0(), 8.0);
}

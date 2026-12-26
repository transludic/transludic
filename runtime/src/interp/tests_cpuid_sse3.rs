//! D3 / F23: CPUID does not report SSE3 (ECX bit 0) in 32-bit or 64-bit mode, and `fisttp`
//! is not treated as an SSE-only instruction in programs translated without `--sse`.

use iced_x86::{Decoder, DecoderOptions};

use super::isa::{Flow, step};
use super::steppable;
use super::tests::{context, serial};

#[test]
fn cpuid_does_not_report_sse3() {
    let _serial = serial();
    // Intel SDM Vol. 2A CPUID Table 3-10: ECX bit 0 is SSE3.
    for sse in [false, true] {
        let [_, _, ecx, _] = crate::cpuid_leaf(sse, 1);
        assert_eq!(ecx & 1, 0, "32-bit cpuid sse={sse} must not report SSE3");
    }
    #[cfg(feature = "x64")]
    {
        let mut ctx = context(&[0xc3]);
        ctx.cpu64.regs.rax = 1;
        ctx.cpuid64();
        assert_eq!(
            ctx.cpu64.regs.rcx as u32 & 1,
            0,
            "64-bit cpuid must not report SSE3"
        );
    }
}

#[test]
fn fisttp_runs_without_sse() {
    let _serial = serial();
    // db 0d 00 00 03 00 -> fisttp dword ptr [0x30000]
    let bytes = [0xdb, 0x0d, 0x00, 0x00, 0x03, 0x00];
    let ins = Decoder::with_ip(32, &bytes, 0x1000, DecoderOptions::NONE).decode();
    assert!(!steppable::is_sse(&ins));
    let mut ctx = context(&[0xc3]);
    ctx.cpu.fpu.push(-3.75);
    assert!(matches!(step(&mut ctx, &ins), Flow::Next));
    // Intel SDM Vol. 2A FISTTP: truncate toward zero (-3.75 -> -3) and pop.
    assert_eq!(ctx.memory.read::<i32>(0x3_0000), -3);
    assert_eq!(ctx.cpu.fpu.st_top, 8);
}

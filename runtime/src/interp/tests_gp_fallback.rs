//! F8: without a `#GP` hook installed, misaligned 16-byte SSE/FXSAVE accesses and reserved MXCSR
//! bits log a warning once per address and complete as at 64f95f635 instead of panicking; with a
//! hook installed, `#GP(0)` is delivered with architectural state untouched.

use iced_x86::{Decoder, DecoderOptions, Instruction};

use super::isa::{Flow, step};
use crate::{CPU, Context, Memory};

fn decode(ip: u32, bytes: &[u8]) -> Instruction {
    Decoder::with_ip(32, bytes, ip as u64, DecoderOptions::NONE).decode()
}

fn ctx() -> Context {
    Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(0x10000),
        crate::CodeMap::EMPTY,
        crate::CodeMap::EMPTY,
    )
}

#[test]
fn unaligned_fxsave_fxrstor_and_reserved_mxcsr_continue_without_hook() {
    let _serial = super::tests::serial();

    // FXSAVE [eax] (0f ae 00) and FXRSTOR [eax] (0f ae 08) at unaligned 0x2004 complete without
    // panicking when no GP hook is installed.
    let mut c = ctx();
    c.cpu.fpu.push(2.5);
    c.cpu.regs.eax = 0x2004;
    assert!(matches!(
        step(&mut c, &decode(0x1100, &[0x0f, 0xae, 0x00])),
        Flow::Next
    ));
    c.cpu.fpu.init();
    assert!(matches!(
        step(&mut c, &decode(0x1104, &[0x0f, 0xae, 0x08])),
        Flow::Next
    ));
    assert_eq!(*c.cpu.fpu.st0(), 2.5);

    // FXRSTOR with reserved MXCSR bits 31..16 completes without hook and masks reserved bits.
    let mut c = ctx();
    c.cpu.regs.eax = 0x2000;
    c.fxsave(0x2000);
    c.memory.write::<u32>(0x2000 + 24, 0xffff_3f80);
    assert!(matches!(
        step(&mut c, &decode(0x1108, &[0x0f, 0xae, 0x08])),
        Flow::Next
    ));
    assert_eq!(c.cpu.mxcsr, 0x3f80);

    #[cfg(feature = "x64")]
    {
        // Unaligned MOVAPS load [eax] (0f 28 00) at 0x2004 completes without hook.
        let mut c = ctx();
        let val = 0x0123_4567_89ab_cdef_fedc_ba98_7654_3210u128;
        c.memory.write::<u128>(0x2004, val);
        c.cpu.regs.eax = 0x2004;
        assert!(matches!(
            step(&mut c, &decode(0x110c, &[0x0f, 0x28, 0x00])),
            Flow::Next
        ));
        assert_eq!(c.cpu64.xmm[0], val);

        // LDMXCSR [eax] (0f ae 10) with reserved bits 31..16 completes without hook and stores
        // the masked value.
        let mut c = ctx();
        c.memory.write::<u32>(0x2000, 0x8000_5f80);
        c.cpu.regs.eax = 0x2000;
        assert!(matches!(
            step(&mut c, &decode(0x1110, &[0x0f, 0xae, 0x10])),
            Flow::Next
        ));
        assert_eq!(c.cpu.mxcsr, 0x5f80);

        // With a GP hook installed, LDMXCSR and FXRSTOR with reserved bits deliver #GP(0) and
        // leave cpu.mxcsr unchanged.
        const HANDLER: u32 = 0x5000;
        let h = super::tests_ud::Handler::general_protection(HANDLER);
        c.cpu.mxcsr = 0x1f80;
        assert!(matches!(
            step(&mut c, &decode(0x1110, &[0x0f, 0xae, 0x10])),
            Flow::Fault(HANDLER)
        ));
        assert_eq!(c.cpu.mxcsr, 0x1f80);
        assert_eq!(h.seen().len(), 1);
    }
}

//! F29: `MXCSR_MASK` advertised by `fxsave` is `0xffbf` (bit 6 / DAZ unsupported). Both
//! `ldmxcsr` and `fxrstor` treat bit 6 according to `MXCSR_MASK`: with a `#GP` hook installed
//! they deliver `#GP(0)` leaving `cpu.mxcsr` unchanged; without a hook (F8's rule) they warn
//! once per address and store the value with bit 6 cleared.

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
fn daz_bit6_follows_mxcsr_mask_in_fxrstor_and_ldmxcsr() {
    let _serial = super::tests::serial();
    const DAZ_VAL: u32 = 0x3fc0; // round-down (0x2000) | masked (0x1f80) | DAZ (0x0040)
    const CLEAN_VAL: u32 = DAZ_VAL & 0xffbf; // 0x3f80
    const HANDLER: u32 = 0x5000;

    // 1. FXRSTOR without a GP hook: warns once and strips bit 6 (DAZ).
    let mut c = ctx();
    c.cpu.regs.eax = 0x2000;
    c.fxsave(0x2000);
    assert_eq!(c.memory.read::<u32>(0x2000 + 28), 0xffbf);
    c.memory.write::<u32>(0x2000 + 24, DAZ_VAL);
    assert!(matches!(
        step(&mut c, &decode(0x1300, &[0x0f, 0xae, 0x08])),
        Flow::Next
    ));
    assert_eq!(c.cpu.mxcsr, CLEAN_VAL, "fxrstor must leave DAZ bit 6 out");

    // 2. FXRSTOR with a GP hook installed: delivers #GP(0) and leaves cpu.mxcsr unchanged.
    {
        let h = super::tests_ud::Handler::general_protection(HANDLER);
        c.cpu.mxcsr = 0x1f80;
        assert!(matches!(
            step(&mut c, &decode(0x1300, &[0x0f, 0xae, 0x08])),
            Flow::Fault(HANDLER)
        ));
        assert_eq!(c.cpu.mxcsr, 0x1f80);
        assert_eq!(h.seen().len(), 1);
    }

    #[cfg(feature = "x64")]
    {
        // 3. LDMXCSR without a GP hook: warns once and strips bit 6 (DAZ).
        let mut c = ctx();
        c.memory.write::<u32>(0x2000, DAZ_VAL);
        c.cpu.regs.eax = 0x2000;
        assert!(matches!(
            step(&mut c, &decode(0x1304, &[0x0f, 0xae, 0x10])),
            Flow::Next
        ));
        assert_eq!(c.cpu.mxcsr, CLEAN_VAL, "ldmxcsr must leave DAZ bit 6 out");

        // 4. LDMXCSR with a GP hook installed: delivers #GP(0) and leaves cpu.mxcsr unchanged.
        let h = super::tests_ud::Handler::general_protection(HANDLER);
        c.cpu.mxcsr = 0x1f80;
        assert!(matches!(
            step(&mut c, &decode(0x1304, &[0x0f, 0xae, 0x10])),
            Flow::Fault(HANDLER)
        ));
        assert_eq!(c.cpu.mxcsr, 0x1f80);
        assert_eq!(h.seen().len(), 1);
    }
}

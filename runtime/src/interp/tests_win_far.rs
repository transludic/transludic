//! F14 / F31: in Windows mode (where `regs.cs` starts at 0), far `jmp`, far `call`, `iretd`,
//! and `iretw` ignore the selector as at 64f95f635 instead of panicking on selectors like `0x1b`,
//! `0x23`, or `0x33`.

use iced_x86::{Decoder, DecoderOptions, Instruction};

use super::isa::{Flow, step};
use crate::{CPU, Context, Flags, Memory};

fn decode32(ip: u32, bytes: &[u8]) -> Instruction {
    Decoder::with_ip(32, bytes, ip as u64, DecoderOptions::NONE).decode()
}

#[test]
fn windows_far_jmp_call_and_iret_ignore_selector_when_cs_is_zero() {
    let mut mem = Memory::leak_new(1 << 20);
    mem.null_page = false;
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        mem,
        crate::CodeMap::EMPTY,
        crate::CodeMap::EMPTY,
    );
    assert_eq!(ctx.cpu.regs.cs, 0);

    for sel in [0x001bu16, 0x0023, 0x0033] {
        // jmp fword ptr [eax] (ff 28)
        ctx.cpu.regs.eax = 0x5000;
        ctx.memory.write::<u32>(0x5000, 0x0040_1234);
        ctx.memory.write::<u16>(0x5004, sel);
        assert!(matches!(
            step(&mut ctx, &decode32(0x1000, &[0xff, 0x28])),
            Flow::Jump(0x0040_1234)
        ));

        // jmp far sel:0x0040_5678 (ea 78 56 40 00 lo hi)
        let [lo, hi] = sel.to_le_bytes();
        assert!(matches!(
            step(
                &mut ctx,
                &decode32(0x1000, &[0xea, 0x78, 0x56, 0x40, 0x00, lo, hi])
            ),
            Flow::Jump(0x0040_5678)
        ));

        // call fword ptr [eax] (ff 18)
        ctx.cpu.regs.esp = 0x8000;
        assert!(matches!(
            step(&mut ctx, &decode32(0x1000, &[0xff, 0x18])),
            Flow::Call(0x0040_1234)
        ));
        assert_eq!(ctx.cpu.regs.esp, 0x7ffc);

        // iretd (cf): pops EIP, ignores selector, restores EFLAGS.
        ctx.cpu.regs.esp = 0x8000;
        ctx.cpu.flags = Flags::empty();
        ctx.memory.write::<u32>(0x8000, 0x0040_9999);
        ctx.memory.write::<u32>(0x8004, sel as u32);
        ctx.memory.write::<u32>(0x8008, 0x0043); // CF | bit1 | ZF
        assert!(matches!(
            step(&mut ctx, &decode32(0x1000, &[0xcf])),
            Flow::Ret(0x0040_9999)
        ));
        assert_eq!(ctx.cpu.regs.esp, 0x800c);
        assert!(ctx.cpu.flags.contains(Flags::CF | Flags::ZF));

        // iretw (66 cf): pops IP16, ignores selector, restores low 16 flags.
        ctx.cpu.regs.esp = 0x8000;
        ctx.cpu.flags = Flags::empty();
        ctx.memory.write::<u16>(0x8000, 0x2222);
        ctx.memory.write::<u16>(0x8002, sel);
        ctx.memory.write::<u16>(0x8004, 0x0003); // CF | bit1
        assert!(matches!(
            step(&mut ctx, &decode32(0x1000, &[0x66, 0xcf])),
            Flow::Ret(0x2222)
        ));
        assert_eq!(ctx.cpu.regs.esp, 0x8006);
        assert!(ctx.cpu.flags.contains(Flags::CF));
    }
}

//! F25: real-mode `iretd` and `iret` mask the popped flags just like `popfd`/`popf` (clearing
//! reserved bits, RF, and VM, and forcing bit 1 to 1, while allowing IF and IOPL in real mode).

use super::real::{RealHost, run_real};
use crate::{CPU, Context, Flags, Memory};

struct NoHost;
impl RealHost for NoHost {
    fn int(&mut self, _ctx: &mut Context, _n: u8) -> bool {
        false
    }
}

#[test]
fn real_mode_iretd_and_iret_mask_reserved_rf_vm_and_force_bit1() {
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

    // 1. Real-mode iretd (66 cf) with 0xffff_ffff on stack: reserved bits, RF (bit 16), VM
    //    (bit 17), VIF (19), VIP (20) must be cleared; bit 1 must be 1; IF and IOPL writable.
    ctx.memory[0x10000..0x10002].copy_from_slice(&[0x66, 0xcf]);
    ctx.cpu.regs.ss = 0x3000;
    ctx.cpu.regs.esp = 0x0100;
    ctx.cpu.flags = Flags::from_bits_retain(0x0002);
    ctx.memory.write::<u32>(0x30100, 0x0040);
    ctx.memory.write::<u32>(0x30104, 0x2000);
    ctx.memory.write::<u32>(0x30108, 0xffff_ffff);
    run_real(&mut ctx, 0x1000, 0, (0x2000, 0x0040), &mut NoHost, 100).unwrap();
    let want_all = Flags::POPFD_USER | Flags::IF_BIT | Flags::IOPL_MASK | Flags::FIXED_1;
    assert_eq!(ctx.cpu.flags.bits(), want_all);

    // 2. Real-mode iretd with 0x0000_0000 on stack forces bit 1 to 1.
    ctx.cpu.regs.esp = 0x0100;
    ctx.cpu.flags = Flags::from_bits_retain(want_all);
    ctx.memory.write::<u32>(0x30108, 0x0000_0000);
    run_real(&mut ctx, 0x1000, 0, (0x2000, 0x0040), &mut NoHost, 100).unwrap();
    assert_eq!(ctx.cpu.flags.bits(), Flags::FIXED_1);

    // 3. Real-mode 16-bit iret (cf) with 0xffff masks reserved low bits (bits 3, 5, 15 = 0)
    //    and forces bit 1 = 1.
    ctx.memory[0x10000] = 0xcf;
    ctx.cpu.regs.esp = 0x0100;
    ctx.cpu.flags = Flags::from_bits_retain(0x0002);
    ctx.memory.write::<u16>(0x30100, 0x0040);
    ctx.memory.write::<u16>(0x30102, 0x2000);
    ctx.memory.write::<u16>(0x30104, 0xffff);
    run_real(&mut ctx, 0x1000, 0, (0x2000, 0x0040), &mut NoHost, 100).unwrap();
    let want16 = Flags::POPF_USER | Flags::IF_BIT | Flags::IOPL_MASK | Flags::FIXED_1;
    assert_eq!(ctx.cpu.flags.bits(), want16);
}

//! F15: real-mode code using a 67h address-size override (unreal mode) must preserve full 32-bit
//! offsets above 64 KB instead of truncating them with `as u16`; 16-bit addressing in real mode
//! still wraps at 64 KB.

use super::real::{RealHost, run_real};
use crate::{CPU, Context, Memory};

struct NoHost;
impl RealHost for NoHost {
    fn int(&mut self, _ctx: &mut Context, _n: u8) -> bool {
        false
    }
}

#[test]
fn unreal_mode_32bit_offsets_above_64kb_are_not_truncated() {
    let mut mem = Memory::leak_new(2 << 20);
    mem.null_page = false;
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        mem,
        crate::CodeMap::EMPTY,
        crate::CodeMap::EMPTY,
    );

    // 1 MB linear address with DS = 0; put distinct sentinels at offset 0 so any 16-bit
    // truncation is caught immediately.
    const HI: u32 = 0x10_0000;
    ctx.memory.write::<u32>(0x0000, 0xbad0_0000);
    ctx.memory.write::<u32>(0x0004, 0xbad0_0004);
    ctx.memory.write::<u32>(0x0008, 0xbad0_0008);
    ctx.memory.write::<u16>(0x000c, 0xbadc);
    ctx.memory.write::<u32>(0x0010, 0xbad0_0010);
    ctx.memory.write::<u16>(0x0018, 0x9999);
    ctx.memory.write::<u16>(0x001a, 0x9999);

    ctx.memory.write::<u32>(HI, 0x1122_3344);
    ctx.memory.write::<u32>(HI + 8, 0x5566_7788);
    ctx.memory.write::<u16>(HI + 12, 0x2345);
    // Far jump pointer at HI + 24 -> 2000:0040
    ctx.memory.write::<u16>(HI + 24, 0x0040);
    ctx.memory.write::<u16>(HI + 26, 0x2000);

    // 1000:0000:
    //   67 66 8b 06       mov eax, [esi]
    //   67 66 89 46 04    mov [esi+4], eax
    //   67 66 c4 5e 08    les ebx, [esi+8]
    //   66 68 ef be ad de push dword 0xdeadbeef
    //   67 66 8f 46 10    pop dword [esi+16]
    //   67 ff 6e 18       jmp far word ptr [esi+24]
    #[rustfmt::skip]
    let code: &[u8] = &[
        0x67, 0x66, 0x8b, 0x06,
        0x67, 0x66, 0x89, 0x46, 0x04,
        0x67, 0x66, 0xc4, 0x5e, 0x08,
        0x66, 0x68, 0xef, 0xbe, 0xad, 0xde,
        0x67, 0x66, 0x8f, 0x46, 0x10,
        0x67, 0xff, 0x6e, 0x18,
    ];
    ctx.memory[0x10000..0x10000 + code.len() as u32].copy_from_slice(code);
    ctx.cpu.regs.ds = 0;
    ctx.cpu.regs.ss = 0x3000;
    ctx.cpu.regs.esp = 0x0100;
    ctx.cpu.regs.esi = HI;

    run_real(&mut ctx, 0x1000, 0, (0x2000, 0x0040), &mut NoHost, 100).unwrap();

    assert_eq!(ctx.cpu.regs.eax, 0x1122_3344, "mov eax, [esi] read 1 MB");
    assert_eq!(
        ctx.memory.read::<u32>(HI + 4),
        0x1122_3344,
        "mov [esi+4], eax wrote 1 MB + 4"
    );
    assert_eq!(
        ctx.memory.read::<u32>(0x0004),
        0xbad0_0004,
        "offset 4 was untouched"
    );
    assert_eq!(ctx.cpu.regs.ebx, 0x5566_7788, "les ebx, [esi+8] offset");
    assert_eq!(ctx.cpu.regs.es, 0x2345, "les ebx, [esi+8] selector");
    assert_eq!(
        ctx.memory.read::<u32>(HI + 16),
        0xdead_beef,
        "pop dword [esi+16] wrote 1 MB + 16"
    );
    assert_eq!(
        ctx.memory.read::<u32>(0x0010),
        0xbad0_0010,
        "offset 0x10 was untouched"
    );
    assert_eq!(
        ctx.cpu.regs.cs, 0x2000,
        "jmp far [esi+24] reached 2000:0040"
    );
}

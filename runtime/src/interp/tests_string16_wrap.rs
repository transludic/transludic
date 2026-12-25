//! F27: 16-bit string operations (`67h` prefix in 32-bit mode and 16-bit real mode) must wrap
//! each byte offset at 16 bits when an element straddles offset `0xFFFF`, rather than reading or
//! writing at `base + 0x10000`.

use iced_x86::{Decoder, DecoderOptions, Instruction};

use super::isa::{Flow, step};
use super::real::{RealHost, run_real};
use crate::{CPU, Context, Flags, Memory};

fn decode32(bytes: &[u8]) -> Instruction {
    Decoder::with_ip(32, bytes, 0x1000, DecoderOptions::NONE).decode()
}

fn fresh_ctx() -> Context {
    let mut mem = Memory::leak_new(1 << 20);
    mem.null_page = false;
    Context::new(
        CPU::default(),
        0,
        0,
        mem,
        crate::CodeMap::EMPTY,
        crate::CodeMap::EMPTY,
    )
}

struct NoHost;
impl RealHost for NoHost {
    fn int(&mut self, _ctx: &mut Context, _n: u8) -> bool {
        false
    }
}

#[test]
fn addr16_string_ops_wrap_within_element_at_64kb() {
    // 1. 67h movsd (67 a5) with SI = 0xfffe, DI = 0x2000 (32-bit mode, flat DS/ES = base 0).
    //    Source bytes 0..4 are at 0xfffe, 0xffff, 0x0000, 0x0001 (NOT 0x10000, 0x10001).
    let mut ctx = fresh_ctx();
    ctx.memory.write::<u8>(0xfffe, 0x11);
    ctx.memory.write::<u8>(0xffff, 0x22);
    ctx.memory.write::<u8>(0x0000, 0x33);
    ctx.memory.write::<u8>(0x0001, 0x44);
    ctx.memory.write::<u16>(0x10000, 0xbeef); // sentinel past 64 KB
    ctx.cpu.regs.esi = 0xaaaa_fffe;
    ctx.cpu.regs.edi = 0xbbbb_2000;
    assert!(matches!(
        step(&mut ctx, &decode32(&[0x67, 0xa5])),
        Flow::Next
    ));
    assert_eq!(ctx.memory.read::<u32>(0x2000), 0x4433_2211);
    assert_eq!(ctx.cpu.regs.esi, 0xaaaa_0002);
    assert_eq!(ctx.cpu.regs.edi, 0xbbbb_2004);

    // 2. 67h stosd (67 ab) with DI = 0xfffe writes to 0xfffe, 0xffff, 0x0000, 0x0001 and leaves
    //    0x10000 untouched.
    let mut ctx = fresh_ctx();
    ctx.memory.write::<u32>(0x10000, 0xdead_beef);
    ctx.cpu.regs.eax = 0x8877_6655;
    ctx.cpu.regs.edi = 0xcccc_fffe;
    assert!(matches!(
        step(&mut ctx, &decode32(&[0x67, 0xab])),
        Flow::Next
    ));
    assert_eq!(ctx.memory.read::<u8>(0xfffe), 0x55);
    assert_eq!(ctx.memory.read::<u8>(0xffff), 0x66);
    assert_eq!(ctx.memory.read::<u8>(0x0000), 0x77);
    assert_eq!(ctx.memory.read::<u8>(0x0001), 0x88);
    assert_eq!(ctx.memory.read::<u32>(0x10000), 0xdead_beef);
    assert_eq!(ctx.cpu.regs.edi, 0xcccc_0002);

    // 3. 67h lodsd (67 ad) with SI = 0xffff reads 0xffff, 0x0000, 0x0001, 0x0002.
    let mut ctx = fresh_ctx();
    ctx.memory.write::<u8>(0xffff, 0xaa);
    ctx.memory.write::<u8>(0x0000, 0xbb);
    ctx.memory.write::<u8>(0x0001, 0xcc);
    ctx.memory.write::<u8>(0x0002, 0xdd);
    ctx.memory.write::<u32>(0x10000, 0x1111_1111);
    ctx.cpu.regs.esi = 0x1234_ffff;
    assert!(matches!(
        step(&mut ctx, &decode32(&[0x67, 0xad])),
        Flow::Next
    ));
    assert_eq!(ctx.cpu.regs.eax, 0xddcc_bbaa);
    assert_eq!(ctx.cpu.regs.esi, 0x1234_0003);

    // 4. 67h scasd (67 af) with DI = 0xfffe matches wrapped dword -> ZF = 1.
    let mut ctx = fresh_ctx();
    ctx.memory.write::<u8>(0xfffe, 0x12);
    ctx.memory.write::<u8>(0xffff, 0x34);
    ctx.memory.write::<u8>(0x0000, 0x56);
    ctx.memory.write::<u8>(0x0001, 0x78);
    ctx.memory.write::<u32>(0x10000, 0x0000_0000);
    ctx.cpu.regs.eax = 0x7856_3412;
    ctx.cpu.regs.edi = 0x5555_fffe;
    assert!(matches!(
        step(&mut ctx, &decode32(&[0x67, 0xaf])),
        Flow::Next
    ));
    assert!(ctx.cpu.flags.contains(Flags::ZF));
    assert_eq!(ctx.cpu.regs.edi, 0x5555_0002);

    // 5. 67h cmpsd (67 a7) with SI = 0xfffe, DI = 0x3000 matches wrapped dword -> ZF = 1.
    let mut ctx = fresh_ctx();
    ctx.memory.write::<u8>(0xfffe, 0x01);
    ctx.memory.write::<u8>(0xffff, 0x02);
    ctx.memory.write::<u8>(0x0000, 0x03);
    ctx.memory.write::<u8>(0x0001, 0x04);
    ctx.memory.write::<u32>(0x3000, 0x0403_0201);
    ctx.memory.write::<u32>(0x10000, 0x9999_9999);
    ctx.cpu.regs.esi = 0x7777_fffe;
    ctx.cpu.regs.edi = 0x8888_3000;
    assert!(matches!(
        step(&mut ctx, &decode32(&[0x67, 0xa7])),
        Flow::Next
    ));
    assert!(ctx.cpu.flags.contains(Flags::ZF));

    // 6. Real-mode `66 a5` (movsd) with DS = 0x2000, ES = 0x4000, SI = 0xfffe, DI = 0xffff:
    //    wraps within both DS and ES segments without touching 0x30000 or 0x50000.
    let mut ctx = fresh_ctx();
    ctx.memory[0x10000..0x10002].copy_from_slice(&[0x66, 0xa5]);
    ctx.cpu.regs.ds = 0x2000;
    ctx.cpu.regs.es = 0x4000;
    ctx.cpu.regs.esi = 0x1111_fffe;
    ctx.cpu.regs.edi = 0x2222_ffff;
    ctx.memory.write::<u8>(0x20000 + 0xfffe, 0xa1);
    ctx.memory.write::<u8>(0x20000 + 0xffff, 0xb2);
    ctx.memory.write::<u8>(0x20000 + 0x0000, 0xc3);
    ctx.memory.write::<u8>(0x20000 + 0x0001, 0xd4);
    ctx.memory.write::<u32>(0x30000, 0xbad0_0000);
    ctx.memory.write::<u32>(0x50000, 0xbad1_0000);
    run_real(&mut ctx, 0x1000, 0, (0x1000, 2), &mut NoHost, 100).unwrap();
    assert_eq!(ctx.memory.read::<u8>(0x40000 + 0xffff), 0xa1);
    assert_eq!(ctx.memory.read::<u8>(0x40000 + 0x0000), 0xb2);
    assert_eq!(ctx.memory.read::<u8>(0x40000 + 0x0001), 0xc3);
    assert_eq!(ctx.memory.read::<u8>(0x40000 + 0x0002), 0xd4);
    assert_eq!(ctx.memory.read::<u32>(0x50000), 0xbad1_0000);
    assert_eq!(ctx.cpu.regs.esi, 0x1111_0002);
    assert_eq!(ctx.cpu.regs.edi, 0x2222_0003);
}

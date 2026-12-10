//! Fixes from the crt-runtime retro review (issues 903 and later).

use crate::test_context as context;

#[test]
fn word_push_pop_flat() {
    // Issue 903. In 32-bit code a word push lands at esp-2 flat (Intel SDM PUSH), whatever ss
    // holds; push16 addresses ss*16+sp, the real-mode stack.
    let mut ctx = context();
    ctx.cpu.regs.ss = 0x0123;
    ctx.cpu.regs.esp = 0xa000;
    ctx.push16_flat(0xbeef);
    assert_eq!(ctx.cpu.regs.esp, 0x9ffe);
    assert_eq!(ctx.memory.read::<u16>(0x9ffe), 0xbeef);
    ctx.memory.write::<u16>(0x9ffe, 0x1234);
    assert_eq!(ctx.pop16_flat(), 0x1234);
    assert_eq!(ctx.cpu.regs.esp, 0xa000);
}

#[test]
fn narrow_shifts_past_the_width() {
    // Issue 904. shr/sar of 8- and 16-bit operands with counts 8..31 / 16..31 (Intel SDM
    // SAL/SAR/SHL/SHR: the count is masked to 5 bits): shr gives 0, sar the sign everywhere;
    // CF is the last bit out (bit width-1 at a count of the width; for sar, the sign past it).
    use crate::Flags;
    use crate::ops::{sar, shr};
    for x in [0x00u8, 0x01, 0x7f, 0x80, 0xa5, 0xff] {
        for y in 8u8..32 {
            let mut f = Flags::empty();
            assert_eq!(shr(x, y, &mut f), 0, "shr {x:#x}, {y}");
            assert_eq!(
                f.contains(Flags::CF),
                y == 8 && x & 0x80 != 0,
                "shr {x:#x}, {y}: CF"
            );
            assert!(f.contains(Flags::ZF));
            let mut f = Flags::empty();
            let fill = if x & 0x80 != 0 { 0xff } else { 0 };
            assert_eq!(sar(x, y, &mut f), fill, "sar {x:#x}, {y}");
            assert_eq!(f.contains(Flags::CF), x & 0x80 != 0, "sar {x:#x}, {y}: CF");
        }
    }
    for x in [0x0000u16, 0x7fff, 0x8000, 0xa5a5, 0xffff] {
        for y in 16u8..32 {
            let mut f = Flags::empty();
            assert_eq!(shr(x, y, &mut f), 0, "shr {x:#x}, {y}");
            assert_eq!(f.contains(Flags::CF), y == 16 && x & 0x8000 != 0);
            let mut f = Flags::empty();
            let fill = if x & 0x8000 != 0 { 0xffff } else { 0 };
            assert_eq!(sar(x, y, &mut f), fill, "sar {x:#x}, {y}");
            assert_eq!(f.contains(Flags::CF), x & 0x8000 != 0);
        }
    }
    // Below the width: as before (shr al, 3 of 0x8c: 0x11, CF = bit 2 = 1).
    let mut f = Flags::empty();
    assert_eq!(shr(0x8cu8, 3, &mut f), 0x11);
    assert!(f.contains(Flags::CF));
    let mut f = Flags::empty();
    assert_eq!(sar(0x8cu8, 3, &mut f), 0xf1);
    assert!(f.contains(Flags::CF));
}

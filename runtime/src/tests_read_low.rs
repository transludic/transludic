//! F13: `Memory::read_low` and `Memory::write_low` must NOT fold addresses under `guest-fold`
//! (their contract is to skip the fold's AND for low-memory stack accesses), while wrapped ESP
//! operations in `push32`/`pop32` and the interpreter's stack ops still wrap cleanly without
//! overflowing.

use crate::{CPU, Context, Memory};

#[test]
fn read_low_and_write_low_skip_fold_and_esp_wraps() {
    let mut mem = Memory::leak_new(1 << 20);
    mem.null_page = false;

    // Under `guest-fold` (FOLD_MASK = 0x1fff_ffff), `write` at 0x2000_1000 folds to 0x1000,
    // whereas `write_low` skips the fold and accesses base + 0x2000_1000 directly (valid on the
    // native 4 GiB mmap) without clobbering 0x1000.
    mem.write::<u32>(0x1000, 0x1122_3344);
    mem.write_low::<u32>(0x2000_1000, 0x5566_7788);
    assert_eq!(
        mem.read::<u32>(0x1000),
        0x1122_3344,
        "write_low must not fold 0x2000_1000 onto 0x1000"
    );
    assert_eq!(mem.read_low::<u32>(0x2000_1000), 0x5566_7788);

    // Wrapping ESP across 0 / 0xffff_fffc still works cleanly.
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        mem,
        crate::CodeMap::EMPTY,
        crate::CodeMap::EMPTY,
    );
    ctx.cpu.regs.esp = 0;
    ctx.push32(0xdead_beef);
    assert_eq!(ctx.cpu.regs.esp, 0xffff_fffc);
    assert_eq!(ctx.pop32(), 0xdead_beef);
    assert_eq!(ctx.cpu.regs.esp, 0);
}
